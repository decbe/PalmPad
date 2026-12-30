//! Startup pipeline: logging, directories, the in-process server, discovery.
//!
//! Ported from the Tauri shell so the on-disk contracts (config paths, log
//! rotation, persistence files) stay byte-compatible across the rewrite.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use palmpad_input::{InputBackend, TextMode};
use palmpad_server::{
    app_with_assets, AppState, BackendTextSink, DeviceStore, InsertMode, MemoryDeviceStore,
    Settings, SqliteDeviceStore,
};

/// Everything the UI and the commands need from the shell side of the server.
pub struct Shell {
    /// Kept alive for the whole shell lifetime: dropping the runtime cancels
    /// the Axum server task and closes the listening socket.
    pub runtime: ServerRuntime,
    pub app_state: Arc<AppState>,
    pub text_sink: Arc<BackendTextSink>,
    pub bind: String,
    pub port: u16,
    /// HTTPS listener port when TLS started successfully.
    pub tls_port: Option<u16>,
    pub downloads: PathBuf,
    pub audit: PathBuf,
    pub settings_path: PathBuf,
    /// `<data>/asr.json`: OpenAI-compatible speech recognition config (0600).
    pub asr_path: PathBuf,
    pub web_dir: Option<PathBuf>,
    pub presence: palmpad_discovery::Presence,
}

/// `%LOCALAPPDATA%\PalmPad` on Windows, or `$XDG_DATA_HOME/palmpad` on Linux.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PALMPAD_DATA_DIR") {
        return dir.into();
    }
    // Windows has no XDG layout; keep settings and the device database under
    // the per-user local app data directory instead of next to the executable.
    #[cfg(target_os = "windows")]
    if let Some(dir) = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("APPDATA")) {
        return PathBuf::from(dir).join("PalmPad");
    }
    #[cfg(not(target_os = "windows"))]
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("palmpad");
    }
    let home = std::env::var_os("HOME").unwrap_or_else(|| ".".into());
    PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("palmpad")
}

/// Phone file transfers land here; `PALMPAD_DOWNLOAD_DIR` wins.
pub fn downloads_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PALMPAD_DOWNLOAD_DIR") {
        return dir.into();
    }
    #[cfg(target_os = "windows")]
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        return PathBuf::from(profile).join("Downloads").join("PalmPad");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join("Downloads").join("PalmPad");
    }
    data_dir().join("incoming")
}

/// Find the built PWA.
///
/// Order: an explicit `PALMPAD_WEB_DIR`, the copy an installer unpacked into
/// the app's resource dir (`<resources>/web`), then a dev checkout's
/// `web/dist`. Without the resource lookup a packaged app would start the
/// server but serve no page to the phone.
pub fn web_dir(resource_dir: Option<PathBuf>) -> Option<PathBuf> {
    let explicit = std::env::var_os("PALMPAD_WEB_DIR").map(PathBuf::from);
    resolve_web_dir(explicit, resource_dir)
}

/// Resource directory next to an installed binary. A portable Windows zip
/// keeps `web/` directly next to the exe. Both the deb and the AppImage put
/// the executable in `usr/bin` and the PWA in `usr/lib/PalmPad/web`, which is
/// `/usr/lib/PalmPad` for a deb and `<AppDir>/usr/lib/PalmPad` inside an
/// AppImage. A macOS `.app` puts the executable in `Contents/MacOS` and the
/// PWA in `Contents/Resources/web`.
pub fn installed_resource_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(resource_dir_for(exe.parent()?))
}

fn resource_dir_for(exe_dir: &Path) -> PathBuf {
    if has_index(&exe_dir.join("web")) {
        exe_dir.to_path_buf()
    } else if has_index(&exe_dir.join("../Resources/web")) {
        exe_dir.join("../Resources")
    } else {
        exe_dir.join("../lib/PalmPad")
    }
}

/// The lookup itself, split out so it can be tested without a running app.
pub fn resolve_web_dir(
    explicit: Option<PathBuf>,
    resource_dir: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = explicit {
        if has_index(&dir) {
            return Some(dir);
        }
    }
    if let Some(dir) = resource_dir.map(|dir| dir.join("web")) {
        if has_index(&dir) {
            return Some(dir);
        }
    }
    for candidate in ["web/dist", "../../web/dist", "../../../web/dist"] {
        let dir = Path::new(candidate);
        if has_index(dir) {
            return dir.to_path_buf().into();
        }
    }
    None
}

fn has_index(dir: &Path) -> bool {
    dir.join("index.html").is_file()
}

/// Writes tracing events into one append-only log file. The lock is held only
/// for the duration of a single write, so the server threads do not serialize
/// on logging.
#[derive(Clone)]
struct SharedLog(Arc<Mutex<std::fs::File>>);

impl std::io::Write for SharedLog {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log lock").write(buffer)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().expect("log lock").flush()
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedLog {
    type Writer = SharedLog;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// `<data>/logs/palmpad.log`; rotated once past 4 MiB so a long-running shell
/// cannot fill the disk.
fn open_log_file() -> Option<std::fs::File> {
    let directory = data_dir().join("logs");
    std::fs::create_dir_all(&directory).ok()?;
    let path = directory.join("palmpad.log");
    if let Ok(metadata) = std::fs::metadata(&path) {
        if metadata.len() > 4 * 1024 * 1024 {
            let rotated = directory.join("palmpad.log.1");
            let _ = std::fs::remove_file(&rotated);
            let _ = std::fs::rename(&path, &rotated);
        }
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

/// Keep the console output for a terminal launch, and mirror it to a file.
pub fn init_logging() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    let filter = || {
        tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "palmpad_server=info,palmpad_desktop=info".into())
    };
    let stderr = tracing_subscriber::fmt::layer().with_writer(std::io::stderr);
    match open_log_file() {
        Some(file) => {
            let file_layer = tracing_subscriber::fmt::layer()
                .with_writer(SharedLog(Arc::new(Mutex::new(file))))
                .with_ansi(false);
            tracing_subscriber::registry()
                .with(filter())
                .with(stderr)
                .with(file_layer)
                .init();
        }
        None => {
            tracing_subscriber::registry()
                .with(filter())
                .with(stderr)
                .init();
        }
    }
}

/// The address the OS would route through (UDP-connect trick), for pairing.
pub fn advertised_host() -> String {
    if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("192.168.255.255:9").is_ok() {
            if let Ok(address) = socket.local_addr() {
                if let std::net::IpAddr::V4(ip) = address.ip() {
                    return ip.to_string();
                }
            }
        }
    }
    "127.0.0.1".into()
}

/// One selectable pairing address: the host part the phone reaches and the
/// network interface that owns it, so the overview card can show a friendly
/// label instead of a full URL carrying the one-time token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvertisedEndpoint {
    pub host: String,
    pub interface: String,
}

/// Every non-loopback IPv4 address of this machine, with the routed address
/// first. The interface name lets the desktop UI tell a LAN address from a
/// virtual bridge address without exposing the complete pairing URL.
pub fn advertised_endpoints() -> Vec<AdvertisedEndpoint> {
    let primary = advertised_host();
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    let primary_interface = interfaces
        .iter()
        .find(|interface| interface.ip().to_string() == primary)
        .map(|interface| interface.name.clone())
        .unwrap_or_else(|| {
            if primary == "127.0.0.1" {
                "本机".to_string()
            } else {
                "默认路由".to_string()
            }
        });
    let mut endpoints = vec![AdvertisedEndpoint {
        host: primary.clone(),
        interface: primary_interface,
    }];
    let mut others: Vec<AdvertisedEndpoint> = interfaces
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            std::net::IpAddr::V4(ip) if !ip.is_loopback() => Some(AdvertisedEndpoint {
                host: ip.to_string(),
                interface: interface.name,
            }),
            _ => None,
        })
        .collect();
    others.sort_by(|left, right| left.host.cmp(&right.host));
    for endpoint in others {
        if endpoint.host != primary && !endpoints.iter().any(|seen| seen.host == endpoint.host) {
            endpoints.push(endpoint);
        }
    }
    endpoints
}

/// Every non-loopback IPv4 address of this machine, with the routed address
/// first — the pairing card lists one URL per address on multi-homed hosts.
pub fn advertised_hosts() -> Vec<String> {
    advertised_endpoints()
        .into_iter()
        .map(|endpoint| endpoint.host)
        .collect()
}

/// PC → phone audio lane. `PALMPAD_AUDIO=off` disables it, `synthetic` picks
/// the tone backend for demos without a mic.
fn configure_audio(state: &Arc<AppState>) {
    match std::env::var("PALMPAD_AUDIO").as_deref() {
        Ok("off") | Ok("0") => tracing::info!("audio lane disabled (PALMPAD_AUDIO=off)"),
        Ok("synthetic") => {
            tracing::info!("audio backend synthetic tone");
            state.configure_audio(Arc::new(palmpad_media::SyntheticAudioFactory));
        }
        _ => {
            let factory = palmpad_media::platform_audio();
            if factory.available() {
                tracing::info!(backend = factory.name(), "audio backend");
                state.configure_audio(factory);
            } else {
                tracing::info!(backend = factory.name(), "audio backend unavailable");
            }
        }
    }
}

/// Phone → PC virtual microphone (Linux PipeWire source, Windows Steam
/// Streaming Microphone). The source stays alive while the desktop runs;
/// `PALMPAD_MIC=off` disables it.
fn configure_mic(state: &Arc<AppState>) {
    match std::env::var("PALMPAD_MIC").as_deref() {
        Ok("off") | Ok("0") => tracing::info!("virtual microphone disabled (PALMPAD_MIC=off)"),
        _ => match palmpad_media::platform_virtual_mic() {
            Ok(mic) => {
                tracing::info!(backend = mic.name(), "virtual microphone ready");
                state.configure_virtual_mic(mic);
            }
            Err(error) => tracing::info!(%error, "virtual microphone unavailable"),
        },
    }
}

/// PC → phone speech recognition through the OpenAI-compatible API saved in
/// `<data>/asr.json`; an empty config leaves the lane clearly disabled.
fn configure_asr(state: &Arc<AppState>, data_dir: &Path) {
    let config =
        palmpad_server::AsrApiConfig::load(&data_dir.join(palmpad_server::AsrApiConfig::FILE_NAME));
    match palmpad_server::engine_for_config(&config) {
        Ok(engine) => {
            tracing::info!(model = %config.model, "ASR API ready");
            state.configure_asr(engine);
        }
        Err(detail) => {
            tracing::info!(%detail, "ASR disabled");
            state.configure_asr(Arc::new(palmpad_server::DisabledAsr::new(detail)));
        }
    }
}

/// PC → phone screen video. `PALMPAD_VIDEO=off` disables it, `synthetic` uses
/// test frames, otherwise the Linux portal/PipeWire/H.264 backend is selected.
fn configure_video(state: &Arc<AppState>, runtime: &ServerRuntime, data_dir: &Path) {
    let config = palmpad_media::video::VideoConfig::default();
    let restore = data_dir.join("screen_cast_restore_token");
    let backend =
        palmpad_media::video::platform_video_backend(config, runtime.handle(), Some(restore));
    let status = backend.status();
    if status.available {
        tracing::info!(
            width = status.width,
            height = status.height,
            fps = status.fps,
            "video backend ready"
        );
    } else {
        tracing::info!("video sharing unavailable on this build/platform");
    }
    state.configure_video(backend);
}

/// One shared Tokio runtime for the server task and any async command work.
/// GPUI runs its own executor, so nothing here ever `tokio::spawn`s from the
/// UI thread — the UI talks to this runtime through channels only.
pub struct ServerRuntime {
    runtime: tokio::runtime::Runtime,
}

impl ServerRuntime {
    pub fn new() -> tokio::io::Result<Self> {
        Ok(Self {
            runtime: tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?,
        })
    }

    pub fn handle(&self) -> tokio::runtime::Handle {
        self.runtime.handle().clone()
    }

    /// Spawn the idle-stop supervisor on the runtime context, where
    /// `tokio::time::interval` works. GPUI's UI thread has no timer driver.
    pub fn spawn_video_idle_supervisor(&self, state: Arc<AppState>) {
        self.runtime
            .spawn(async move { palmpad_server::video_idle::run(state).await });
    }

    pub fn spawn_mic_lifecycle_supervisor(&self, state: Arc<AppState>) {
        self.runtime
            .spawn(async move { palmpad_server::mic_lifecycle::run(state).await });
    }
}

/// Assemble the whole headless side: stores, identity, text pipeline,
/// discovery and the Axum server. Every failure keeps the contract of the old
/// shell: a missing feature degrades with a warning, malformed identity is a
/// hard error, an unbindable port stops startup.
pub fn start_server(
    approver: Arc<dyn palmpad_server::PairingApprover>,
    events: async_channel::Sender<crate::bridge::UiEvent>,
    focus: crate::bridge::ShellFocus,
) -> anyhow::Result<Shell> {
    let data_dir = data_dir();
    std::fs::create_dir_all(&data_dir)?;
    let devices: Arc<dyn DeviceStore> = match SqliteDeviceStore::open(data_dir.join("devices.db")) {
        Ok(store) => Arc::new(store),
        Err(error) => {
            tracing::warn!(%error, "device store unavailable; pairings will not persist");
            Arc::new(MemoryDeviceStore::new())
        }
    };
    let input: Arc<dyn InputBackend> = palmpad_input::platform_backend();
    tracing::info!(
        backend = input.name(),
        detail = ?input.detail(),
        "input backend"
    );
    let settings = Settings::load_or_create(&data_dir.join("settings.json"));
    // Expired revoked records disappear on the first start after the window
    // passed, even if the console is never opened.
    palmpad_server::purge_revoked(devices.as_ref(), settings.devices.revoked_retention_days);
    let backend_text = Arc::new(BackendTextSink::with_mode(
        input.clone(),
        match settings.insert_mode {
            InsertMode::Paste => TextMode::Paste,
            InsertMode::Type => TextMode::Type,
            InsertMode::Direct => TextMode::Direct,
        },
    ));
    let pipeline = palmpad_server::commands::load_from_dir(&data_dir);
    let runner = palmpad_server::CommandRunner::new(input.clone());
    let command_text: Arc<dyn palmpad_server::TextSink> =
        Arc::new(palmpad_server::CommandTextSink::new(
            Arc::new(Mutex::new(pipeline)),
            Arc::new(runner),
            backend_text.clone(),
        ));
    // Mirror phone drafts into the desktop HUD and block commits that would
    // land inside a PalmPad window (its own windows own the keyboard then).
    let hud_text: Arc<dyn palmpad_server::TextSink> =
        Arc::new(crate::bridge::HudTextSink::new(command_text, events, focus));

    // Bind first: the pairing URI, the mDNS SRV record and the beacon reply
    // must all carry the port the OS actually gave us.
    let requested = std::env::var("PALMPAD_PORT")
        .ok()
        .and_then(|value| value.parse().ok());
    let runtime = ServerRuntime::new()?;
    let (listener, port) = runtime
        .handle()
        .block_on(palmpad_server::net::bind_with_fallback(
            std::net::IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            requested,
        ))
        .map_err(|error| anyhow::anyhow!("cannot bind a listening port: {error}"))?;
    let bind = format!("0.0.0.0:{port}");

    let host = advertised_host();
    let advertised = host.clone();
    tracing::info!(%host, port, "advertised address");
    // The QR carries the PC public key and every paired phone stores it, so a
    // malformed identity file must stop startup instead of re-keying devices.
    let identity_path = data_dir.join("identity.key");
    let identity = palmpad_server::Identity::load_or_create(&identity_path)
        .map_err(|error| anyhow::anyhow!("cannot use {}: {error}", identity_path.display()))?;
    let app_state = palmpad_server::AppState::with_identity(
        host, port, identity, devices, input, hud_text, approver,
    );
    app_state
        .audio_engine()
        .set_model_dir(Some(data_dir.join("models")));
    // Pipeline recording writes one WAV per DSP node under
    // audio-recordings/<session>/; the writer thread is async and never
    // touches the audio path.
    app_state
        .audio_engine()
        .set_record_dir(data_dir.join("audio-recordings"));
    app_state.configure_settings(settings.clone());
    // A failure to open history turns the feature off instead of blocking the
    // server: text must still reach the PC.
    match palmpad_server::SqliteHistoryStore::open(
        data_dir.join("history.db"),
        settings.history_limit,
    ) {
        Ok(store) => app_state.configure_history(Arc::new(store)),
        Err(error) => tracing::warn!(%error, "history store unavailable; send history is off"),
    }
    app_state.configure_apps(palmpad_server::AppRegistry::new(
        palmpad_input::platform_app_control(),
        &settings.apps,
    ));
    let downloads = downloads_dir();
    app_state
        .configure_downloads(&downloads)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    app_state
        .configure_share(downloads.join("share"))
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let audit = data_dir.join("audit.jsonl");
    app_state
        .configure_audit(&audit)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    configure_audio(&app_state);
    configure_mic(&app_state);
    configure_asr(&app_state, &data_dir);
    configure_video(&app_state, &runtime, &data_dir);
    runtime.spawn_video_idle_supervisor(app_state.clone());
    runtime.spawn_mic_lifecycle_supervisor(app_state.clone());

    // LAN HTTPS for the phone PWA (iPhone microphone needs a secure context).
    // A certificate or bind failure degrades to HTTP-only with a warning; it
    // must never stop the plain server from starting.
    let tls_startup = if palmpad_server::tls::tls_enabled_from_env() {
        let requested_tls = palmpad_server::tls::tls_port_from_env();
        let tls_dir = data_dir.join(palmpad_server::tls::TLS_DIR_NAME);
        match runtime.handle().block_on(palmpad_server::tls::bind_startup(
            &tls_dir,
            std::net::IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            requested_tls,
        )) {
            Ok(startup) => {
                app_state.configure_tls_ca(startup.material.ca.clone());
                app_state.set_tls_port(startup.port);
                Some(startup)
            }
            Err(error) => {
                tracing::warn!(%error, "https unavailable; continuing with http only");
                None
            }
        }
    } else {
        tracing::info!("https disabled (PALMPAD_TLS=off)");
        None
    };
    let tls_port = tls_startup.as_ref().map(|startup| startup.port);

    let server_name = std::env::var("PALMPAD_NAME")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(palmpad_discovery::txt::default_name);
    app_state.set_server_name(server_name.clone());
    let advert = palmpad_discovery::Advert::from_key(
        server_name,
        app_state.identity.short_fingerprint(),
        app_state.identity.public_key(),
        port,
        palmpad_core::PROTOCOL_VERSION,
    );
    let presence =
        palmpad_discovery::start(&advert, &palmpad_discovery::PresenceOptions::from_env());
    {
        let info = presence.info();
        tracing::info!(?info, "discovery");
    }

    let web_dir = self::web_dir(installed_resource_dir());
    tracing::info!(%bind, web = ?web_dir, "http server listening");
    if web_dir.is_none() {
        tracing::warn!("no web assets found; the phone page will be unavailable");
    }
    let server_state = app_state.clone();
    let web_dir_for_server = web_dir.clone();
    let router = app_with_assets(server_state, web_dir_for_server);
    let http_router = router.clone();
    runtime.handle().spawn(async move {
        let app = http_router.into_make_service_with_connect_info::<std::net::SocketAddr>();
        let listener = axum::serve::ListenerExt::tap_io(listener, |stream| {
            if let Err(error) = stream.set_nodelay(true) {
                tracing::warn!(%error, "cannot set TCP_NODELAY");
            }
        });
        if let Err(error) = axum::serve(listener, app).await {
            tracing::error!(%error, "server stopped");
        }
    });
    match tls_startup {
        Some(startup) => {
            let https_address = format!("https://0.0.0.0:{}", startup.port);
            let material = &startup.material;
            tracing::info!(
                address = %https_address,
                ca = if material.created_ca { "created" } else { "reused" },
                leaf = if material.renewed_leaf { "renewed" } else { "reused" },
                ca_cert = %material.ca_cert_path.display(),
                san = ?material.san_names,
                "https server listening"
            );
            tracing::info!(
                "iPhone CA profile: http://{advertised}:{port}/palm-pad-ca.mobileconfig (also /palm-pad-ca.crt)"
            );
            let config = startup.material.server_config.clone();
            runtime.handle().spawn(async move {
                if let Err(error) =
                    palmpad_server::tls::serve_tls(startup.listener, config, router).await
                {
                    tracing::error!(%error, "https server stopped");
                }
            });
        }
        None => tracing::info!("https listener inactive"),
    }

    Ok(Shell {
        runtime,
        app_state,
        text_sink: backend_text,
        bind,
        port,
        tls_port,
        downloads,
        audit,
        settings_path: data_dir.join("settings.json"),
        asr_path: data_dir.join(palmpad_server::AsrApiConfig::FILE_NAME),
        web_dir,
        presence,
    })
}

impl Shell {
    pub fn settings(&self) -> Settings {
        Settings::load(&self.settings_path)
    }

    /// The saved OpenAI-compatible speech recognition config (`asr.json`).
    pub fn asr_config(&self) -> palmpad_server::AsrApiConfig {
        palmpad_server::AsrApiConfig::load(&self.asr_path)
    }

    /// Validate, persist and apply the ASR API config, then tell live phones
    /// whether dictation is available. An empty config deletes the file (and
    /// its key) and disables the lane.
    pub fn store_asr_config(
        &self,
        config: palmpad_server::AsrApiConfig,
    ) -> Result<palmpad_server::AsrApiConfig, String> {
        let config = config.sanitized();
        if config.is_empty() {
            palmpad_server::AsrApiConfig::delete(&self.asr_path)
                .map_err(|error| format!("清除 asr.json 失败：{error}"))?;
            self.app_state
                .configure_asr(Arc::new(palmpad_server::DisabledAsr::new(
                    palmpad_server::ASR_UNCONFIGURED_DETAIL,
                )));
            self.app_state.broadcast_asr_config();
            tracing::info!("ASR disabled: API config cleared");
            return Ok(config);
        }
        if let Some(reason) = config.validation_error() {
            return Err(reason);
        }
        let engine = palmpad_server::engine_for_config(&config)?;
        config
            .save(&self.asr_path)
            .map_err(|error| format!("保存 asr.json 失败：{error}"))?;
        tracing::info!(model = %config.model, "ASR API ready");
        self.app_state.configure_asr(engine);
        self.app_state.broadcast_asr_config();
        Ok(config)
    }

    /// Sanitize, persist, and push the new settings into the running server.
    pub fn store_settings(&self, mut settings: Settings) -> Result<Settings, String> {
        settings = settings.sanitized();
        settings
            .save(&self.settings_path)
            .map_err(|error| error.to_string())?;
        self.app_state.configure_settings(settings.clone());
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::{advertised_hosts, resolve_web_dir};
    use std::path::Path;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "palmpad-desktop-webdir-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn with_index(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("index.html"), b"<html></html>").unwrap();
    }

    use std::path::PathBuf;

    #[test]
    fn an_explicit_web_dir_wins() {
        let root = temp_dir("explicit");
        let explicit = root.join("explicit");
        let resources = root.join("resources");
        with_index(&explicit);
        with_index(&resources.join("web"));
        assert_eq!(
            resolve_web_dir(Some(explicit.clone()), Some(resources)),
            Some(explicit)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_installed_resource_dir_is_found() {
        // An installed deb keeps the resources under /usr/lib/PalmPad.
        let root = temp_dir("installed");
        let resources = root.join("resources");
        with_index(&resources.join("web"));
        assert_eq!(
            resolve_web_dir(None, Some(resources.clone())),
            Some(resources.join("web"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_portable_sibling_web_dir_is_found() {
        // The Windows zip keeps palmpad.exe and web/ side by side; launching
        // the exe directly must still serve the PWA.
        let root = temp_dir("portable");
        let exe_dir = root.join("app");
        with_index(&exe_dir.join("web"));
        let resource = super::resource_dir_for(&exe_dir);
        assert_eq!(resource, exe_dir);
        assert_eq!(
            resolve_web_dir(None, Some(resource)),
            Some(exe_dir.join("web"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_macos_app_bundle_resources_dir_is_found() {
        // A macOS .app keeps the executable in Contents/MacOS and the PWA in
        // Contents/Resources/web.
        let root = temp_dir("macos-resources");
        let exe_dir = root.join("PalmPad.app/Contents/MacOS");
        std::fs::create_dir_all(&exe_dir).unwrap();
        with_index(&root.join("PalmPad.app/Contents/Resources/web"));
        let resource = super::resource_dir_for(&exe_dir);
        assert_eq!(resource, exe_dir.join("../Resources"));
        let found = resolve_web_dir(None, Some(resource)).expect("bundle web dir");
        assert!(found.ends_with("Resources/web"), "{}", found.display());
        assert!(found.join("index.html").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_installed_layout_still_falls_back_to_lib() {
        let root = temp_dir("layout");
        let exe_dir = root.join("usr/bin");
        std::fs::create_dir_all(&exe_dir).unwrap();
        with_index(&root.join("usr/lib/PalmPad/web"));
        let resource = super::resource_dir_for(&exe_dir);
        let found = resolve_web_dir(None, Some(resource)).expect("installed web dir");
        assert!(found.ends_with("PalmPad/web"), "{}", found.display());
        assert!(found.join("index.html").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_resource_dir_is_not_served() {
        // No index.html means the resource dir must not be returned.
        let root = temp_dir("empty");
        let resources = root.join("resources");
        std::fs::create_dir_all(resources.join("web")).unwrap();
        assert_ne!(
            resolve_web_dir(None, Some(resources.clone())),
            Some(resources.join("web"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn advertised_hosts_start_with_the_routed_address() {
        let hosts = advertised_hosts();
        assert!(!hosts.is_empty());
        assert_eq!(hosts[0], super::advertised_host());
        assert!(hosts
            .iter()
            .all(|host| host.parse::<std::net::Ipv4Addr>().is_ok()));
    }

    #[test]
    fn advertised_endpoints_are_labelled_and_unique() {
        let endpoints = super::advertised_endpoints();
        assert!(!endpoints.is_empty());
        assert_eq!(endpoints[0].host, super::advertised_host());
        assert!(endpoints
            .iter()
            .all(|endpoint| !endpoint.interface.is_empty()));
        let mut hosts: Vec<_> = endpoints.iter().map(|endpoint| &endpoint.host).collect();
        hosts.sort();
        hosts.dedup();
        assert_eq!(hosts.len(), endpoints.len());
    }
}
