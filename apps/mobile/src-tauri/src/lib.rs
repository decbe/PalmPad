//! Android/iOS shell. The Svelte UI is bundled from `web/dist`; later
//! milestones move transport and audio into this Rust host.
//!
//! This file owns LAN discovery: mDNS browsing, a UDP beacon probe and a
//! unicast deep scan. The WebView only ranks the results and runs the Noise
//! handshake — discovery never authenticates anything by itself.
//!
//! Microphone access for the composer's voice button goes through the WebView's `getUserMedia`.
//! The generated `RustWebChromeClient` maps `RESOURCE_AUDIO_CAPTURE` to the
//! Android `RECORD_AUDIO`/`MODIFY_AUDIO_SETTINGS` runtime permissions, so the
//! manifest declares them and nothing else is needed in this file.

use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use palmpad_discovery::{beacon, browse::BrowseUpdate, browse::Browser, scan, FoundServer, Source};
use palmpad_discovery::{Subnet, DEFAULT_BEACON_PORT, DEFAULT_TCP_PORT};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

const DISCOVERY_EVENT: &str = "palmpad:discovery";
const BEACON_RESCAN: Duration = Duration::from_secs(5);
const BEACON_TTL: Duration = Duration::from_secs(15);
const EMIT_INTERVAL: Duration = Duration::from_millis(150);

/// The wire shape the Svelte UI consumes. `source` mirrors `Source`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Announcement {
    name: String,
    fp: String,
    pk: String,
    host: String,
    port: u16,
    source: String,
    rtt_ms: Option<u32>,
    local: bool,
}

#[derive(Default)]
struct DiscoveryHub {
    running: Mutex<Option<Arc<AtomicBool>>>,
    task: Mutex<Option<JoinHandle<()>>>,
    snapshot: Arc<Mutex<Vec<Announcement>>>,
}

/// Start (or reuse) the background browser. Called once from `setup` so the
/// first snapshot is usually ready before the WebView asks, and again when the
/// page calls `discovery_start`.
fn start_hub(app: AppHandle, hub: &DiscoveryHub) -> Result<(), String> {
    let mut task = hub.task.lock().map_err(|_| "discovery lock poisoned")?;
    if task.is_some() {
        return Ok(());
    }
    let running = Arc::new(AtomicBool::new(true));
    *hub.running.lock().map_err(|_| "discovery lock poisoned")? = Some(Arc::clone(&running));
    let snapshot = Arc::clone(&hub.snapshot);
    let handle = std::thread::Builder::new()
        .name("palmpad-discovery".to_owned())
        .spawn(move || discovery_loop(app, running, snapshot))
        .map_err(|error| error.to_string())?;
    *task = Some(handle);
    Ok(())
}

fn stop_hub(hub: &DiscoveryHub) {
    if let Ok(mut running) = hub.running.lock() {
        if let Some(flag) = running.take() {
            flag.store(false, Ordering::Relaxed);
        }
    }
    if let Ok(mut task) = hub.task.lock() {
        if let Some(handle) = task.take() {
            let _ = handle.join();
        }
    }
    if let Ok(mut snapshot) = hub.snapshot.lock() {
        snapshot.clear();
    }
}

fn discovery_loop(
    app: AppHandle,
    running: Arc<AtomicBool>,
    snapshot: Arc<Mutex<Vec<Announcement>>>,
) {
    let browser = match Browser::start() {
        Ok(browser) => browser,
        Err(error) => {
            eprintln!("palmpad: mDNS browse unavailable: {error}");
            return;
        }
    };
    let mut mdns: HashMap<String, Vec<Announcement>> = HashMap::new();
    let mut beacons: Vec<(Instant, Announcement)> = Vec::new();
    let mut subnets = local_subnets();
    let mut dirty = true;
    let mut last_emit = Instant::now() - EMIT_INTERVAL;
    let mut last_beacon = Instant::now() - BEACON_RESCAN;

    while running.load(Ordering::Relaxed) {
        for update in browser.poll(Duration::from_millis(100)) {
            match update {
                BrowseUpdate::Resolved { fullname, servers } => {
                    mdns.insert(
                        fullname,
                        servers
                            .into_iter()
                            .map(|server| to_announcement(server, &subnets))
                            .collect(),
                    );
                    dirty = true;
                }
                BrowseUpdate::Removed { fullname } => {
                    mdns.remove(&fullname);
                    dirty = true;
                }
            }
        }

        // Multicast is filtered on some Wi-Fi networks. The beacon is cheap
        // (two datagrams) and keeps working when mDNS does not.
        if last_beacon.elapsed() >= BEACON_RESCAN {
            subnets = local_subnets();
            beacons.retain(|(at, _)| at.elapsed() < BEACON_TTL);
            for hit in beacon::probe(DEFAULT_BEACON_PORT, Duration::from_millis(250)) {
                let local = is_local(&hit.host, &subnets);
                beacons.push((
                    Instant::now(),
                    Announcement {
                        name: hit.advert.name,
                        fp: hit.advert.fp,
                        pk: hit.advert.pk,
                        host: hit.host,
                        port: hit.advert.port,
                        source: "beacon".to_owned(),
                        rtt_ms: Some(hit.rtt_ms),
                        local,
                    },
                ));
            }
            last_beacon = Instant::now();
            dirty = true;
        }

        if dirty && last_emit.elapsed() >= EMIT_INTERVAL {
            let list = build_snapshot(&mdns, &beacons);
            if let Ok(mut current) = snapshot.lock() {
                *current = list.clone();
            }
            let _ = app.emit(DISCOVERY_EVENT, list);
            last_emit = Instant::now();
            dirty = false;
        }
    }
}

fn build_snapshot(
    mdns: &HashMap<String, Vec<Announcement>>,
    beacons: &[(Instant, Announcement)],
) -> Vec<Announcement> {
    let mut seen: HashSet<(String, String, u16)> = HashSet::new();
    let mut list = Vec::new();
    for server in mdns.values().flatten() {
        if seen.insert((server.pk.clone(), server.host.clone(), server.port)) {
            list.push(server.clone());
        }
    }
    for (at, server) in beacons {
        if at.elapsed() >= BEACON_TTL {
            continue;
        }
        if seen.insert((server.pk.clone(), server.host.clone(), server.port)) {
            list.push(server.clone());
        }
    }
    list.sort_by(|left, right| {
        (&left.pk, &left.host, left.port).cmp(&(&right.pk, &right.host, right.port))
    });
    list
}

fn to_announcement(server: FoundServer, subnets: &[Subnet]) -> Announcement {
    let local = is_local(&server.host, subnets);
    Announcement {
        name: server.advert.name,
        fp: server.advert.fp,
        pk: server.advert.pk,
        host: server.host,
        port: server.advert.port,
        source: source_label(server.source).to_owned(),
        rtt_ms: server.rtt_ms,
        local,
    }
}

fn source_label(source: Source) -> &'static str {
    match source {
        Source::Mdns => "mdns",
        Source::Beacon => "beacon",
        Source::Deep => "deep",
        Source::Probe => "probe",
        Source::History => "history",
        Source::Manual => "manual",
    }
}

fn is_local(host: &str, subnets: &[Subnet]) -> bool {
    host.parse::<Ipv4Addr>()
        .map(|ip| subnets.iter().any(|subnet| subnet.contains(ip)))
        .unwrap_or(false)
}

fn local_subnets() -> Vec<Subnet> {
    scan::local_interfaces()
        .into_iter()
        .map(|interface| Subnet::from_prefix(interface.ip, interface.prefixlen))
        .collect()
}

fn scan_now(mode: &str, ports: &[u16]) -> Vec<Announcement> {
    let subnets = local_subnets();
    let mut found = Vec::new();

    for hit in beacon::probe(DEFAULT_BEACON_PORT, Duration::from_millis(350)) {
        let local = is_local(&hit.host, &subnets);
        found.push(Announcement {
            name: hit.advert.name,
            fp: hit.advert.fp,
            pk: hit.advert.pk,
            host: hit.host,
            port: hit.advert.port,
            source: "beacon".to_owned(),
            rtt_ms: Some(hit.rtt_ms),
            local,
        });
    }

    if mode == "deep" {
        let interfaces = scan::local_interfaces();
        let exclude: Vec<Ipv4Addr> = interfaces.iter().map(|interface| interface.ip).collect();
        let hosts = scan::scan_targets(&interfaces, &exclude, 512);
        let mut scan_ports = ports.to_vec();
        if scan_ports.is_empty() {
            scan_ports = vec![DEFAULT_TCP_PORT, DEFAULT_TCP_PORT + 1, DEFAULT_TCP_PORT + 2];
        }
        let servers = scan::scan_hosts(
            &hosts,
            &scan::ScanOptions {
                ports: scan_ports,
                timeout: Duration::from_millis(200),
                // A phone can afford more sockets than the desktop default;
                // the budget still caps the whole sweep.
                concurrency: 96,
                budget: Duration::from_secs(8),
            },
        );
        for server in servers {
            found.push(to_announcement(server, &subnets));
        }
    }

    let mut seen = HashSet::new();
    found.retain(|item| seen.insert((item.pk.clone(), item.host.clone(), item.port)));
    found
}

#[tauri::command]
fn discovery_start(app: AppHandle, hub: State<'_, DiscoveryHub>) -> Result<(), String> {
    start_hub(app, &hub)
}

#[tauri::command]
fn discovery_stop(hub: State<'_, DiscoveryHub>) {
    stop_hub(&hub);
}

#[tauri::command]
fn discovery_snapshot(hub: State<'_, DiscoveryHub>) -> Vec<Announcement> {
    hub.snapshot
        .lock()
        .map(|snapshot| snapshot.clone())
        .unwrap_or_default()
}

#[tauri::command]
async fn discovery_scan(mode: String, ports: Vec<u16>) -> Result<Vec<Announcement>, String> {
    tauri::async_runtime::spawn_blocking(move || scan_now(&mode, &ports))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn discovery_probe(host: String, port: u16) -> Option<Announcement> {
    tauri::async_runtime::spawn_blocking(move || {
        let ip = host.parse::<Ipv4Addr>().ok()?;
        let (health, rtt) =
            palmpad_discovery::probe::probe_health(ip, port, Duration::from_millis(600))?;
        Some(Announcement {
            name: health.name,
            fp: health.fp,
            pk: health.pk,
            host,
            port: health.port,
            source: "probe".to_owned(),
            rtt_ms: Some(rtt),
            local: true,
        })
    })
    .await
    .ok()
    .flatten()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(DiscoveryHub::default())
        .setup(|app| {
            // Pre-warm: mDNS answers and a beacon round are usually in before
            // the WebView has finished loading, so the list is not empty on
            // the first frame.
            let hub = app.state::<DiscoveryHub>();
            if let Err(error) = start_hub(app.handle().clone(), &hub) {
                eprintln!("palmpad: discovery unavailable: {error}");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            discovery_start,
            discovery_stop,
            discovery_snapshot,
            discovery_scan,
            discovery_probe
        ])
        .run(tauri::generate_context!())
        .expect("error while running PalmPad");
}
