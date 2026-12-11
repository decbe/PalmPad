//! Merge what discovery found with what the client already remembers, and
//! order the result. The rules are deliberately boring and testable:
//!
//! 1. a server whose key matches a saved pairing outranks everything else;
//! 2. a reachable server beats a remembered one;
//! 3. same-subnet beats routed;
//! 4. most recently used wins ties, then lowest RTT.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::net::Ipv4Addr;

use crate::scan::Subnet;
use crate::{Advert, FoundServer, Source};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address {
    pub host: String,
    pub port: u16,
}

/// The parts of a saved pairing that ranking needs. The client keeps the
/// `device_id` next to this; discovery only cares about the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownServer {
    pub pk: String,
    pub fp: String,
    pub last_host: Option<String>,
    pub last_port: Option<u16>,
    pub last_ok: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub advert: Advert,
    pub addresses: Vec<Address>,
    /// The server key matches a saved pairing, so an IK handshake is possible.
    pub paired: bool,
    /// At least one source saw it recently, or a probe succeeded.
    pub reachable: bool,
    pub in_subnet: bool,
    pub rtt_ms: Option<u32>,
    pub last_ok: u64,
    pub sources: Vec<Source>,
}

struct Accum {
    advert: Advert,
    addresses: Vec<Address>,
    reachable: Option<bool>,
    rtt_ms: Option<u32>,
    sources: Vec<Source>,
}

impl Accum {
    fn new(advert: Advert) -> Self {
        Self {
            advert,
            addresses: Vec::new(),
            reachable: None,
            rtt_ms: None,
            sources: Vec::new(),
        }
    }
}

pub fn rank(found: &[FoundServer], known: &[KnownServer], subnets: &[Subnet]) -> Vec<Candidate> {
    let mut grouped: HashMap<String, Accum> = HashMap::new();

    for server in found {
        let key = group_key(&server.advert);
        let entry = grouped
            .entry(key)
            .or_insert_with(|| Accum::new(server.advert.clone()));
        // A later source may carry a nicer display name (TXT over a bare
        // history entry); prefer the non-empty one.
        if entry.advert.name.is_empty() && !server.advert.name.is_empty() {
            entry.advert.name = server.advert.name.clone();
        }
        if entry.advert.port == 0 {
            entry.advert.port = server.advert.port;
        }
        let address = Address {
            host: server.host.clone(),
            port: server.advert.port,
        };
        if !entry.addresses.contains(&address) {
            entry.addresses.push(address);
        }
        entry.reachable = match (entry.reachable, server.reachable) {
            (_, Some(true)) => Some(true),
            (Some(value), None) => Some(value),
            (None, None) => None,
            (Some(value), Some(false)) => Some(value),
            (None, Some(false)) => Some(false),
        };
        entry.rtt_ms = match (entry.rtt_ms, server.rtt_ms) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (left, right) => left.or(right),
        };
        if !entry.sources.contains(&server.source) {
            entry.sources.push(server.source);
        }
    }

    let mut candidates: Vec<Candidate> = grouped
        .into_values()
        .map(|mut accum| {
            accum.addresses.sort_by_key(address_order);
            accum.sources.sort();
            let matching = known
                .iter()
                .find(|saved| same_server(saved, &accum.advert))
                .cloned();
            let in_subnet = accum
                .addresses
                .iter()
                .filter_map(|address| address.host.parse::<Ipv4Addr>().ok())
                .any(|ip| subnets.iter().any(|subnet| subnet.contains(ip)));
            // `None` means the source saw the service but nobody probed the
            // port. Treat that as present: mDNS records expire, so a cached
            // entry is normally still alive.
            let reachable = accum.reachable.unwrap_or(true);
            Candidate {
                advert: accum.advert,
                addresses: accum.addresses,
                paired: matching.is_some(),
                reachable,
                in_subnet,
                rtt_ms: accum.rtt_ms,
                last_ok: matching.map(|saved| saved.last_ok).unwrap_or(0),
                sources: accum.sources,
            }
        })
        .collect();

    candidates.sort_by_key(|candidate| {
        let tier = if candidate.paired && candidate.reachable {
            0
        } else if candidate.paired {
            1
        } else if candidate.in_subnet && candidate.reachable {
            2
        } else if candidate.reachable {
            3
        } else {
            4
        };
        (
            tier,
            Reverse(candidate.last_ok),
            candidate.rtt_ms.unwrap_or(u32::MAX),
            candidate.advert.name.to_lowercase(),
        )
    });
    candidates
}

/// Auto-connect only when exactly one candidate is a saved pairing. A second
/// paired PC means the user has a choice to make; an unpaired PC never
/// auto-connects because first pairing needs the PC-side approval.
pub fn pick_auto(candidates: &[Candidate]) -> Option<&Candidate> {
    let mut paired = candidates.iter().filter(|candidate| candidate.paired);
    let first = paired.next()?;
    if paired.next().is_some() {
        return None;
    }
    Some(first)
}

fn group_key(advert: &Advert) -> String {
    if advert.pk.is_empty() {
        format!("fp:{}", advert.fp)
    } else {
        format!("pk:{}", advert.pk)
    }
}

fn same_server(saved: &KnownServer, advert: &Advert) -> bool {
    if !saved.pk.is_empty() && !advert.pk.is_empty() {
        saved.pk == advert.pk
    } else {
        !saved.fp.is_empty() && saved.fp.eq_ignore_ascii_case(&advert.fp)
    }
}

fn address_order(address: &Address) -> (u8, String, u16) {
    let rank = match address.host.parse::<Ipv4Addr>() {
        Ok(ip) if ip.is_loopback() => 5,
        Ok(ip) if ip.is_link_local() => 4,
        Ok(ip) if ip.is_private() => 1,
        Ok(_) => 2,
        Err(_) => 3,
    };
    (rank, address.host.clone(), address.port)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn advert(port: u16) -> Advert {
        Advert::new("Desk", "0123456789ABCDEF", "pk-a", port, 3)
    }

    fn known() -> KnownServer {
        KnownServer {
            pk: "pk-a".into(),
            fp: "0123456789ABCDEF".into(),
            last_host: Some("192.168.1.10".into()),
            last_port: Some(12000),
            last_ok: 100,
        }
    }

    #[test]
    fn paired_server_outranks_a_newer_unpaired_one() {
        let found = vec![
            FoundServer::new(
                Advert::new("Stranger", "AAAABBBBCCCCDDDD", "pk-b", 12000, 3),
                "192.168.1.11",
                Source::Mdns,
            ),
            FoundServer::new(advert(12000), "192.168.1.10", Source::Mdns),
        ];
        let ranked = rank(&found, &[known()], &[]);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].advert.name, "Desk");
        assert!(ranked[0].paired);
        assert!(!ranked[1].paired);
    }

    #[test]
    fn two_sources_merge_into_one_candidate_with_both_addresses() {
        let mut beacon = FoundServer::new(advert(12000), "192.168.1.10", Source::Beacon);
        beacon.reachable = Some(true);
        beacon.rtt_ms = Some(9);
        let mdns = FoundServer::new(advert(12000), "192.168.1.10", Source::Mdns);
        let ranked = rank(&[beacon, mdns], &[known()], &[]);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].addresses.len(), 1, "same address must dedupe");
        assert_eq!(ranked[0].sources, vec![Source::Mdns, Source::Beacon]);
        assert_eq!(ranked[0].rtt_ms, Some(9));
        assert!(ranked[0].reachable);
    }

    #[test]
    fn same_subnet_and_rtt_break_ties() {
        let subnet = Subnet::from_prefix(Ipv4Addr::new(192, 168, 1, 5), 24);
        let found = vec![
            FoundServer::new(
                Advert::new("Routed", "1111111111111111", "pk-r", 12000, 3),
                "10.0.0.5",
                Source::Mdns,
            ),
            FoundServer::new(
                Advert::new("Local", "2222222222222222", "pk-l", 12000, 3),
                "192.168.1.7",
                Source::Mdns,
            ),
        ];
        let ranked = rank(&found, &[], &[subnet]);
        assert_eq!(ranked[0].advert.name, "Local");
    }

    #[test]
    fn auto_connect_requires_exactly_one_pairing() {
        let found = vec![
            FoundServer::new(advert(12000), "192.168.1.10", Source::Mdns),
            FoundServer::new(advert(12007), "192.168.1.20", Source::Beacon),
        ];
        let ranked = rank(&found, &[known()], &[]);
        assert_eq!(ranked.len(), 1);
        assert!(pick_auto(&ranked).is_some(), "one PC, same key");

        let two = vec![
            FoundServer::new(advert(12000), "192.168.1.10", Source::Mdns),
            FoundServer::new(
                Advert::new("Other", "ABCDEF0123456789", "pk-b", 12000, 3),
                "192.168.1.11",
                Source::Mdns,
            ),
        ];
        let saved = vec![
            known(),
            KnownServer {
                pk: "pk-b".into(),
                fp: "ABCDEF0123456789".into(),
                last_host: None,
                last_port: None,
                last_ok: 50,
            },
        ];
        let ranked = rank(&two, &saved, &[]);
        assert!(pick_auto(&ranked).is_none(), "two pairings need a choice");
    }

    #[test]
    fn unknown_key_never_auto_connects() {
        let found = vec![FoundServer::new(
            Advert::new("Stranger", "AAAABBBBCCCCDDDD", "pk-b", 12000, 3),
            "192.168.1.11",
            Source::Mdns,
        )];
        let ranked = rank(&found, &[known()], &[]);
        assert!(pick_auto(&ranked).is_none());
    }
}
