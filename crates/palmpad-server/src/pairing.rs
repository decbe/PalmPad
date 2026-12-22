use std::time::{Duration, Instant};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use palmpad_crypto::Identity;

/// Pairing tokens are short-lived and single-use.
pub const PAIRING_TOKEN_TTL: Duration = Duration::from_secs(120);

pub fn generate_token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("OS random source");
    URL_SAFE_NO_PAD.encode(bytes)
}

/// A one-time token embedded in the pairing QR.
///
/// Validation and consumption are separate: a first pairing checks the token
/// at connect time but only burns it after `auth_ok` has been sent, so a
/// network drop or a failed approval prompt during the handshake leaves the
/// same QR valid for a retry inside its TTL.
#[derive(Debug, Clone)]
pub struct PairingToken {
    value: String,
    expires_at: Instant,
    burned: bool,
}

impl PairingToken {
    pub fn new(value: String, ttl: Duration) -> Self {
        Self {
            value,
            expires_at: Instant::now() + ttl,
            burned: false,
        }
    }

    /// Validate without consuming the token.
    pub fn check(&self, candidate: &str) -> bool {
        !self.burned && Instant::now() < self.expires_at && self.value == candidate
    }

    /// Validate and mark the token consumed.
    pub fn burn(&mut self, candidate: &str) -> bool {
        if !self.check(candidate) {
            return false;
        }
        self.burned = true;
        true
    }

    pub fn verify_and_burn(&mut self, candidate: &str) -> bool {
        self.burn(candidate)
    }

    pub fn is_valid(&self) -> bool {
        !self.burned && Instant::now() < self.expires_at
    }
}

/// Everything the QR needs. The token is not a secret from the person
/// scanning it; it only prevents random clients from starting a first pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingInfo {
    pub uri: String,
    /// Same pairing parameters as a browser URL for the PWA fallback. The
    /// token is in the fragment so it never reaches the server's access log.
    pub web_url: String,
    /// HTTPS pairing URL on the TLS listener, when HTTPS is enabled. Preferred
    /// on iPhone because the microphone (secure context) only works there.
    pub web_url_tls: Option<String>,
    /// HTTPS listener port when enabled.
    pub tls_port: Option<u16>,
    pub token: String,
    pub fingerprint: String,
    /// Host used for `web_url` / `web_url_tls`.
    pub host: String,
    /// HTTP listener port embedded in the base `palmpad://pair` URI.
    pub port: u16,
}

impl PairingInfo {
    pub fn new(identity: &Identity, host: &str, port: u16, token: &str) -> Self {
        let public_key = URL_SAFE_NO_PAD.encode(identity.public_key());
        let fingerprint = identity.short_fingerprint();
        let uri = format!(
            "palmpad://pair?v=1&host={host}&port={port}&pk={public_key}&fp={fingerprint}&token={token}"
        );
        let web_url = format!("http://{host}:{port}/#token={token}");
        Self {
            uri,
            web_url,
            web_url_tls: None,
            tls_port: None,
            token: token.to_owned(),
            fingerprint,
            host: host.to_owned(),
            port,
        }
    }

    /// Add the HTTPS listener to this pairing: appends `tls=1&tls_port=…` to
    /// the `palmpad://pair` URI and builds the `https://host:tls_port/#token=`
    /// browser URL. Existing HTTP fields stay intact for older clients.
    pub fn with_tls(mut self, tls_port: u16) -> Self {
        self.tls_port = Some(tls_port);
        self.web_url_tls = Some(format!(
            "https://{}:{}/#token={}",
            self.host, tls_port, self.token
        ));
        self.uri = format!("{}&tls=1&tls_port={tls_port}", self.uri);
        self
    }

    /// The recommended browser URL: HTTPS when TLS is enabled, HTTP otherwise.
    pub fn preferred_web_url(&self) -> &str {
        self.web_url_tls.as_deref().unwrap_or(&self.web_url)
    }
}

/// Synchronous approval hook. The CLI prompts on stdin; tests auto-approve.
pub trait PairingApprover: Send + Sync {
    fn approve(&self, sas: &str, device_name: &str) -> bool;
}

pub struct AutoApprover;

impl PairingApprover for AutoApprover {
    fn approve(&self, _sas: &str, _device_name: &str) -> bool {
        true
    }
}

pub struct RejectApprover;

impl PairingApprover for RejectApprover {
    fn approve(&self, _sas: &str, _device_name: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_checks_burns_and_expires() {
        let mut token = PairingToken::new("abc".into(), Duration::from_secs(60));
        assert!(!token.check("wrong"));
        // Checking is repeatable until a successful session burns the token.
        assert!(token.check("abc"));
        assert!(token.check("abc"));
        assert!(!token.burn("wrong"));
        assert!(token.burn("abc"));
        assert!(!token.check("abc"));
        assert!(!token.burn("abc"), "token must stay burned");

        let mut expired = PairingToken::new("abc".into(), Duration::ZERO);
        assert!(!expired.check("abc"));
        assert!(!expired.burn("abc"));
    }

    #[test]
    fn pairing_uri_contains_public_key_and_token() {
        let identity = Identity::generate().unwrap();
        let info = PairingInfo::new(&identity, "192.168.1.20", 12000, "tok");
        assert!(info
            .uri
            .starts_with("palmpad://pair?v=1&host=192.168.1.20&port=12000"));
        assert!(info.uri.contains("&pk="));
        assert!(info.uri.contains("&fp="));
        assert!(info.uri.ends_with("&token=tok"));
        assert_eq!(info.fingerprint.len(), 16);
        assert_eq!(info.web_url, "http://192.168.1.20:12000/#token=tok");
        assert!(info.web_url_tls.is_none());
        assert_eq!(info.preferred_web_url(), info.web_url);
    }

    #[test]
    fn pairing_with_tls_advertises_the_https_entry_point() {
        let identity = Identity::generate().unwrap();
        let info = PairingInfo::new(&identity, "192.168.1.20", 12000, "tok").with_tls(12443);
        assert_eq!(info.tls_port, Some(12443));
        assert_eq!(
            info.web_url_tls.as_deref(),
            Some("https://192.168.1.20:12443/#token=tok")
        );
        assert_eq!(info.web_url, "http://192.168.1.20:12000/#token=tok");
        assert_eq!(
            info.preferred_web_url(),
            "https://192.168.1.20:12443/#token=tok"
        );
        assert!(info.uri.contains("&tls=1"));
        assert!(info.uri.contains("&tls_port=12443"));
        assert!(info
            .uri
            .starts_with("palmpad://pair?v=1&host=192.168.1.20&port=12000"));
    }
}
