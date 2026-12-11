//! Subnet enumeration and the "deep scan" fallback.
//!
//! mDNS and the UDP beacon cover the normal case. When a router drops both
//! multicast and broadcast, the only remaining option is unicast: walk the
//! local /24 and ask `/health` on the ports PalmPad is known to use. That is
//! noisy and slow, so it only runs when the user asks for it.

use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::probe::probe_health;
use crate::{Advert, FoundServer, Source, DEFAULT_TCP_PORT};

/// IPv4 network + mask, kept in host byte order so `contains` is one AND.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subnet {
    network: u32,
    mask: u32,
    prefixlen: u8,
}

impl Subnet {
    pub fn from_prefix(ip: Ipv4Addr, prefixlen: u8) -> Self {
        let prefixlen = prefixlen.min(32);
        let mask = if prefixlen == 0 {
            0
        } else {
            u32::MAX << (32 - prefixlen)
        };
        let network = u32::from(ip) & mask;
        Self {
            network,
            mask,
            prefixlen,
        }
    }

    pub fn from_mask(ip: Ipv4Addr, netmask: Ipv4Addr) -> Self {
        let mask = u32::from(netmask);
        Self {
            network: u32::from(ip) & mask,
            mask,
            prefixlen: mask.count_ones().min(32) as u8,
        }
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        (u32::from(ip) & self.mask) == self.network
    }

    pub fn network(&self) -> Ipv4Addr {
        Ipv4Addr::from(self.network)
    }

    pub fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(self.network | !self.mask)
    }

    /// Usable host addresses. A /31 has no network/broadcast reservation and a
    /// /32 is a single host, per RFC 3021 / common practice.
    pub fn host_count(&self) -> u64 {
        let total = 1u64 << (32 - self.prefixlen as u32);
        if self.prefixlen >= 31 {
            total
        } else {
            total.saturating_sub(2)
        }
    }

    pub fn hosts(&self) -> impl Iterator<Item = Ipv4Addr> {
        let base = self.network;
        let top = base | !self.mask;
        let (start, end) = if self.prefixlen >= 31 {
            (base, top)
        } else {
            (base.saturating_add(1), top.saturating_sub(1))
        };
        (start..=end).map(Ipv4Addr::from)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    pub ip: Ipv4Addr,
    pub prefixlen: u8,
    pub broadcast: Option<Ipv4Addr>,
}

/// Every non-loopback IPv4 interface. Link-local interfaces are kept: a phone
/// hotspot is often the only path between two devices.
pub fn local_interfaces() -> Vec<Interface> {
    let mut interfaces = Vec::new();
    for entry in if_addrs::get_if_addrs().unwrap_or_default() {
        let if_addrs::IfAddr::V4(v4) = entry.addr else {
            continue;
        };
        if v4.ip.is_loopback() || v4.ip.is_unspecified() {
            continue;
        }
        interfaces.push(Interface {
            name: entry.name,
            ip: v4.ip,
            prefixlen: v4.prefixlen,
            broadcast: v4.broadcast,
        });
    }
    interfaces
}

/// Expand interfaces into probe targets, capped at `max_hosts`. A /16 or
/// larger is reduced to the /24 that actually contains the interface address,
/// which is the useful range on a home or office LAN.
pub fn scan_targets(
    interfaces: &[Interface],
    exclude: &[Ipv4Addr],
    max_hosts: usize,
) -> Vec<Ipv4Addr> {
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for interface in interfaces {
        let mut subnet = Subnet::from_prefix(interface.ip, interface.prefixlen);
        if subnet.host_count() > max_hosts as u64 {
            subnet = Subnet::from_prefix(interface.ip, 24);
        }
        if subnet.host_count() > max_hosts as u64 {
            continue;
        }
        for host in subnet.hosts() {
            if exclude.contains(&host) || !seen.insert(host) {
                continue;
            }
            targets.push(host);
            if targets.len() >= max_hosts {
                return targets;
            }
        }
    }
    targets
}

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub ports: Vec<u16>,
    pub timeout: Duration,
    pub concurrency: usize,
    /// Hard stop for the whole scan; partial results are returned.
    pub budget: Duration,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            ports: vec![DEFAULT_TCP_PORT],
            timeout: Duration::from_millis(200),
            concurrency: 64,
            budget: Duration::from_secs(6),
        }
    }
}

/// Probe `hosts × ports` and keep the responses that identify a PalmPad.
pub fn scan_hosts(hosts: &[Ipv4Addr], options: &ScanOptions) -> Vec<FoundServer> {
    let mut ports = options.ports.clone();
    ports.sort_unstable();
    ports.dedup();
    ports.truncate(16);
    if hosts.is_empty() || ports.is_empty() {
        return Vec::new();
    }

    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<FoundServer>> = Mutex::new(Vec::new());
    let deadline = Instant::now() + options.budget;
    let concurrency = options.concurrency.clamp(1, 128).min(hosts.len());

    std::thread::scope(|scope| {
        for _ in 0..concurrency {
            scope.spawn(|| loop {
                if Instant::now() >= deadline {
                    break;
                }
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(host) = hosts.get(index) else {
                    break;
                };
                for port in &ports {
                    if Instant::now() >= deadline {
                        break;
                    }
                    if let Some((health, rtt)) = probe_health(*host, *port, options.timeout) {
                        let advert = Advert::new(
                            health.name,
                            health.fp,
                            health.pk,
                            health.port,
                            health.protocol,
                        );
                        results.lock().expect("scan results").push(FoundServer {
                            advert,
                            host: host.to_string(),
                            source: Source::Deep,
                            rtt_ms: Some(rtt),
                            reachable: Some(true),
                            fullname: None,
                        });
                    }
                }
            });
        }
    });

    let mut servers = results.into_inner().unwrap_or_default();
    servers.sort_by(|left, right| {
        (left.advert.fp.clone(), left.host.clone(), left.advert.port).cmp(&(
            right.advert.fp.clone(),
            right.host.clone(),
            right.advert.port,
        ))
    });
    servers.dedup_by(|left, right| {
        left.advert.fp == right.advert.fp
            && left.host == right.host
            && left.advert.port == right.advert.port
    });
    servers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subnet_math_for_a_home_lan() {
        let subnet = Subnet::from_prefix(Ipv4Addr::new(192, 168, 1, 37), 24);
        assert_eq!(subnet.network(), Ipv4Addr::new(192, 168, 1, 0));
        assert_eq!(subnet.broadcast(), Ipv4Addr::new(192, 168, 1, 255));
        assert_eq!(subnet.host_count(), 254);
        assert!(subnet.contains(Ipv4Addr::new(192, 168, 1, 1)));
        assert!(!subnet.contains(Ipv4Addr::new(192, 168, 2, 1)));
    }

    #[test]
    fn mask_form_matches_prefix_form() {
        let prefix = Subnet::from_prefix(Ipv4Addr::new(10, 1, 2, 3), 20);
        let mask = Subnet::from_mask(Ipv4Addr::new(10, 1, 2, 3), Ipv4Addr::new(255, 255, 240, 0));
        assert_eq!(prefix, mask);
    }

    #[test]
    fn scan_targets_degrades_a_large_network_to_the_local_24() {
        let interface = Interface {
            name: "wlan0".into(),
            ip: Ipv4Addr::new(10, 20, 30, 40),
            prefixlen: 16,
            broadcast: Some(Ipv4Addr::new(10, 20, 255, 255)),
        };
        let targets = scan_targets(&[interface], &[Ipv4Addr::new(10, 20, 30, 40)], 512);
        assert_eq!(targets.len(), 253);
        assert!(targets.iter().all(|ip| ip.octets()[..3] == [10, 20, 30]));
    }

    #[test]
    fn scan_targets_skips_the_interface_address() {
        let interface = Interface {
            name: "wlan0".into(),
            ip: Ipv4Addr::new(192, 168, 1, 40),
            prefixlen: 24,
            broadcast: None,
        };
        let targets = scan_targets(&[interface], &[Ipv4Addr::new(192, 168, 1, 40)], 512);
        assert_eq!(targets.len(), 253);
        assert!(!targets.contains(&Ipv4Addr::new(192, 168, 1, 40)));
    }
}
