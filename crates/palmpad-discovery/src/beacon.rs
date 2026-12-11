//! UDP broadcast beacon: the fallback when a router filters multicast (or the
//! Android Wi-Fi driver drops it without a `MulticastLock`).
//!
//! One small datagram in, one small unicast datagram out. The reply carries the
//! TCP port, so it works even when the server had to fall back to 12001+.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::scan::Subnet;
use crate::{txt, Advert, DiscoveryError, ADVERT_SCHEMA};

/// Exactly this request triggers a reply; anything else is ignored so a port
/// scan cannot use PalmPad as a general-purpose reflector.
pub const REQUEST: &[u8] = b"PALMPAD_DISCOVER/1";
pub const REPLY_PREFIX: &str = "PALMPAD/1 ";
const SERVICE: &str = "palmpad";

#[derive(Debug, Serialize, Deserialize)]
struct ReplyWire {
    v: String,
    service: String,
    name: String,
    fp: String,
    pk: String,
    port: u16,
    protocol: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeaconHit {
    pub advert: Advert,
    pub host: String,
    pub rtt_ms: u32,
}

pub fn encode_reply(advert: &Advert) -> Option<String> {
    let wire = ReplyWire {
        v: ADVERT_SCHEMA.to_owned(),
        service: SERVICE.to_owned(),
        name: advert.name.clone(),
        fp: txt::normalize_fp(&advert.fp)?,
        pk: advert.pk.clone(),
        port: advert.port,
        protocol: advert.protocol,
    };
    if !txt::valid_public_key(&wire.pk) {
        return None;
    }
    let json = serde_json::to_string(&wire).ok()?;
    Some(format!("{REPLY_PREFIX}{json}"))
}

pub fn parse_reply(text: &str) -> Option<Advert> {
    let json = text.trim().strip_prefix(REPLY_PREFIX)?;
    let wire: ReplyWire = serde_json::from_str(json).ok()?;
    if wire.v != ADVERT_SCHEMA || wire.service != SERVICE {
        return None;
    }
    let fp = txt::normalize_fp(&wire.fp)?;
    if !txt::valid_public_key(&wire.pk) {
        return None;
    }
    Some(Advert {
        name: wire.name,
        fp,
        pk: wire.pk,
        port: wire.port,
        protocol: wire.protocol,
    })
}

pub fn parse_request(bytes: &[u8]) -> bool {
    bytes == REQUEST
}

/// Reply only on a LAN. A PalmPad exposed through port forwarding must not
/// answer internet-wide discovery probes.
pub fn is_lan_source(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback() || v4.is_private() || v4.is_link_local() {
                return true;
            }
            let octets = v4.octets();
            // 100.64.0.0/10, carrier-grade NAT.
            octets[0] == 100 && (octets[1] & 0xc0) == 64
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

/// Bracketed addresses where needed. The server currently listens on IPv4
/// only, so this is mostly defensive.
pub fn host_label(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    }
}

/// A running beacon responder. Binds `0.0.0.0:<port>`; a busy port is a
/// non-fatal error for the caller (mDNS is still available).
pub struct Responder {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    port: u16,
}

impl Responder {
    pub fn start(advert: Advert, port: u16) -> Result<Self, DiscoveryError> {
        let reply = encode_reply(&advert).ok_or(DiscoveryError::Invalid)?;
        let socket = UdpSocket::bind(("0.0.0.0", port))?;
        socket.set_read_timeout(Some(Duration::from_millis(300)))?;
        let bound = socket.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("palmpad-beacon".to_owned())
            .spawn(move || {
                let mut buffer = [0u8; 128];
                let mut last_reply: HashMap<IpAddr, Instant> = HashMap::new();
                while !stop_thread.load(Ordering::Relaxed) {
                    let (len, source) = match socket.recv_from(&mut buffer) {
                        Ok(received) => received,
                        Err(error)
                            if matches!(
                                error.kind(),
                                ErrorKind::WouldBlock | ErrorKind::TimedOut
                            ) =>
                        {
                            continue;
                        }
                        Err(_) => break,
                    };
                    if !parse_request(&buffer[..len]) || !is_lan_source(source.ip()) {
                        continue;
                    }
                    let now = Instant::now();
                    // At most four replies per second per source. Discovery
                    // sends two probes, so this never delays a real client.
                    if last_reply.get(&source.ip()).is_some_and(|previous| {
                        now.duration_since(*previous) < Duration::from_millis(250)
                    }) {
                        continue;
                    }
                    last_reply.insert(source.ip(), now);
                    if last_reply.len() > 256 {
                        last_reply
                            .retain(|_, at| now.duration_since(*at) < Duration::from_secs(60));
                    }
                    let _ = socket.send_to(reply.as_bytes(), source);
                }
            })?;
        Ok(Self {
            stop,
            handle: Some(handle),
            port: bound,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Broadcast addresses to probe: the limited broadcast address plus every
/// interface's directed broadcast, so a phone on a subnet with no default
/// route still reaches the PC.
pub fn broadcast_targets() -> Vec<Ipv4Addr> {
    let mut targets = vec![Ipv4Addr::BROADCAST];
    for interface in crate::scan::local_interfaces() {
        let broadcast = interface.broadcast.or_else(|| {
            if interface.prefixlen <= 30 {
                Some(Subnet::from_prefix(interface.ip, interface.prefixlen).broadcast())
            } else {
                None
            }
        });
        if let Some(address) = broadcast {
            if !address.is_unspecified() && !targets.contains(&address) {
                targets.push(address);
            }
        }
    }
    targets
}

/// Send the discovery request to the usual broadcast addresses. Two rounds
/// cover a single lost datagram without making the caller wait.
pub fn probe(port: u16, timeout: Duration) -> Vec<BeaconHit> {
    probe_targets(&broadcast_targets(), port, timeout)
}

/// Same as [`probe`] but against explicit addresses; used by tests and by the
/// Android shell when it knows the Wi-Fi subnet.
pub fn probe_targets(targets: &[Ipv4Addr], port: u16, timeout: Duration) -> Vec<BeaconHit> {
    let socket = match UdpSocket::bind(("0.0.0.0", 0)) {
        Ok(socket) => socket,
        Err(_) => return Vec::new(),
    };
    let _ = socket.set_broadcast(true);
    let _ = socket.set_read_timeout(Some(Duration::from_millis(25)));
    let started = Instant::now();
    let mut retried = false;
    send_all(&socket, targets, port);

    let mut hits: Vec<BeaconHit> = Vec::new();
    let mut buffer = [0u8; 1024];
    while started.elapsed() < timeout {
        if !retried && started.elapsed() >= Duration::from_millis(90) {
            send_all(&socket, targets, port);
            retried = true;
        }
        let received = match socket.recv_from(&mut buffer) {
            Ok(received) => received,
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                continue;
            }
            Err(_) => break,
        };
        let (len, source) = received;
        let Ok(text) = std::str::from_utf8(&buffer[..len]) else {
            continue;
        };
        let Some(advert) = parse_reply(text) else {
            continue;
        };
        let host = host_label(source.ip());
        let duplicate = hits.iter().any(|hit| {
            hit.advert.pk == advert.pk && hit.host == host && hit.advert.port == advert.port
        });
        if duplicate {
            continue;
        }
        let rtt_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        hits.push(BeaconHit {
            advert,
            host,
            rtt_ms,
        });
    }
    hits
}

fn send_all(socket: &UdpSocket, targets: &[Ipv4Addr], port: u16) {
    for target in targets {
        let _ = socket.send_to(REQUEST, SocketAddr::from((*target, port)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

    fn advert() -> Advert {
        Advert::new(
            "Desk",
            "0123456789ABCDEF",
            URL_SAFE_NO_PAD.encode([3u8; 32]),
            12007,
            3,
        )
    }

    #[test]
    fn reply_round_trip() {
        let text = encode_reply(&advert()).expect("reply");
        assert!(text.starts_with(REPLY_PREFIX));
        let parsed = parse_reply(&text).expect("parse");
        assert_eq!(parsed, advert());
    }

    #[test]
    fn wrong_schema_or_service_is_rejected() {
        let text = encode_reply(&advert()).expect("reply");
        let broken = text.replace("\"v\":\"1\"", "\"v\":\"2\"");
        assert!(parse_reply(&broken).is_none());
        let broken = text.replace("\"service\":\"palmpad\"", "\"service\":\"other\"");
        assert!(parse_reply(&broken).is_none());
        assert!(parse_reply("PALMPAD/1 {").is_none());
        assert!(!parse_request(b"HELLO"));
        assert!(parse_request(REQUEST));
    }

    #[test]
    fn lan_sources_only() {
        assert!(is_lan_source("192.168.1.4".parse().unwrap()));
        assert!(is_lan_source("10.0.0.4".parse().unwrap()));
        assert!(is_lan_source("172.20.1.4".parse().unwrap()));
        assert!(is_lan_source("100.64.3.4".parse().unwrap()));
        assert!(is_lan_source("127.0.0.1".parse().unwrap()));
        assert!(!is_lan_source("8.8.8.8".parse().unwrap()));
        assert!(!is_lan_source("2001:4860::1".parse().unwrap()));
    }

    #[test]
    fn responder_answers_a_probe() {
        let responder = Responder::start(advert(), 0).expect("responder");
        let hits = probe_targets(
            &[Ipv4Addr::LOCALHOST],
            responder.port(),
            Duration::from_millis(600),
        );
        assert_eq!(hits.len(), 1, "probe should see the responder");
        assert_eq!(hits[0].advert.name, "Desk");
        assert_eq!(hits[0].advert.port, 12007);
        assert_eq!(hits[0].host, "127.0.0.1");
    }
}
