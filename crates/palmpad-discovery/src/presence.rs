//! Starts (and stops) everything a server needs to be discoverable.

use mdns_sd::{ServiceDaemon, ServiceInfo};

use crate::beacon::Responder;
use crate::txt;
use crate::{Advert, DiscoveryError, DEFAULT_BEACON_PORT, SERVICE_TYPE};

#[derive(Debug, Clone)]
pub struct PresenceOptions {
    pub mdns: bool,
    pub beacon: bool,
    pub beacon_port: u16,
}

impl Default for PresenceOptions {
    fn default() -> Self {
        Self {
            mdns: true,
            beacon: true,
            beacon_port: DEFAULT_BEACON_PORT,
        }
    }
}

impl PresenceOptions {
    /// `PALMPAD_MDNS=0` / `PALMPAD_BEACON=0` disable one transport;
    /// `PALMPAD_DISCOVER_PORT` moves the beacon port.
    pub fn from_env() -> Self {
        fn disabled(key: &str) -> bool {
            matches!(
                std::env::var(key).as_deref(),
                Ok("0") | Ok("off") | Ok("false") | Ok("no")
            )
        }
        let beacon_port = std::env::var("PALMPAD_DISCOVER_PORT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(DEFAULT_BEACON_PORT);
        Self {
            mdns: !disabled("PALMPAD_MDNS"),
            beacon: !disabled("PALMPAD_BEACON"),
            beacon_port,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PresenceInfo {
    pub mdns: bool,
    pub beacon: bool,
    pub instance: Option<String>,
    pub beacon_port: u16,
    /// Non-fatal problems (`mDNS failed, beacon works`). Useful in the desktop
    /// UI and in `palmpad diagnose`.
    pub errors: Vec<String>,
}

impl PresenceInfo {
    pub fn is_visible(&self) -> bool {
        self.mdns || self.beacon
    }
}

pub struct Presence {
    info: PresenceInfo,
    _advertised: Option<Advertised>,
    _responder: Option<Responder>,
}

/// Convenience wrapper used by the CLI and desktop shell.
pub fn start(advert: &Advert, options: &PresenceOptions) -> Presence {
    Presence::start(advert, options)
}

impl Presence {
    pub fn start(advert: &Advert, options: &PresenceOptions) -> Self {
        let mut errors = Vec::new();
        let mut advertised = None;
        let mut instance = None;

        if options.mdns {
            match Advertised::register(advert) {
                Ok(service) => {
                    instance = Some(service.fullname().to_owned());
                    advertised = Some(service);
                }
                Err(error) => errors.push(error.to_string()),
            }
        }

        let responder = if options.beacon {
            match Responder::start(advert.clone(), options.beacon_port) {
                Ok(responder) => Some(responder),
                Err(error) => {
                    errors.push(format!("beacon: {error}"));
                    None
                }
            }
        } else {
            None
        };

        let info = PresenceInfo {
            mdns: advertised.is_some(),
            beacon: responder.is_some(),
            instance,
            beacon_port: options.beacon_port,
            errors,
        };
        if !info.is_visible() {
            tracing::warn!(?options, "PalmPad is not discoverable on the LAN");
        } else {
            tracing::info!(
                mdns = info.mdns,
                beacon = info.beacon,
                instance = info.instance.as_deref(),
                "PalmPad is discoverable on the LAN"
            );
        }

        Self {
            info,
            _advertised: advertised,
            _responder: responder,
        }
    }

    pub fn info(&self) -> &PresenceInfo {
        &self.info
    }

    pub fn instance(&self) -> Option<&str> {
        self.info.instance.as_deref()
    }
}

struct Advertised {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Advertised {
    fn register(advert: &Advert) -> Result<Self, DiscoveryError> {
        let properties = txt::properties(advert).ok_or(DiscoveryError::Invalid)?;
        let instance = txt::instance_name(&advert.name, &advert.fp);
        let hostname = txt::mdns_hostname();
        let daemon = ServiceDaemon::new()?;
        // The A records are for phones, not for this machine: publishing
        // 127.0.0.1 only adds a candidate that can never connect.
        let _ = daemon.disable_interface(mdns_sd::IfKind::LoopbackV4);
        let _ = daemon.disable_interface(mdns_sd::IfKind::LoopbackV6);
        // An empty address set plus `enable_addr_auto` makes the daemon
        // publish every interface address and follow later address changes
        // (Wi-Fi reconnect, VPN up/down).
        let service = ServiceInfo::new(
            SERVICE_TYPE,
            &instance,
            &hostname,
            "",
            advert.port,
            properties,
        )?
        .enable_addr_auto();
        daemon.register(service)?;
        let fullname = format!("{instance}.{SERVICE_TYPE}");
        Ok(Self { daemon, fullname })
    }

    fn fullname(&self) -> &str {
        &self.fullname
    }
}

impl Drop for Advertised {
    fn drop(&mut self) {
        // Unregister sends the goodbye packets, so phones mark the PC offline
        // immediately instead of waiting for the TTL.
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_presence_is_not_visible() {
        let advert = Advert::new("Desk", "0123456789ABCDEF", "", 12000, 3);
        // No identity fields means mdns registration fails, but both
        // transports are disabled so nothing is attempted.
        let presence = Presence::start(
            &advert,
            &PresenceOptions {
                mdns: false,
                beacon: false,
                beacon_port: 0,
            },
        );
        assert!(!presence.info().is_visible());
        assert!(presence.info().errors.is_empty());
    }

    #[test]
    fn invalid_identity_is_reported_not_panicked() {
        let advert = Advert::new("Desk", "not-a-fingerprint", "not-a-key", 12000, 3);
        let presence = Presence::start(
            &advert,
            &PresenceOptions {
                mdns: true,
                beacon: true,
                beacon_port: 0,
            },
        );
        assert!(!presence.info().is_visible());
        assert_eq!(
            presence.info().errors.len(),
            2,
            "{:?}",
            presence.info().errors
        );
    }
}
