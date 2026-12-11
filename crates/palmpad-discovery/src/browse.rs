//! DNS-SD browsing wrapper. The daemon owns its own thread; `poll` is a
//! blocking call with a timeout so the Android shell can run it on a plain
//! thread (no async runtime needed in the mobile build).

use std::time::Duration;

use mdns_sd::{Receiver, RecvTimeoutError, ServiceDaemon, ServiceEvent};

use crate::txt;
use crate::{DiscoveryError, FoundServer, Source, SERVICE_TYPE};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowseUpdate {
    /// A service resolved to one or more addresses. One update per fullname;
    /// repeated resolutions replace the previous address set.
    Resolved {
        fullname: String,
        servers: Vec<FoundServer>,
    },
    Removed {
        fullname: String,
    },
}

pub struct Browser {
    daemon: ServiceDaemon,
    receiver: Receiver<ServiceEvent>,
}

impl Browser {
    pub fn start() -> Result<Self, DiscoveryError> {
        let daemon = ServiceDaemon::new()?;
        let receiver = daemon.browse(SERVICE_TYPE)?;
        Ok(Self { daemon, receiver })
    }

    /// Wait up to `timeout` for the first event, then drain whatever else is
    /// already queued. Returns an empty list on timeout, which lets the caller
    /// check a stop flag on a fixed cadence.
    pub fn poll(&self, timeout: Duration) -> Vec<BrowseUpdate> {
        let mut updates = Vec::new();
        match self.receiver.recv_timeout(timeout) {
            Ok(event) => updates.extend(update_from_event(event)),
            Err(RecvTimeoutError::Timeout) => return updates,
            Err(RecvTimeoutError::Disconnected) => return updates,
        }
        while let Ok(event) = self.receiver.try_recv() {
            updates.extend(update_from_event(event));
        }
        updates
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}

fn update_from_event(event: ServiceEvent) -> Vec<BrowseUpdate> {
    match event {
        ServiceEvent::ServiceResolved(resolved) => {
            if !resolved.is_valid() {
                return Vec::new();
            }
            let instance = mdns_sd::instance_name_unescaped(&resolved.fullname);
            let Some(advert) = txt::parse_resolved(&resolved, &instance) else {
                return Vec::new();
            };
            // The server binds IPv4 only; an AAAA record would point at a
            // closed socket. Link-local addresses are kept last by the ranker.
            let servers: Vec<FoundServer> = resolved
                .addresses
                .iter()
                .filter_map(|address| match address.to_ip_addr() {
                    std::net::IpAddr::V4(ip) if !ip.is_unspecified() && !ip.is_loopback() => {
                        Some(FoundServer {
                            advert: advert.clone(),
                            host: ip.to_string(),
                            source: Source::Mdns,
                            rtt_ms: None,
                            reachable: None,
                            fullname: Some(resolved.fullname.clone()),
                        })
                    }
                    _ => None,
                })
                .collect();
            if servers.is_empty() {
                Vec::new()
            } else {
                vec![BrowseUpdate::Resolved {
                    fullname: resolved.fullname.clone(),
                    servers,
                }]
            }
        }
        ServiceEvent::ServiceRemoved(_service_type, fullname) => {
            vec![BrowseUpdate::Removed { fullname }]
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::time::{Duration, Instant};

    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use mdns_sd::ServiceEvent;

    use super::*;
    use crate::presence::{Presence, PresenceOptions};

    #[test]
    #[ignore = "requires multicast on the test host"]
    fn advertise_and_browse_round_trip() {
        let advert = crate::Advert::new(
            "Discovery Test",
            "0123456789ABCDEF",
            URL_SAFE_NO_PAD.encode([5u8; 32]),
            12099,
            3,
        );
        let presence = Presence::start(
            &advert,
            &PresenceOptions {
                mdns: true,
                beacon: false,
                beacon_port: 0,
            },
        );
        assert!(presence.info().mdns, "{:?}", presence.info());

        let browser = Browser::start().expect("browser");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut found = None;
        while Instant::now() < deadline && found.is_none() {
            for update in browser.poll(Duration::from_millis(250)) {
                if let BrowseUpdate::Resolved { servers, .. } = update {
                    if let Some(server) = servers
                        .into_iter()
                        .find(|server| server.advert.fp == advert.fp)
                    {
                        found = Some(server);
                    }
                }
            }
        }
        let server = found.expect("service should be discovered");
        assert_eq!(server.advert.port, 12099);
        assert!(server.host.parse::<Ipv4Addr>().is_ok(), "{}", server.host);
    }

    #[test]
    fn unrelated_events_are_ignored() {
        assert!(update_from_event(ServiceEvent::SearchStarted(SERVICE_TYPE.into())).is_empty());
    }
}
