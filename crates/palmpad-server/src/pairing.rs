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

    pub fn verify_and_burn(&mut self, candidate: &str) -> bool {
        if self.burned || Instant::now() >= self.expires_at {
            return false;
        }
        if self.value == candidate {
            self.burned = true;
            true
        } else {
            false
        }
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
    pub token: String,
    pub fingerprint: String,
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
            token: token.to_owned(),
            fingerprint,
        }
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
    fn token_is_single_use_and_expires() {
        let mut token = PairingToken::new("abc".into(), Duration::from_secs(60));
        assert!(!token.verify_and_burn("wrong"));
        assert!(token.verify_and_burn("abc"));
        assert!(!token.verify_and_burn("abc"), "token must be burned");

        let mut expired = PairingToken::new("abc".into(), Duration::ZERO);
        assert!(!expired.verify_and_burn("abc"));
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
    }
}
