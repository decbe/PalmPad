//! Headless PalmPad server.
//!
//! Usage:
//!
//! - `palmpad [BIND_ADDR]` (default `127.0.0.1:12000`) — serve.
//! - `palmpad migrate [--from DIR] [--to DIR] [--dry-run] [--replace]
//!   [--report FILE]` — import the legacy Python app's `dictionary.json`,
//!   `commands.json` and `settings.json`.
//! - `palmpad diagnose [--json] [--export FILE] [--audit-tail N]
//!   [--data-dir DIR]` — version, platform, config summary, audit tail and the
//!   device list, with content redacted.
//! - `palmpad audit status|export [FILE]|rotate [--data-dir DIR]
//!   [--max-bytes N] [--keep N]` — inspect, export or rotate the audit log
//!   without starting the server.
//!
//! On startup it prints a one-time `palmpad://pair?...` URI (also usable as a
//! QR payload). First pairing asks for a matching 6-digit code on stdin; later
//! connections from the same device use Noise `IK` and need no prompt.

use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use palmpad_input::{InputBackend, TextMode};
use palmpad_server::audit::{AuditLog, RotationPolicy, DEFAULT_KEEP, DEFAULT_MAX_BYTES};
use palmpad_server::diagnostics::DEFAULT_AUDIT_TAIL;
use palmpad_server::pairing::PairingApprover;
use palmpad_server::{
    app_with_assets, AppState, AsrEngine as _, BackendTextSink, DeviceStore, DiagnosticReport,
    LoggingTextSink, MemoryDeviceStore, SqliteDeviceStore, TextSink,
};

struct CliApprover;

impl PairingApprover for CliApprover {
    fn approve(&self, sas: &str, device_name: &str) -> bool {
        println!();
        println!("  New device \"{device_name}\" wants to pair.");
        println!("  Verify the code shown on the phone: {sas}");
        print!("  Approve? [y/N] ");
        let _ = std::io::stdout().flush();

        let mut line = String::new();
        match std::io::stdin().lock().read_line(&mut line) {
            Ok(0) | Err(_) => false,
            Ok(_) => matches!(line.trim(), "y" | "Y" | "yes" | "YES"),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("migrate") {
        args.remove(0);
        return run_migrate(&args);
    }
    if args.first().map(String::as_str) == Some("diagnose") {
        args.remove(0);
        return run_diagnose(&args);
    }
    if args.first().map(String::as_str) == Some("audit") {
        args.remove(0);
        return run_audit(&args);
    }
    let bind = args
        .first()
        .cloned()
        .unwrap_or_else(|| "127.0.0.1:12000".to_string());

    let addr: std::net::SocketAddr = bind.parse()?;
    let requested_port = addr.port();
    // Bind before the heavier setup: a busy port is reported immediately, and
    // everything below (pairing URI, mDNS SRV, beacon reply) must carry the
    // port the OS actually gave us.
    let (listener, port) = bind_listener(addr, requested_port).await?;
    if port != requested_port {
        println!("port {requested_port} is busy; using {port}");
    }
    let host = advertised_host(addr.ip());
    let lan = format!("{host}:{port}");

    #[cfg(target_os = "linux")]
    let (input, input_name): (Arc<dyn InputBackend>, &'static str) = {
        let backend = palmpad_input::LinuxBackend::new();
        let name = backend.backend_name();
        (Arc::new(backend), name)
    };
    #[cfg(target_os = "windows")]
    let (input, input_name): (Arc<dyn InputBackend>, &'static str) =
        (palmpad_input::platform_backend(), "windows-sendinput");
    #[cfg(target_os = "macos")]
    let (input, input_name): (Arc<dyn InputBackend>, &'static str) =
        (palmpad_input::platform_backend(), "macos-cgevent");
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    let (input, input_name): (Arc<dyn InputBackend>, &'static str) =
        (palmpad_input::platform_backend(), "unsupported");
    let input_detail = input.detail();

    let (devices, store_name): (Arc<dyn DeviceStore>, String) = match open_device_store() {
        Ok(store) => (Arc::new(store), "sqlite".to_string()),
        Err(error) => {
            eprintln!("warning: device store unavailable ({error}); pairings will not persist");
            (Arc::new(MemoryDeviceStore::new()), "memory".to_string())
        }
    };

    let log_text = std::env::var("PALMPAD_TEXT_SINK").as_deref() == Ok("log");
    // Imported or hand-edited PC settings: insertion mode and phone defaults.
    let settings = palmpad_server::Settings::load_or_create(&data_dir().join("settings.json"));
    // `PALMPAD_TEXT_MODE` wins when set (one-off runs and tests); otherwise the
    // settings file decides.
    let text_mode = match std::env::var("PALMPAD_TEXT_MODE").as_deref() {
        Ok("type") => TextMode::Type,
        Ok("direct") => TextMode::Direct,
        Ok("paste") => TextMode::Paste,
        _ => match settings.insert_mode {
            palmpad_server::InsertMode::Paste => TextMode::Paste,
            palmpad_server::InsertMode::Type => TextMode::Type,
            palmpad_server::InsertMode::Direct => TextMode::Direct,
        },
    };

    let base_text: Arc<dyn TextSink> = if log_text {
        Arc::new(LoggingTextSink)
    } else {
        Arc::new(BackendTextSink::with_mode(input.clone(), text_mode))
    };

    // Dictionary rewrites and commands run on the PC before insertion.
    let pipeline = palmpad_server::commands::load_from_dir(&data_dir());
    let rules = (pipeline.dictionary_len(), pipeline.command_len());
    let runner = palmpad_server::CommandRunner::new(input.clone());
    let text: Arc<dyn TextSink> = Arc::new(palmpad_server::CommandTextSink::new(
        Arc::new(std::sync::Mutex::new(pipeline)),
        Arc::new(runner),
        base_text,
    ));

    let auto_approve = std::env::var("PALMPAD_AUTO_APPROVE").as_deref() == Ok("1");
    if auto_approve {
        eprintln!("warning: auto-approving pairings (PALMPAD_AUTO_APPROVE=1)");
    }
    let approver: Arc<dyn PairingApprover> = if auto_approve {
        Arc::new(palmpad_server::AutoApprover)
    } else {
        Arc::new(CliApprover)
    };

    // The QR carries the PC public key, and every paired phone stores it. It
    // must therefore be the same after a restart, or every reboot would force a
    // re-pair. A missing key file is the first run; a malformed one is an error
    // worth surfacing rather than silently rotating the key.
    let identity_path = data_dir().join("identity.key");
    let identity = match palmpad_server::Identity::load_or_create(&identity_path) {
        Ok(identity) => identity,
        Err(error) => {
            return Err(format!(
                "cannot use {}: {error} (delete it to re-pair every device)",
                identity_path.display()
            )
            .into());
        }
    };

    let state =
        AppState::with_identity(host.clone(), port, identity, devices, input, text, approver);
    state.configure_settings(settings.clone());
    match palmpad_server::SqliteHistoryStore::open(
        data_dir().join("history.db"),
        settings.history_limit,
    ) {
        Ok(store) => state.configure_history(Arc::new(store)),
        Err(error) => eprintln!("warning: send history disabled ({error})"),
    }
    state.configure_apps(palmpad_server::AppRegistry::new(
        palmpad_input::platform_app_control(),
        &settings.apps,
    ));

    let downloads = downloads_dir();
    let files_status = match state.configure_downloads(&downloads) {
        Ok(()) => downloads.display().to_string(),
        Err(error) => format!("disabled ({error})"),
    };
    let audio_status = match std::env::var("PALMPAD_AUDIO").as_deref() {
        Ok("synthetic") => {
            state.configure_audio(Arc::new(palmpad_media::SyntheticAudioFactory));
            "synthetic tone (PALMPAD_AUDIO=synthetic)".to_string()
        }
        Ok("off") | Ok("0") => "off (PALMPAD_AUDIO=off)".to_string(),
        explicit => {
            let factory = palmpad_media::platform_audio();
            if factory.available() {
                let name = factory.name();
                state.configure_audio(factory);
                format!(
                    "{name} ({})",
                    match explicit {
                        Ok(value) => format!("PALMPAD_AUDIO={value}"),
                        Err(_) => "default; PALMPAD_AUDIO=off disables".to_string(),
                    }
                )
            } else {
                format!("unavailable ({})", factory.name())
            }
        }
    };

    #[cfg(feature = "audio")]
    let mic_status = match std::env::var("PALMPAD_MIC").as_deref() {
        Ok("off") | Ok("0") => "off (PALMPAD_MIC=off)".to_string(),
        _ => match palmpad_media::platform_virtual_mic() {
            Ok(mic) => {
                let name = mic.name();
                state.configure_virtual_mic(mic);
                format!("{name} (palmpad_mic)")
            }
            Err(error) => format!("unavailable ({error})"),
        },
    };
    #[cfg(not(feature = "audio"))]
    let mic_status = "unavailable (rebuild with --features audio)".to_string();

    let asr_status = match std::env::var("PALMPAD_ASR").as_deref() {
        Ok("off") | Ok("0") => {
            state.configure_asr(Arc::new(palmpad_server::DisabledAsr::new(
                "电脑端已关闭语音识别（PALMPAD_ASR=off）",
            )));
            "off (PALMPAD_ASR=off)".to_string()
        }
        _ => {
            let engine = palmpad_server::LocalAsr::from_env();
            let status = engine.status();
            let label = if status.available {
                "transcribe-cpp + SenseVoice (local)".to_string()
            } else {
                format!(
                    "unavailable ({})",
                    status.detail.unwrap_or_else(|| "not configured".into())
                )
            };
            state.configure_asr(Arc::new(engine));
            label
        }
    };

    let video_status = {
        let config = palmpad_media::video::VideoConfig::default();
        let backend = palmpad_media::video::platform_video_backend(
            config,
            tokio::runtime::Handle::current(),
            Some(data_dir().join("screen_cast_restore_token")),
        );
        let status = backend.status();
        let label = match std::env::var("PALMPAD_VIDEO").as_deref() {
            Ok("synthetic") => "synthetic frames (PALMPAD_VIDEO=synthetic)".to_string(),
            Ok("off") | Ok("0") => "off (PALMPAD_VIDEO=off)".to_string(),
            _ if status.available => {
                #[cfg(target_os = "linux")]
                let backend = "ScreenCast portal + PipeWire + H.264";
                #[cfg(target_os = "macos")]
                let backend = "ScreenCaptureKit + VideoToolbox";
                #[cfg(target_os = "windows")]
                let backend = "DXGI + Media Foundation/OpenH264";
                #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
                let backend = "screen capture";
                format!(
                    "{backend} ({}x{}@{} {} kbps)",
                    status.width, status.height, status.fps, status.bitrate_kbps
                )
            }
            _ => "unavailable (rebuild with --features video)".to_string(),
        };
        let share_on_start = matches!(
            std::env::var("PALMPAD_VIDEO_SHARE").as_deref(),
            Ok("1" | "on" | "true" | "yes")
        );
        if share_on_start {
            backend.set_enabled(true);
        }
        state.configure_video(backend);
        if share_on_start {
            state.update_video_grace();
            format!("{label} [sharing requested at startup]")
        } else {
            label
        }
    };

    let share_dir = share_dir();
    let share_status = match state.configure_share(&share_dir) {
        Ok(()) => share_dir.display().to_string(),
        Err(error) => format!("disabled ({error})"),
    };

    let audit_path = data_dir().join("audit.jsonl");
    let audit_status = match state.configure_audit(&audit_path) {
        Ok(()) => audit_path.display().to_string(),
        Err(error) => format!("disabled ({error})"),
    };

    let web_dir = web_dir();

    // LAN HTTPS for the phone PWA: local CA + leaf certificate on its own
    // listener. Any failure keeps the plain HTTP server running with a warning.
    let tls_startup = if palmpad_server::tls::tls_enabled_from_env() {
        let requested_tls = palmpad_server::tls::tls_port_from_env();
        let tls_dir = data_dir().join(palmpad_server::tls::TLS_DIR_NAME);
        match palmpad_server::tls::bind_startup(&tls_dir, addr.ip(), requested_tls).await {
            Ok(startup) => {
                state.configure_tls_ca(startup.material.ca.clone());
                state.set_tls_port(startup.port);
                Some(startup)
            }
            Err(error) => {
                eprintln!("warning: https unavailable ({error}); continuing with http only");
                None
            }
        }
    } else {
        None
    };

    let server_name = std::env::var("PALMPAD_NAME")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(palmpad_discovery::txt::default_name);
    state.set_server_name(server_name.clone());
    // Advertising is pointless on a loopback bind: no phone can reach it. On a
    // LAN bind it starts before the first phone can ask, and stays alive until
    // the process exits (drop sends the mDNS goodbye packets).
    let options = palmpad_discovery::PresenceOptions::from_env();
    let presence = if addr.ip().is_loopback() {
        None
    } else {
        let advert = palmpad_discovery::Advert::from_key(
            server_name,
            state.identity.short_fingerprint(),
            state.identity.public_key(),
            port,
            palmpad_core::PROTOCOL_VERSION,
        );
        Some(palmpad_discovery::start(&advert, &options))
    };

    println!("palmpad listening on http://{lan} (bind {bind})");
    println!("health:  http://{lan}/health");
    println!("manage:  http://127.0.0.1:{port}/devices (loopback only)");
    match &tls_startup {
        Some(startup) => {
            let material = &startup.material;
            println!(
                "https:   https://{host}:{} (ca {}, leaf {})",
                startup.port,
                if material.created_ca {
                    "created"
                } else {
                    "reused"
                },
                if material.renewed_leaf {
                    "renewed"
                } else {
                    "reused"
                }
            );
            println!(
                "ca:      http://{host}:{port}/palm-pad-ca.mobileconfig (or /palm-pad-ca.crt)"
            );
        }
        None if palmpad_server::tls::tls_enabled_from_env() => {
            println!("https:   off (failed to start)");
        }
        None => println!("https:   off (PALMPAD_TLS=off)"),
    }
    match &presence {
        Some(presence) if presence.info().is_visible() => {
            let info = presence.info();
            println!(
                "find:    mdns={} beacon={} ({})",
                info.mdns,
                info.beacon,
                info.instance.as_deref().unwrap_or("-")
            );
        }
        Some(presence) => eprintln!("find:    unavailable ({:?})", presence.info().errors),
        None => println!("find:    off (bound to loopback)"),
    }
    match input_detail {
        Some(detail) => println!("input:   {input_name} ({detail})"),
        None => println!("input:   {input_name}"),
    }
    println!("devices: {store_name}");
    println!(
        "text:    {}",
        if log_text {
            "log".to_string()
        } else {
            format!("{text_mode:?}").to_lowercase()
        }
    );
    println!(
        "rules:   {} dictionary, {} commands (from {})",
        rules.0,
        rules.1,
        data_dir().display()
    );
    println!(
        "settings: insert={}, send={}, quick={} (from {})",
        settings.insert_mode.as_str(),
        settings.send_mode.as_str(),
        settings.quick_actions.len(),
        data_dir().join("settings.json").display()
    );
    println!("files:   {files_status}");
    println!("audit:   {audit_status}");
    println!("share:   {share_status}");
    println!("audio:   {audio_status}");
    println!("mic:     {mic_status}");
    println!("asr:     {asr_status}");
    println!("video:   {video_status}");
    println!(
        "web:     {}",
        web_dir
            .as_ref()
            .map(|dir| dir.display().to_string())
            .unwrap_or_else(|| "not served (build web/ or set PALMPAD_WEB_DIR)".into())
    );

    let pairing = state.rotate_pairing_token();
    println!("pair:    {}", pairing.uri);
    println!("open:    {}", pairing.web_url);
    if let Some(url) = &pairing.web_url_tls {
        println!("open-tls: {url}");
    }
    println!("(the pairing token is single-use and expires in 120s)");
    print_qr(pairing.preferred_web_url());

    let router = app_with_assets(state.clone(), web_dir);
    tokio::spawn({
        let state = state.clone();
        async move { palmpad_server::video_idle::run(state).await }
    });
    if let Some(startup) = tls_startup {
        let config = startup.material.server_config.clone();
        let tls_router = router.clone();
        tokio::spawn(async move {
            if let Err(error) =
                palmpad_server::tls::serve_tls(startup.listener, config, tls_router).await
            {
                eprintln!("warning: HTTPS server stopped ({error})");
            }
        });
    }
    // Audio and pointer frames are small and latency-sensitive; Nagle would
    // batch them into an extra round trip.
    let listener = axum::serve::ListenerExt::tap_io(listener, |stream| {
        let _ = stream.set_nodelay(true);
    });
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

/// `palmpad migrate`: convert the legacy Python app's config.
///
/// The importer is deliberately conservative: it refuses to overwrite existing
/// files without `--replace`, reports every dropped or rewritten item, and
/// never writes anything on `--dry-run`.
fn run_migrate(args: &[String]) -> Result<(), Box<dyn Error>> {
    let mut from: Option<PathBuf> = None;
    let mut to: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut replace = false;
    let mut report_path: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        let mut value = || -> Result<String, Box<dyn Error>> {
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("{arg} needs a value").into())
        };
        match arg {
            "--from" => from = Some(PathBuf::from(value()?)),
            "--to" => to = Some(PathBuf::from(value()?)),
            "--report" => report_path = Some(PathBuf::from(value()?)),
            "--dry-run" => dry_run = true,
            "--replace" => replace = true,
            "-h" | "--help" => {
                print_migrate_help();
                return Ok(());
            }
            other => {
                eprintln!("unknown migrate option: {other}");
                print_migrate_help();
                return Err("invalid arguments".into());
            }
        }
        index += 1;
    }

    let from = match from.or_else(palmpad_server::migrate::default_legacy_dir) {
        Some(dir) => dir,
        None => {
            return Err("cannot locate the legacy config directory; pass --from DIR".into());
        }
    };
    if !from.is_dir() {
        return Err(format!(
            "legacy config directory not found: {} (pass --from DIR)",
            from.display()
        )
        .into());
    }
    let to = to.unwrap_or_else(data_dir);

    println!("from: {}", from.display());
    println!("to:   {}", to.display());
    if dry_run {
        println!("mode: dry run (nothing is written)");
    }

    let imported = palmpad_server::read_legacy(&from);
    print!("{}", imported.report());

    if let Some(path) = report_path {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        let report = palmpad_server::migrate::ImportReport::from(&imported);
        let text = serde_json::to_string_pretty(&report)?;
        std::fs::write(&path, text)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        println!("\nreport: {}", path.display());
    }

    if dry_run {
        return Ok(());
    }

    let written = palmpad_server::write_imported(&imported, &to, replace)?;
    for path in written {
        println!("wrote: {}", path.display());
    }
    println!(
        "\nRestart the server to load the imported rules. Original files in {} are untouched.",
        from.display()
    );
    Ok(())
}

fn print_migrate_help() {
    println!(
        "\
palmpad migrate — import the legacy Python PhoneMic config

Usage: palmpad migrate [options]

  --from DIR     legacy config dir (default: the old app's location)
  --to DIR       target data dir (default: this app's data dir)
  --dry-run      report what would happen, write nothing
  --replace      overwrite existing dictionary.json/commands.json/settings.json
  --report FILE  also write the full report as JSON

Reads dictionary.json, commands.json and settings.json, validates them, and
reports every imported, rewritten, dropped and rejected item."
    );
}

/// `palmpad diagnose`: what this install is and what it has done.
///
/// The report is built to be safe to paste into a bug report: recognised text,
/// clipboard content and file bytes are redacted, and devices show only a key
/// prefix. `--json` is for tooling, `--export` writes the same bytes to a file.
fn run_diagnose(args: &[String]) -> Result<(), Box<dyn Error>> {
    let mut json = false;
    let mut export: Option<PathBuf> = None;
    let mut audit_tail = DEFAULT_AUDIT_TAIL;
    let mut dir: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        let mut value = || -> Result<String, Box<dyn Error>> {
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("{arg} needs a value").into())
        };
        match arg {
            "--json" => json = true,
            "--export" => export = Some(PathBuf::from(value()?)),
            "--audit-tail" => {
                let raw = value()?;
                audit_tail = raw
                    .parse()
                    .map_err(|_| format!("--audit-tail needs a number, got {raw:?}"))?;
            }
            "--data-dir" => dir = Some(PathBuf::from(value()?)),
            "-h" | "--help" => {
                print_diagnose_help();
                return Ok(());
            }
            other => {
                eprintln!("unknown diagnose option: {other}");
                print_diagnose_help();
                return Err("invalid arguments".into());
            }
        }
        index += 1;
    }

    let dir = dir.unwrap_or_else(data_dir);
    let (devices, warnings) = load_devices_for_report(&dir);
    let report =
        DiagnosticReport::collect(&dir, audit_tail, devices, environment_snapshot(), warnings);

    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", report.render());
    }
    if let Some(path) = export {
        report.export(&path)?;
        eprintln!("exported: {}", path.display());
    }
    Ok(())
}

fn print_diagnose_help() {
    println!(
        "\
palmpad diagnose — print a shareable summary of this install

Usage: palmpad diagnose [options]

  --json           print the report as JSON instead of text
  --export FILE    also write the report to FILE (JSON)
  --audit-tail N   how many recent audit events to include (default {DEFAULT_AUDIT_TAIL})
  --data-dir DIR   inspect DIR instead of this app's data dir

The report lists the version, platform, config counts, loaded settings, the
audit log tail, and paired devices. Recognised text, clipboard content, file
bytes and full device keys are never included."
    );
}

fn print_audit_help() {
    println!(
        "\
palmpad audit — inspect, export or rotate the JSONL audit log

Usage: palmpad audit <status|export|rotate> [options]

  status             print the log path, rotation policy and segment sizes
  export [FILE]      write every segment, oldest first, to FILE
                     (default: audit-export.jsonl in the current directory)
  rotate             move the live log to audit.1.jsonl now

Options:
  --data-dir DIR     use DIR instead of this app's data dir
  --keep N           how many rotated segments to keep (default {DEFAULT_KEEP})
  --max-bytes N      the size the server rotates at; 0 disables size rotation
                     (default {DEFAULT_MAX_BYTES})

Defaults also follow PALMPAD_AUDIT_MAX_BYTES / PALMPAD_AUDIT_KEEP.

These commands read the files directly; they never start the server."
    );
}

/// `palmpad audit`: operate on the log without a running server.
///
/// The log is a plain JSONL file (plus rotated segments), so this reads and
/// writes it directly. `status` and `export` must not create an empty file on a
/// fresh install, which is why the log is opened with `open_existing`.
fn run_audit(args: &[String]) -> Result<(), Box<dyn Error>> {
    let command = match args.first().map(String::as_str) {
        Some("status") => "status",
        Some("export") => "export",
        Some("rotate") => "rotate",
        Some("-h") | Some("--help") | None => {
            print_audit_help();
            return Ok(());
        }
        Some(other) => {
            eprintln!("unknown audit command: {other}");
            print_audit_help();
            return Err("invalid arguments".into());
        }
    };

    let env_policy = RotationPolicy::from_env();
    let mut dir = data_dir();
    let mut keep = env_policy.keep;
    let mut max_bytes = env_policy.max_bytes;
    let mut target: Option<PathBuf> = None;
    let mut index = 1;
    while index < args.len() {
        let arg = args[index].clone();
        match arg.as_str() {
            "--data-dir" => {
                index += 1;
                dir = PathBuf::from(args.get(index).cloned().ok_or("--data-dir needs a value")?);
            }
            "--keep" => {
                index += 1;
                let raw = args.get(index).ok_or("--keep needs a number")?;
                keep = raw
                    .parse()
                    .map_err(|_| format!("--keep needs a number, got {raw:?}"))?;
            }
            "--max-bytes" => {
                index += 1;
                let raw = args.get(index).ok_or("--max-bytes needs a number")?;
                let bytes: u64 = raw
                    .parse()
                    .map_err(|_| format!("--max-bytes needs a number, got {raw:?}"))?;
                max_bytes = (bytes > 0).then_some(bytes);
            }
            "-h" | "--help" => {
                print_audit_help();
                return Ok(());
            }
            other if command == "export" && !other.starts_with('-') && target.is_none() => {
                target = Some(PathBuf::from(other));
            }
            other => {
                eprintln!("unknown audit option: {other}");
                print_audit_help();
                return Err("invalid arguments".into());
            }
        }
        index += 1;
    }
    if keep == 0 {
        return Err("--keep must be at least 1".into());
    }

    let policy = match max_bytes {
        Some(bytes) => RotationPolicy::size_based(bytes, keep),
        None => RotationPolicy::manual(keep),
    };
    let log = AuditLog::disabled();
    log.open_existing(dir.join("audit.jsonl"), policy);

    match command {
        "status" => {
            let path = log.path().expect("path was set above");
            println!("audit log: {}", path.display());
            match max_bytes {
                Some(bytes) => {
                    println!("policy:    rotate at {bytes} bytes, keep {keep} segment(s)")
                }
                None => println!("policy:    no size rotation, keep {keep} segment(s)"),
            }
            let segments = log.segments();
            if segments.is_empty() {
                println!("files:     none (the server has not written anything yet)");
            } else {
                println!("files:     {} (oldest first)", segments.len());
                for segment in &segments {
                    let bytes = std::fs::metadata(segment)
                        .map(|meta| meta.len())
                        .unwrap_or(0);
                    println!("  {bytes:>10}  {}", segment.display());
                }
            }
        }
        "export" => {
            let path = log.path().expect("path was set above");
            if log.segments().is_empty() {
                return Err(format!(
                    "no audit log at {} (start the server once, or pass --data-dir)",
                    path.display()
                )
                .into());
            }
            let target = target.unwrap_or_else(|| PathBuf::from("audit-export.jsonl"));
            let export = log.export_to(&target)?;
            eprintln!(
                "exported: {} ({} line(s) from {} file(s), {} bytes)",
                target.display(),
                export.lines,
                export.files,
                export.bytes
            );
        }
        "rotate" => match log.rotate_now()? {
            Some(path) => println!("rotated: {}", path.display()),
            None => println!("nothing to rotate (no log, or it is empty)"),
        },
        _ => unreachable!("command is one of status/export/rotate"),
    }
    Ok(())
}

/// Paired devices, read without touching the registry.
///
/// `open_read_only` refuses to create the file, so diagnosing a fresh install
/// cannot leave an empty `devices.db` behind. A failure here is a warning: the
/// rest of the report is still useful.
fn load_devices_for_report(dir: &std::path::Path) -> (Vec<palmpad_server::Device>, Vec<String>) {
    let path = dir.join("devices.db");
    if !path.is_file() {
        return (
            Vec::new(),
            vec![format!(
                "no device registry at {} (no phone has paired yet)",
                path.display()
            )],
        );
    }
    match SqliteDeviceStore::open_read_only(&path) {
        Ok(store) => (store.all(), Vec::new()),
        Err(error) => (
            Vec::new(),
            vec![format!("cannot read {}: {error}", path.display())],
        ),
    }
}

/// The `PALMPAD_*` switches in effect, so a report explains its own behaviour.
fn environment_snapshot() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for (key, value) in std::env::vars() {
        if !key.starts_with("PALMPAD_") {
            continue;
        }
        let secret = ["TOKEN", "SECRET", "KEY", "PASSWORD"]
            .iter()
            .any(|marker| key.contains(marker));
        map.insert(
            key,
            if secret {
                "[redacted]".to_string()
            } else {
                value
            },
        );
    }
    map
}

/// Terminal QR for the PWA pairing URL. Skipped when stdout is not a terminal
/// so piped logs and test harnesses stay readable.
fn print_qr(url: &str) {
    use std::io::IsTerminal;

    if !std::io::stdout().is_terminal() {
        return;
    }
    match qrcode::QrCode::new(url.as_bytes()) {
        Ok(code) => {
            let rendered = code
                .render::<qrcode::render::unicode::Dense1x2>()
                .quiet_zone(true)
                .build();
            println!("\n扫描这个二维码打开手机页面：\n{rendered}");
        }
        Err(error) => eprintln!("warning: cannot render QR ({error})"),
    }
}

fn web_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PALMPAD_WEB_DIR") {
        let dir = PathBuf::from(dir);
        return dir.join("index.html").is_file().then_some(dir);
    }
    let default = PathBuf::from("web/dist");
    default.join("index.html").is_file().then_some(default)
}

fn open_device_store() -> Result<SqliteDeviceStore, Box<dyn Error>> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    Ok(SqliteDeviceStore::open(dir.join("devices.db"))?)
}

fn downloads_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PALMPAD_DOWNLOAD_DIR") {
        return dir.into();
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join("Downloads").join("PalmPad");
    }
    data_dir().join("incoming")
}

fn share_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PALMPAD_SHARE_DIR") {
        return dir.into();
    }
    downloads_dir().join("share")
}

fn data_dir() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("PALMPAD_DATA_DIR") {
        return dir.into();
    }
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return std::path::PathBuf::from(dir).join("palmpad");
    }
    let home = std::env::var_os("HOME").unwrap_or_else(|| ".".into());
    std::path::PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("palmpad")
}

/// Bind the requested address. A port in the documented 12000–12099 range
/// falls forward to the next free one; an explicit port outside it is strict.
async fn bind_listener(
    addr: std::net::SocketAddr,
    requested: u16,
) -> Result<(tokio::net::TcpListener, u16), Box<dyn Error>> {
    use palmpad_server::net::{DEFAULT_PORT, LAST_PORT};
    if (DEFAULT_PORT..=LAST_PORT).contains(&requested) {
        let (listener, port) =
            palmpad_server::net::bind_in_range(addr.ip(), requested, LAST_PORT).await?;
        Ok((listener, port))
    } else {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        let port = listener.local_addr()?.port();
        Ok((listener, port))
    }
}

fn advertised_host(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(v4) if v4.is_unspecified() => local_ipv4()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "127.0.0.1".to_string()),
        std::net::IpAddr::V6(v6) if v6.is_unspecified() => "127.0.0.1".to_string(),
        other => other.to_string(),
    }
}

/// Best-effort LAN address discovery via a UDP socket (no packets are sent).
fn local_ipv4() -> Option<std::net::Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.168.255.255:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(v4) => Some(v4),
        std::net::IpAddr::V6(_) => None,
    }
}
