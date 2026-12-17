//! LAN HTTPS for the phone PWA.
//!
//! iPhone Safari only exposes `navigator.mediaDevices` (and therefore local
//! ASR capture) in a secure context, so the LAN server also listens with TLS.
//! A local CA ("PalmPad Local CA") is created once under `<data>/tls/`; the
//! server leaf certificate is signed by that CA and is re-issued with the same
//! CA whenever a LAN address changes or it nears expiry, so the phone never
//! has to re-install the CA when DHCP moves the PC.
//!
//! Only the CA certificate is downloadable over HTTP (`/palm-pad-ca.crt` and
//! `/palm-pad-ca.mobileconfig`); private keys stay in `<data>/tls/` with mode
//! 0600 and are never served.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::serve::{Listener, ListenerExt};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::ServerConfig;
use thiserror::Error;
use time::{Duration as TimeDuration, OffsetDateTime};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::server::TlsStream;
use tokio_rustls::TlsAcceptor;
use x509_parser::extensions::GeneralName;
use x509_parser::prelude::X509Certificate;

/// Default HTTPS listener port, next to the HTTP port 12000.
pub const DEFAULT_TLS_PORT: u16 = 12443;
/// Subdirectory of the data directory holding generated keys and certificates.
pub const TLS_DIR_NAME: &str = "tls";
pub const CA_COMMON_NAME: &str = "PalmPad Local CA";
pub const CA_ORGANIZATION: &str = "PalmPad";
/// Local root CA lifetime (~10 years).
pub const CA_VALIDITY_DAYS: i64 = 3650;
/// Server leaf lifetime; Apple requires <= 398 days, keep it under 365.
pub const LEAF_VALIDITY_DAYS: i64 = 364;
/// Re-issue the leaf before it expires, without touching the CA.
pub const LEAF_RENEW_BEFORE_DAYS: i64 = 30;
/// Set `PALMPAD_TLS=off` to disable the HTTPS listener.
pub const TLS_ENV: &str = "PALMPAD_TLS";
/// Override the HTTPS port (default [`DEFAULT_TLS_PORT`]).
pub const TLS_PORT_ENV: &str = "PALMPAD_TLS_PORT";

const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

#[derive(Debug, Error)]
pub enum TlsError {
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("certificate error: {0}")]
    Certificate(String),
    #[error("invalid CA files in {0}")]
    InvalidCa(PathBuf),
    #[error("PalmPad CA in {0} has expired; remove tls/ca.crt and tls/ca.key to create a new one")]
    ExpiredCa(PathBuf),
    #[error("tls configuration error: {0}")]
    Config(String),
    #[error("cannot bind https listener on {addr}: {source}")]
    Bind {
        addr: SocketAddr,
        #[source]
        source: io::Error,
    },
    #[error("no valid SAN host names available")]
    NoHosts,
}

/// Public CA material the phone can download. Never includes the CA key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaBundle {
    /// DER-encoded CA certificate (iOS `.crt` / `.mobileconfig` payload).
    pub der: Vec<u8>,
    /// PEM-encoded CA certificate, for `curl --cacert` and tools.
    pub pem: String,
    /// Apple configuration profile installing the CA as a trusted root.
    pub mobileconfig: String,
    pub common_name: String,
}

impl CaBundle {
    pub fn new(der: Vec<u8>, pem: String) -> Self {
        let mobileconfig = build_mobileconfig(&der, CA_COMMON_NAME, CA_ORGANIZATION);
        Self {
            der,
            pem,
            mobileconfig,
            common_name: CA_COMMON_NAME.to_owned(),
        }
    }
}

/// Why an existing server leaf needs to be re-issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeafProblem {
    Unreadable,
    WrongIssuer,
    KeyMismatch,
    ExpiringSoon,
    MissingHosts(Vec<String>),
}

/// Everything the HTTPS listener and the CA download endpoints need.
pub struct TlsMaterial {
    pub server_config: Arc<ServerConfig>,
    pub ca: CaBundle,
    pub leaf_der: Vec<u8>,
    pub leaf_pem: String,
    pub leaf_not_after: i64,
    pub san_names: Vec<String>,
    pub created_ca: bool,
    pub renewed_leaf: bool,
    pub dir: PathBuf,
    pub ca_cert_path: PathBuf,
    pub leaf_cert_path: PathBuf,
}

/// A bound HTTPS listener plus its certificates, ready to serve the shared
/// Axum router.
pub struct TlsStartup {
    pub listener: TcpListener,
    pub material: TlsMaterial,
    pub port: u16,
}

/// `PALMPAD_TLS=off` (or `0`/`false`) disables the HTTPS listener.
pub fn tls_enabled_from_env() -> bool {
    !matches!(
        std::env::var(TLS_ENV)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "off" | "0" | "false" | "no"
    )
}

/// `PALMPAD_TLS_PORT` or [`DEFAULT_TLS_PORT`]. `0` asks for an ephemeral port.
pub fn tls_port_from_env() -> u16 {
    std::env::var(TLS_PORT_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u16>().ok())
        .unwrap_or(DEFAULT_TLS_PORT)
}

/// Bind the HTTPS listener and prepare (or reuse) the CA and leaf certificate.
/// Any error is returned instead of panicking so the caller can keep serving
/// plain HTTP with a warning.
pub async fn bind_startup(dir: &Path, ip: IpAddr, port: u16) -> Result<TlsStartup, TlsError> {
    let listener = TcpListener::bind((ip, port))
        .await
        .map_err(|source| TlsError::Bind {
            addr: SocketAddr::new(ip, port),
            source,
        })?;
    let actual_port = listener
        .local_addr()
        .map(|addr| addr.port())
        .unwrap_or(port);
    let material = ensure_tls(dir, &default_san_names())?;
    Ok(TlsStartup {
        listener,
        material,
        port: actual_port,
    })
}

/// Serve the shared Axum router over TLS. Mirrors the plain HTTP listener,
/// including `ConnectInfo<SocketAddr>` (needed by the loopback-only APIs).
pub async fn serve_tls(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    router: axum::Router,
) -> io::Result<()> {
    let acceptor = TlsAcceptor::from(config);
    // Wrapping in TapIo lets axum derive ConnectInfo from `SocketAddr`.
    let listener = TlsListener::new(listener, acceptor).tap_io(|_stream| {});
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
}

/// All names/IPs the leaf certificate must cover: loopback, hostname (bare and
/// `.local`) and every non-loopback interface address currently present.
pub fn default_san_names() -> Vec<String> {
    let mut names = vec![
        "localhost".to_owned(),
        "127.0.0.1".to_owned(),
        "::1".to_owned(),
    ];
    if let Some(host) = host_name() {
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if !host.is_empty() {
            names.push(host.clone());
            let short = host.split('.').next().unwrap_or(&host).to_owned();
            if !host.ends_with(".local") {
                if !short.is_empty() {
                    names.push(format!("{short}.local"));
                }
            }
        }
    }
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        let ip = interface.ip();
        if ip.is_loopback() || ip.is_unspecified() {
            continue;
        }
        names.push(ip.to_string());
    }
    normalize_hosts(&names)
}

/// Load the persisted CA (or create it on first use), re-issue the leaf when
/// missing/expiring/SAN-stale, and build a rustls server config.
pub fn ensure_tls(dir: &Path, hosts: &[String]) -> Result<TlsMaterial, TlsError> {
    let hosts = normalize_hosts(hosts);
    if hosts.is_empty() {
        return Err(TlsError::NoHosts);
    }
    create_dir(dir)?;
    let ca_cert_path = dir.join("ca.crt");
    let ca_key_path = dir.join("ca.key");
    let leaf_cert_path = dir.join("server.crt");
    let leaf_key_path = dir.join("server.key");
    let now = OffsetDateTime::now_utc();
    let now_unix = now.unix_timestamp();

    let (ca_der, ca_pem, ca_key, created_ca, ca_cert) =
        load_or_create_ca(&ca_cert_path, &ca_key_path, now, now_unix)?;
    let ca = CaBundle::new(ca_der.clone(), ca_pem);

    let existing = match (
        std::fs::read_to_string(&leaf_cert_path),
        std::fs::read_to_string(&leaf_key_path),
    ) {
        (Ok(cert_pem), Ok(key_pem)) => Some((cert_pem, key_pem)),
        _ => None,
    };

    let mut renewed_leaf = false;
    let (leaf_der, leaf_pem, leaf_key) = match existing {
        Some((cert_pem, key_pem)) => {
            let candidate = (|| -> Result<(Vec<u8>, KeyPair), LeafProblem> {
                let der = decode_pem_certificate(&cert_pem).map_err(|_| LeafProblem::Unreadable)?;
                let key = KeyPair::from_pem(&key_pem).map_err(|_| LeafProblem::KeyMismatch)?;
                check_leaf(&der, &key, &ca_der, &hosts, now_unix)?;
                Ok((der, key))
            })();
            match candidate {
                Ok((der, key)) => (der, cert_pem, key),
                Err(problem) => {
                    tracing::info!(
                        ?problem,
                        "re-issuing PalmPad server certificate with the existing CA"
                    );
                    renewed_leaf = true;
                    create_and_write_leaf(
                        &leaf_cert_path,
                        &leaf_key_path,
                        &ca_cert,
                        &ca_key,
                        &hosts,
                        now,
                    )?
                }
            }
        }
        None => {
            renewed_leaf = true;
            create_and_write_leaf(
                &leaf_cert_path,
                &leaf_key_path,
                &ca_cert,
                &ca_key,
                &hosts,
                now,
            )?
        }
    };

    let leaf_not_after = x509_parser::parse_x509_certificate(&leaf_der)
        .ok()
        .map(|(_, cert)| cert.validity().not_after.timestamp())
        .unwrap_or(now_unix);
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der()));
    let chain = vec![CertificateDer::from(leaf_der.clone())];
    // ring is already in the dependency tree; the post-quantum default would
    // pull in aws-lc-rs and its C build for no benefit on a LAN listener.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut server_config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|error| TlsError::Config(error.to_string()))?
        .with_no_client_auth()
        .with_single_cert(chain, key_der)
        .map_err(|error| TlsError::Config(error.to_string()))?;
    // axum::serve speaks HTTP/1.1 (including WebSocket upgrades).
    server_config.alpn_protocols = vec![b"http/1.1".to_vec()];

    Ok(TlsMaterial {
        server_config: Arc::new(server_config),
        ca,
        leaf_der,
        leaf_pem,
        leaf_not_after,
        san_names: hosts,
        created_ca,
        renewed_leaf,
        dir: dir.to_path_buf(),
        ca_cert_path,
        leaf_cert_path,
    })
}

/// Check whether a persisted leaf can be reused with its CA and host list.
pub fn check_leaf(
    leaf_der: &[u8],
    leaf_key: &KeyPair,
    ca_der: &[u8],
    hosts: &[String],
    now_unix: i64,
) -> Result<(), LeafProblem> {
    let (_, leaf) =
        x509_parser::parse_x509_certificate(leaf_der).map_err(|_| LeafProblem::Unreadable)?;
    let (_, ca) =
        x509_parser::parse_x509_certificate(ca_der).map_err(|_| LeafProblem::WrongIssuer)?;
    if leaf.verify_signature(Some(ca.public_key())).is_err() {
        return Err(LeafProblem::WrongIssuer);
    }
    if leaf.public_key().raw != leaf_key.public_key_der().as_slice() {
        return Err(LeafProblem::KeyMismatch);
    }
    let not_after = leaf.validity().not_after.timestamp();
    if not_after - now_unix <= LEAF_RENEW_BEFORE_DAYS * SECONDS_PER_DAY {
        return Err(LeafProblem::ExpiringSoon);
    }
    let missing = missing_hosts(&leaf, &normalize_hosts(hosts));
    if !missing.is_empty() {
        return Err(LeafProblem::MissingHosts(missing));
    }
    Ok(())
}

/// Build the iOS configuration profile that installs the CA as a root
/// certificate (`com.apple.security.root`). The user still has to enable full
/// trust under Settings → General → About → Certificate Trust Settings.
pub fn build_mobileconfig(ca_der: &[u8], display_name: &str, organization: &str) -> String {
    let encoded = STANDARD.encode(ca_der);
    let name = xml_escape(display_name);
    let org = xml_escape(organization);
    let payload_uuid = deterministic_uuid(ca_der, b"payload");
    let profile_uuid = deterministic_uuid(ca_der, b"profile");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>PayloadContent</key>\n\
  <array>\n\
    <dict>\n\
      <key>PayloadCertificateFileName</key><string>palm-pad-ca.crt</string>\n\
      <key>PayloadContent</key><data>{encoded}</data>\n\
      <key>PayloadDescription</key><string>PalmPad 本地根证书（局域网 HTTPS）</string>\n\
      <key>PayloadDisplayName</key><string>{name}</string>\n\
      <key>PayloadIdentifier</key><string>local.palmpad.ca.{payload_uuid}</string>\n\
      <key>PayloadType</key><string>com.apple.security.root</string>\n\
      <key>PayloadUUID</key><string>{payload_uuid}</string>\n\
      <key>PayloadVersion</key><integer>1</integer>\n\
    </dict>\n\
  </array>\n\
  <key>PayloadDescription</key><string>安装 {name}，用于 PalmPad 局域网 HTTPS（语音输入需要安全上下文）</string>\n\
  <key>PayloadDisplayName</key><string>{name}</string>\n\
  <key>PayloadIdentifier</key><string>local.palmpad.profile.{profile_uuid}</string>\n\
  <key>PayloadOrganization</key><string>{org}</string>\n\
  <key>PayloadRemovalDisallowed</key><false/>\n\
  <key>PayloadType</key><string>Configuration</string>\n\
  <key>PayloadUUID</key><string>{profile_uuid}</string>\n\
  <key>PayloadVersion</key><integer>1</integer>\n\
</dict>\n\
</plist>\n"
    )
}

fn load_or_create_ca(
    cert_path: &Path,
    key_path: &Path,
    now: OffsetDateTime,
    now_unix: i64,
) -> Result<(Vec<u8>, String, KeyPair, bool, Certificate), TlsError> {
    let both_exist = cert_path.is_file() && key_path.is_file();
    if both_exist {
        let pem = read_to_string(cert_path)?;
        let key_pem = read_to_string(key_path)?;
        harden_key_permissions(key_path);
        let der =
            decode_pem_certificate(&pem).map_err(|_| TlsError::InvalidCa(cert_path.into()))?;
        let key = KeyPair::from_pem(&key_pem).map_err(|_| TlsError::InvalidCa(key_path.into()))?;
        let (_, parsed) = x509_parser::parse_x509_certificate(&der)
            .map_err(|_| TlsError::InvalidCa(cert_path.into()))?;
        if parsed.validity().not_after.timestamp() <= now_unix {
            return Err(TlsError::ExpiredCa(cert_path.into()));
        }
        if parsed.public_key().raw != key.public_key_der().as_slice() {
            return Err(TlsError::InvalidCa(key_path.into()));
        }
        let params = CertificateParams::from_ca_cert_pem(&pem)
            .map_err(|error| TlsError::Certificate(error.to_string()))?;
        let cert = params
            .self_signed(&key)
            .map_err(|error| TlsError::Certificate(error.to_string()))?;
        return Ok((der, pem, key, false, cert));
    }

    let key = KeyPair::generate().map_err(|error| TlsError::Certificate(error.to_string()))?;
    let mut params = CertificateParams::new(Vec::new())
        .map_err(|error| TlsError::Certificate(error.to_string()))?;
    params.distinguished_name = DistinguishedName::new();
    params
        .distinguished_name
        .push(DnType::CommonName, CA_COMMON_NAME);
    params
        .distinguished_name
        .push(DnType::OrganizationName, CA_ORGANIZATION);
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
    ];
    let (not_before, not_after) = validity_window(now, CA_VALIDITY_DAYS);
    params.not_before = not_before;
    params.not_after = not_after;
    let cert = params
        .self_signed(&key)
        .map_err(|error| TlsError::Certificate(error.to_string()))?;
    // Write the key first with 0600, then the certificate; a crash between the
    // two leaves a key without a cert, which the next start replaces.
    write_private(key_path, key.serialize_pem().as_bytes())?;
    write_public(cert_path, cert.pem().as_bytes())?;
    let der = cert.der().to_vec();
    let pem = cert.pem();
    Ok((der, pem, key, true, cert))
}

fn create_and_write_leaf(
    cert_path: &Path,
    key_path: &Path,
    ca_cert: &Certificate,
    ca_key: &KeyPair,
    hosts: &[String],
    now: OffsetDateTime,
) -> Result<(Vec<u8>, String, KeyPair), TlsError> {
    let leaf_key = KeyPair::generate().map_err(|error| TlsError::Certificate(error.to_string()))?;
    let mut params = CertificateParams::new(hosts.to_vec())
        .map_err(|error| TlsError::Certificate(error.to_string()))?;
    params.distinguished_name = DistinguishedName::new();
    params
        .distinguished_name
        .push(DnType::CommonName, "PalmPad Local Server");
    params
        .distinguished_name
        .push(DnType::OrganizationName, CA_ORGANIZATION);
    params.is_ca = IsCa::NoCa;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.use_authority_key_identifier_extension = true;
    let (not_before, not_after) = validity_window(now, LEAF_VALIDITY_DAYS);
    params.not_before = not_before;
    params.not_after = not_after;
    let cert = params
        .signed_by(&leaf_key, ca_cert, ca_key)
        .map_err(|error| TlsError::Certificate(error.to_string()))?;
    write_private(key_path, leaf_key.serialize_pem().as_bytes())?;
    write_public(cert_path, cert.pem().as_bytes())?;
    Ok((cert.der().to_vec(), cert.pem(), leaf_key))
}

fn validity_window(now: OffsetDateTime, days: i64) -> (OffsetDateTime, OffsetDateTime) {
    let not_before = now - TimeDuration::hours(1);
    let not_after = not_before + TimeDuration::days(days);
    (not_before, not_after)
}

fn missing_hosts(leaf: &X509Certificate<'_>, hosts: &[String]) -> Vec<String> {
    let mut ips = HashSet::new();
    let mut dns = HashSet::new();
    if let Ok(Some(extension)) = leaf.subject_alternative_name() {
        for name in &extension.value.general_names {
            match name {
                GeneralName::IPAddress(bytes) => {
                    if bytes.len() == 4 {
                        let mut octets = [0u8; 4];
                        octets.copy_from_slice(bytes);
                        ips.insert(IpAddr::V4(Ipv4Addr::from(octets)));
                    } else if bytes.len() == 16 {
                        let mut octets = [0u8; 16];
                        octets.copy_from_slice(bytes);
                        ips.insert(IpAddr::V6(Ipv6Addr::from(octets)));
                    }
                }
                GeneralName::DNSName(name) => {
                    dns.insert(name.trim_end_matches('.').to_ascii_lowercase());
                }
                _ => {}
            }
        }
    }
    hosts
        .iter()
        .filter(|host| match host.parse::<IpAddr>() {
            Ok(ip) => !ips.contains(&ip),
            Err(_) => !dns.contains(&host.trim_end_matches('.').to_ascii_lowercase()),
        })
        .cloned()
        .collect()
}

fn normalize_hosts(hosts: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in hosts {
        let trimmed = raw.trim().trim_end_matches('.').to_ascii_lowercase();
        if trimmed.is_empty() {
            continue;
        }
        let value = match trimmed.parse::<IpAddr>() {
            Ok(ip) => ip.to_string(),
            Err(_) => {
                if !is_valid_dns_name(&trimmed) {
                    continue;
                }
                trimmed
            }
        };
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

fn is_valid_dns_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
        && !name.starts_with('.')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

fn host_name() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buffer = [0u8; 256];
        // SAFETY: `gethostname` writes at most `buffer.len()` bytes and may or
        // may not NUL-terminate; we bound the read below.
        let result =
            unsafe { libc::gethostname(buffer.as_mut_ptr().cast::<libc::c_char>(), buffer.len()) };
        if result == 0 {
            let end = buffer
                .iter()
                .position(|&byte| byte == 0)
                .unwrap_or(buffer.len());
            if let Ok(name) = std::str::from_utf8(&buffer[..end]) {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_owned());
                }
            }
        }
    }
    #[cfg(windows)]
    {
        if let Ok(name) = std::env::var("COMPUTERNAME") {
            if !name.trim().is_empty() {
                return Some(name.trim().to_owned());
            }
        }
    }
    std::env::var("HOSTNAME")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn decode_pem_certificate(pem: &str) -> Result<Vec<u8>, TlsError> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let start = pem
        .find(BEGIN)
        .ok_or_else(|| TlsError::Certificate("missing CERTIFICATE block".into()))?
        + BEGIN.len();
    let rest = &pem[start..];
    let end = rest
        .find(END)
        .ok_or_else(|| TlsError::Certificate("unterminated CERTIFICATE block".into()))?;
    let body: String = rest[..end]
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    STANDARD
        .decode(body)
        .map_err(|error| TlsError::Certificate(error.to_string()))
}

fn deterministic_uuid(seed: &[u8], domain: &[u8]) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain);
    hasher.update(seed);
    let hash = hasher.finalize();
    let bytes = hash.as_bytes();
    let mut uuid = [0u8; 16];
    uuid.copy_from_slice(&bytes[..16]);
    uuid[6] = (uuid[6] & 0x0f) | 0x40;
    uuid[8] = (uuid[8] & 0x3f) | 0x80;
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        uuid[0], uuid[1], uuid[2], uuid[3], uuid[4], uuid[5], uuid[6], uuid[7], uuid[8],
        uuid[9], uuid[10], uuid[11], uuid[12], uuid[13], uuid[14], uuid[15]
    )
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn create_dir(dir: &Path) -> Result<(), TlsError> {
    std::fs::create_dir_all(dir).map_err(|source| TlsError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn read_to_string(path: &Path) -> Result<String, TlsError> {
    std::fs::read_to_string(path).map_err(|source| TlsError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn write_private(path: &Path, data: &[u8]) -> Result<(), TlsError> {
    use std::io::Write;
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|source| TlsError::Io {
                path: path.to_path_buf(),
                source,
            })?
    };
    #[cfg(not(unix))]
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .map_err(|source| TlsError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    file.write_all(data).map_err(|source| TlsError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(
            |source| TlsError::Io {
                path: path.to_path_buf(),
                source,
            },
        )?;
    }
    Ok(())
}

fn harden_key_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn write_public(path: &Path, data: &[u8]) -> Result<(), TlsError> {
    std::fs::write(path, data).map_err(|source| TlsError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Accept loop whose TLS handshakes run concurrently, so one stalled client
/// cannot block other connections. Feeds axum's [`Listener`] interface.
struct TlsListener {
    local: SocketAddr,
    rx: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
    task: tokio::task::JoinHandle<()>,
}

impl TlsListener {
    fn new(tcp: TcpListener, acceptor: TlsAcceptor) -> Self {
        let local = tcp
            .local_addr()
            .unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 0)));
        let (tx, rx) = mpsc::channel(128);
        let task = tokio::spawn(async move {
            loop {
                match tcp.accept().await {
                    Ok((stream, addr)) => {
                        let _ = stream.set_nodelay(true);
                        let acceptor = acceptor.clone();
                        let tx = tx.clone();
                        tokio::spawn(async move {
                            match tokio::time::timeout(
                                Duration::from_secs(10),
                                acceptor.accept(stream),
                            )
                            .await
                            {
                                Ok(Ok(tls)) => {
                                    let _ = tx.send((tls, addr)).await;
                                }
                                Ok(Err(error)) => {
                                    tracing::debug!(%addr, %error, "tls handshake failed");
                                }
                                Err(_) => {
                                    tracing::debug!(%addr, "tls handshake timed out");
                                }
                            }
                        });
                    }
                    Err(error) => match error.kind() {
                        io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset => continue,
                        _ => {
                            tracing::warn!(%error, "tls accept error");
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        }
                    },
                }
            }
        });
        Self { local, rx, task }
    }
}

impl Drop for TlsListener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.rx.recv().await {
            Some(item) => item,
            None => {
                std::future::pending::<()>().await;
                unreachable!()
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(self.local)
    }
}

/// Current unix time in seconds, 0 if the clock is before the epoch.
pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "palmpad-tls-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn test_hosts() -> Vec<String> {
        vec![
            "localhost".into(),
            "127.0.0.1".into(),
            "::1".into(),
            "192.168.110.25".into(),
            "palmhost".into(),
            "palmhost.local".into(),
        ]
    }

    fn parse(der: &[u8]) -> x509_parser::certificate::X509Certificate<'_> {
        x509_parser::parse_x509_certificate(der).unwrap().1
    }

    #[test]
    fn creates_ca_and_leaf_with_required_fields_and_permissions() {
        let dir = temp_dir("create");
        let hosts = test_hosts();
        let material = ensure_tls(&dir, &hosts).expect("tls material");
        assert!(material.created_ca);
        assert!(material.renewed_leaf);
        assert_eq!(material.ca.common_name, CA_COMMON_NAME);
        assert!(!material.ca.der.is_empty());
        assert!(material.ca.pem.contains("BEGIN CERTIFICATE"));
        assert!(material.ca.mobileconfig.contains("com.apple.security.root"));
        assert!(material.ca.mobileconfig.contains("PalmPad Local CA"));
        assert!(material
            .ca
            .mobileconfig
            .contains(&STANDARD.encode(&material.ca.der)));

        let ca = parse(&material.ca.der);
        assert!(ca.basic_constraints().unwrap().unwrap().value.ca);
        assert!(ca.subject().to_string().contains(CA_COMMON_NAME));
        let ca_validity = ca.validity();
        let ca_days = (ca_validity.not_after.timestamp() - ca_validity.not_before.timestamp())
            / SECONDS_PER_DAY;
        assert!((3640..=3660).contains(&ca_days), "CA days = {ca_days}");

        let leaf = parse(&material.leaf_der);
        let leaf_validity = leaf.validity();
        let leaf_days = (leaf_validity.not_after.timestamp()
            - leaf_validity.not_before.timestamp())
            / SECONDS_PER_DAY;
        assert!(leaf_days <= 365, "leaf days = {leaf_days}");
        assert!(
            leaf.extended_key_usage()
                .unwrap()
                .unwrap()
                .value
                .server_auth
        );
        assert!(leaf
            .basic_constraints()
            .unwrap()
            .map(|extension| !extension.value.ca)
            .unwrap_or(true));
        let san = leaf.subject_alternative_name().unwrap().unwrap();
        let mut ips = Vec::new();
        let mut dns = Vec::new();
        for name in &san.value.general_names {
            match name {
                GeneralName::IPAddress(bytes) => {
                    if bytes.len() == 4 {
                        ips.push(IpAddr::V4(Ipv4Addr::new(
                            bytes[0], bytes[1], bytes[2], bytes[3],
                        )));
                    } else if bytes.len() == 16 {
                        let mut octets = [0u8; 16];
                        octets.copy_from_slice(bytes);
                        ips.push(IpAddr::V6(Ipv6Addr::from(octets)));
                    }
                }
                GeneralName::DNSName(name) => dns.push((*name).to_owned()),
                _ => {}
            }
        }
        assert!(ips.contains(&IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))));
        assert!(ips.contains(&IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(ips.contains(&IpAddr::V4(Ipv4Addr::new(192, 168, 110, 25))));
        assert!(dns.contains(&"localhost".to_owned()));
        assert!(dns.contains(&"palmhost".to_owned()));
        assert!(dns.contains(&"palmhost.local".to_owned()));

        // The leaf verifies against the CA and matches its key.
        let leaf_key =
            KeyPair::from_pem(&fs::read_to_string(dir.join("server.key")).unwrap()).unwrap();
        check_leaf(
            &material.leaf_der,
            &leaf_key,
            &material.ca.der,
            &hosts,
            now_unix(),
        )
        .expect("fresh leaf is current");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for key in ["ca.key", "server.key"] {
                let mode = fs::metadata(dir.join(key)).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "{key} mode");
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reuses_ca_and_leaf_when_current() {
        let dir = temp_dir("reuse");
        let hosts = test_hosts();
        let first = ensure_tls(&dir, &hosts).unwrap();
        let ca_pem = first.ca.pem.clone();
        let leaf_pem = first.leaf_pem.clone();
        let ca_key = fs::read(dir.join("ca.key")).unwrap();

        let second = ensure_tls(&dir, &hosts).unwrap();
        assert!(!second.created_ca);
        assert!(!second.renewed_leaf);
        assert_eq!(second.ca.pem, ca_pem);
        assert_eq!(second.leaf_pem, leaf_pem);
        assert_eq!(fs::read(dir.join("ca.key")).unwrap(), ca_key);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn renews_leaf_with_the_same_ca_when_hosts_change() {
        let dir = temp_dir("hosts");
        let hosts = test_hosts();
        let first = ensure_tls(&dir, &hosts).unwrap();
        let ca_pem = first.ca.pem.clone();

        let mut extended = hosts.clone();
        extended.push("192.168.1.99".into());
        let second = ensure_tls(&dir, &extended).unwrap();
        assert!(!second.created_ca, "CA must be reused");
        assert!(second.renewed_leaf, "leaf must be re-issued");
        assert_eq!(second.ca.pem, ca_pem);
        assert_ne!(second.leaf_der, first.leaf_der);
        let leaf_key =
            KeyPair::from_pem(&fs::read_to_string(dir.join("server.key")).unwrap()).unwrap();
        check_leaf(
            &second.leaf_der,
            &leaf_key,
            &second.ca.der,
            &extended,
            now_unix(),
        )
        .expect("renewed leaf covers the new address");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn renews_leaf_when_files_are_missing_or_ca_is_missing() {
        let dir = temp_dir("missing");
        let hosts = test_hosts();
        let first = ensure_tls(&dir, &hosts).unwrap();
        let ca_pem = first.ca.pem.clone();
        fs::remove_file(dir.join("server.crt")).unwrap();
        fs::remove_file(dir.join("server.key")).unwrap();
        let second = ensure_tls(&dir, &hosts).unwrap();
        assert!(!second.created_ca);
        assert!(second.renewed_leaf);
        assert_eq!(second.ca.pem, ca_pem);

        // Removing the CA starts a fresh root; the leaf follows it.
        fs::remove_file(dir.join("ca.crt")).unwrap();
        fs::remove_file(dir.join("ca.key")).unwrap();
        let third = ensure_tls(&dir, &hosts).unwrap();
        assert!(third.created_ca);
        assert!(third.renewed_leaf);
        assert_ne!(third.ca.pem, ca_pem);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_leaf_detects_expiring_certificate() {
        let dir = temp_dir("expiring");
        let hosts = test_hosts();
        let material = ensure_tls(&dir, &hosts).unwrap();
        let leaf_key =
            KeyPair::from_pem(&fs::read_to_string(dir.join("server.key")).unwrap()).unwrap();
        let future = now_unix() + (LEAF_VALIDITY_DAYS - 10) * SECONDS_PER_DAY;
        assert_eq!(
            check_leaf(
                &material.leaf_der,
                &leaf_key,
                &material.ca.der,
                &hosts,
                future
            ),
            Err(LeafProblem::ExpiringSoon)
        );
        let missing = check_leaf(
            &material.leaf_der,
            &leaf_key,
            &material.ca.der,
            &["10.0.0.1".to_owned()],
            now_unix(),
        );
        assert!(matches!(missing, Err(LeafProblem::MissingHosts(_))));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_leaf_rejects_a_different_ca_and_key() {
        let dir = temp_dir("issuer");
        let hosts = test_hosts();
        let material = ensure_tls(&dir, &hosts).unwrap();
        let other_key = KeyPair::generate().unwrap();
        assert_eq!(
            check_leaf(
                &material.leaf_der,
                &other_key,
                &material.ca.der,
                &hosts,
                now_unix()
            ),
            Err(LeafProblem::KeyMismatch)
        );
        let fresh = ensure_tls(&temp_dir("issuer2"), &hosts).unwrap();
        assert_eq!(
            check_leaf(
                &material.leaf_der,
                &KeyPair::from_pem(&fs::read_to_string(dir.join("server.key")).unwrap()).unwrap(),
                &fresh.ca.der,
                &hosts,
                now_unix()
            ),
            Err(LeafProblem::WrongIssuer)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_san_names_cover_loopback_and_lan_addresses() {
        let names = default_san_names();
        assert!(names.iter().any(|name| name == "localhost"));
        assert!(names.iter().any(|name| name == "127.0.0.1"));
        assert!(names.iter().any(|name| name == "::1"));
        for interface in if_addrs::get_if_addrs().unwrap_or_default() {
            let ip = interface.ip();
            if !ip.is_loopback() && !ip.is_unspecified() {
                assert!(
                    names.iter().any(|name| name == &ip.to_string()),
                    "missing interface address {ip}"
                );
            }
        }
    }

    #[test]
    fn mobileconfig_is_a_plist_profile_with_the_der_payload() {
        let der = vec![1u8, 2, 3, 4, 5];
        let config = build_mobileconfig(&der, "PalmPad Local CA", "PalmPad");
        assert!(config.starts_with("<?xml version=\"1.0\""));
        assert!(config.contains("<key>PayloadType</key><string>com.apple.security.root</string>"));
        assert!(config.contains("<key>PayloadType</key><string>Configuration</string>"));
        assert!(config.contains(&STANDARD.encode(&der)));
        assert_eq!(config.matches("PayloadUUID").count() >= 2, true);
    }
}
