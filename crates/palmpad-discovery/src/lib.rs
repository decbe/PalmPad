//! LAN discovery for PalmPad.
//!
//! The PC advertises itself two ways: a DNS-SD record on mDNS
//! (`_palmpad._tcp.local.`) and a UDP broadcast beacon. The beacon exists
//! because multicast is filtered on some Wi-Fi networks (and Android needs a
//! `MulticastLock` to receive it at all), while a broadcast probe still gets
//! through and does not care which TCP port the server picked.
//!
//! Everything announced here is a **hint**, not an identity: the phone ranks
//! candidates with it, then the Noise handshake proves the server's static
//! key. A forged advert can waste a connection attempt but cannot pair.

pub mod beacon;
pub mod browse;
pub mod presence;
pub mod probe;
pub mod rank;
pub mod scan;
pub mod txt;

pub use beacon::BeaconHit;
pub use browse::{BrowseUpdate, Browser};
pub use presence::{start, Presence, PresenceInfo, PresenceOptions};
pub use probe::HealthInfo;
pub use rank::{rank, Address, Candidate, KnownServer};
pub use scan::Subnet;

/// Fully qualified DNS-SD service type; the trailing dot matters.
pub const SERVICE_TYPE: &str = "_palmpad._tcp.local.";
/// Default TCP port, also the first port tried by the server.
pub const DEFAULT_TCP_PORT: u16 = 12000;
/// UDP port the beacon responder listens on. Per-machine, not per-service, so
/// two PalmPad servers on one host would collide; that case is rare and the
/// mDNS path still works.
pub const DEFAULT_BEACON_PORT: u16 = 12001;
/// Version of the TXT/beacon schema (not the PalmPad protocol version).
pub const ADVERT_SCHEMA: &str = "1";

/// What a server announces about itself. `pk` is the base64url (unpadded)
/// X25519 static public key; `fp` is the uppercase hex short fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Advert {
    pub name: String,
    pub fp: String,
    pub pk: String,
    pub port: u16,
    pub protocol: u16,
}

impl Advert {
    pub fn new(
        name: impl Into<String>,
        fp: impl Into<String>,
        pk: impl Into<String>,
        port: u16,
        protocol: u16,
    ) -> Self {
        Self {
            name: name.into(),
            fp: fp.into(),
            pk: pk.into(),
            port,
            protocol,
        }
    }

    /// Build an advert directly from a Noise static public key. The caller
    /// still owns the fingerprint so `fp` and `pk` cannot drift apart.
    pub fn from_key(
        name: impl Into<String>,
        fp: impl Into<String>,
        public_key: &[u8],
        port: u16,
        protocol: u16,
    ) -> Self {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        Self {
            name: name.into(),
            fp: fp.into(),
            pk: URL_SAFE_NO_PAD.encode(public_key),
            port,
            protocol,
        }
    }
}

/// How a candidate was found. Used for diagnostics and for deciding whether a
/// server is currently present or merely remembered.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Mdns,
    Beacon,
    Probe,
    Deep,
    History,
    Manual,
}

/// One address of one announced server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundServer {
    pub advert: Advert,
    pub host: String,
    pub source: Source,
    pub rtt_ms: Option<u32>,
    /// `None` means "not verified"; discovery itself does not prove the TCP
    /// port is reachable.
    pub reachable: Option<bool>,
    /// mDNS instance fullname, so a removal event can be matched.
    pub fullname: Option<String>,
}

impl FoundServer {
    pub fn new(advert: Advert, host: impl Into<String>, source: Source) -> Self {
        Self {
            advert,
            host: host.into(),
            source,
            rtt_ms: None,
            reachable: None,
            fullname: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    #[error("mDNS: {0}")]
    Mdns(String),
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid announcement")]
    Invalid,
}

impl From<mdns_sd::Error> for DiscoveryError {
    fn from(error: mdns_sd::Error) -> Self {
        Self::Mdns(error.to_string())
    }
}
