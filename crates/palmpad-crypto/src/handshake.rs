use sha2::{Digest, Sha256};
use snow::{params::NoiseParams, Builder, HandshakeState};

use crate::error::{CryptoError, Result};

/// Noise handshake pattern.
///
/// - `XX`: neither side knows the other's static key. Used for first pairing;
///   the 6-digit SAS is derived from the completed handshake hash.
/// - `IK`: the initiator knows the responder's static key (from the QR code),
///   the responder learns the initiator's static key. Used for reconnects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    Xx,
    Ik,
}

impl Pattern {
    pub fn noise_name(self) -> &'static str {
        match self {
            Pattern::Xx => "Noise_XX_25519_ChaChaPoly_BLAKE2s",
            Pattern::Ik => "Noise_IK_25519_ChaChaPoly_BLAKE2s",
        }
    }

    pub fn params(self) -> Result<NoiseParams> {
        self.noise_name()
            .parse()
            .map_err(|e| CryptoError::Noise(format!("invalid noise params: {e}")))
    }
}

/// A long-lived X25519 identity keypair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticKeypair {
    pub private: Vec<u8>,
    pub public: Vec<u8>,
}

impl StaticKeypair {
    pub fn generate() -> Result<Self> {
        let keypair = Builder::new(Pattern::Xx.params()?)
            .generate_keypair()
            .map_err(|e| CryptoError::Noise(e.to_string()))?;
        Ok(Self {
            private: keypair.private,
            public: keypair.public,
        })
    }

    pub fn public_hex(&self) -> String {
        hex::encode(&self.public)
    }
}

/// The PC's long-lived identity. The public key is carried in the pairing QR;
/// the fingerprint is what a human can compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    keypair: StaticKeypair,
}

impl Identity {
    pub fn generate() -> Result<Self> {
        Ok(Self {
            keypair: StaticKeypair::generate()?,
        })
    }

    /// Rebuild the identity from a stored 32-byte X25519 private key.
    ///
    /// The public key is re-derived rather than stored, so a key file only has
    /// to carry the private half and a truncated file is rejected instead of
    /// silently producing a different identity.
    pub fn from_private(private: &[u8]) -> Result<Self> {
        use snow::params::DHChoice;
        use snow::resolvers::{CryptoResolver, DefaultResolver};

        if private.len() != 32 {
            return Err(CryptoError::InvalidLength(private.len()));
        }
        let mut dh = DefaultResolver
            .resolve_dh(&DHChoice::Curve25519)
            .ok_or_else(|| CryptoError::Noise("no Curve25519 provider".into()))?;
        dh.set(private);
        Ok(Self {
            keypair: StaticKeypair {
                private: private.to_vec(),
                public: dh.pubkey().to_vec(),
            },
        })
    }

    /// The 32-byte private key. Only `save` should need this.
    pub fn private_bytes(&self) -> &[u8] {
        &self.keypair.private
    }

    /// Read the identity from `path`, creating and writing it when missing.
    ///
    /// The QR carries this public key, so it must be identical after a restart:
    /// otherwise a paired phone's stored PC key stops matching and every reboot
    /// would force a re-pair. A missing file is normal (first run); an
    /// unreadable or malformed one is an error, not a silent new identity,
    /// because silently rotating the key would break every paired device.
    pub fn load_or_create(path: &std::path::Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let bytes = hex::decode(text.trim()).map_err(|_| {
                    CryptoError::Storage(format!(
                        "{} does not contain a hex-encoded key",
                        path.display()
                    ))
                })?;
                Self::from_private(&bytes)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let identity = Self::generate()?;
                identity.save(path)?;
                Ok(identity)
            }
            Err(error) => Err(CryptoError::Storage(format!(
                "cannot read {}: {error}",
                path.display()
            ))),
        }
    }

    /// Write the private key atomically (temp file + rename), 0600 on unix.
    pub fn save(&self, path: &std::path::Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|error| {
                    CryptoError::Storage(format!("cannot create {}: {error}", parent.display()))
                })?;
            }
        }
        let temp = path.with_extension("key.tmp");
        std::fs::write(&temp, format!("{}\n", hex::encode(self.private_bytes()))).map_err(
            |error| CryptoError::Storage(format!("cannot write {}: {error}", temp.display())),
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600)).map_err(
                |error| {
                    CryptoError::Storage(format!(
                        "cannot restrict permissions on {}: {error}",
                        temp.display()
                    ))
                },
            )?;
        }
        std::fs::rename(&temp, path).map_err(|error| {
            CryptoError::Storage(format!("cannot replace {}: {error}", path.display()))
        })?;
        Ok(())
    }

    pub fn keypair(&self) -> &StaticKeypair {
        &self.keypair
    }

    pub fn public_key(&self) -> &[u8] {
        &self.keypair.public
    }

    pub fn fingerprint(&self) -> String {
        let digest = Sha256::digest(&self.keypair.public);
        hex::encode(digest)
    }

    pub fn short_fingerprint(&self) -> String {
        self.fingerprint()[..16].to_ascii_uppercase()
    }
}

/// A Noise handshake state. One instance per connection.
pub struct Handshake {
    state: HandshakeState,
    pattern: Pattern,
}

impl Handshake {
    fn new(
        pattern: Pattern,
        local: &StaticKeypair,
        remote_public: Option<&[u8]>,
        initiator: bool,
    ) -> Result<Self> {
        let mut builder = Builder::new(pattern.params()?).local_private_key(&local.private);
        if let Some(remote) = remote_public {
            builder = builder.remote_public_key(remote);
        }
        let state = if initiator {
            builder
                .build_initiator()
                .map_err(|e| CryptoError::Noise(e.to_string()))?
        } else {
            builder
                .build_responder()
                .map_err(|e| CryptoError::Noise(e.to_string()))?
        };
        Ok(Self { state, pattern })
    }

    pub fn initiator_xx(local: &StaticKeypair) -> Result<Self> {
        Self::new(Pattern::Xx, local, None, true)
    }

    pub fn responder_xx(local: &StaticKeypair) -> Result<Self> {
        Self::new(Pattern::Xx, local, None, false)
    }

    pub fn initiator_ik(local: &StaticKeypair, remote_public: &[u8]) -> Result<Self> {
        Self::new(Pattern::Ik, local, Some(remote_public), true)
    }

    pub fn responder_ik(local: &StaticKeypair) -> Result<Self> {
        Self::new(Pattern::Ik, local, None, false)
    }

    pub fn pattern(&self) -> Pattern {
        self.pattern
    }

    /// Write the next handshake message (including any payload).
    pub fn write(&mut self, payload: &[u8]) -> Result<Vec<u8>> {
        let mut out = vec![0u8; 65535];
        let len = self
            .state
            .write_message(payload, &mut out)
            .map_err(|e| CryptoError::Noise(e.to_string()))?;
        out.truncate(len);
        Ok(out)
    }

    /// Read the next handshake message and return its payload.
    pub fn read(&mut self, message: &[u8]) -> Result<Vec<u8>> {
        let mut payload = vec![0u8; 65535];
        let len = self
            .state
            .read_message(message, &mut payload)
            .map_err(|e| CryptoError::Noise(e.to_string()))?;
        payload.truncate(len);
        Ok(payload)
    }

    pub fn is_finished(&self) -> bool {
        self.state.is_handshake_finished()
    }

    /// The peer's static public key, available once the handshake has carried
    /// it (XX: after message 2/3; IK: after the responder processes message 1).
    pub fn remote_static(&self) -> Option<Vec<u8>> {
        self.state.get_remote_static().map(|key| key.to_vec())
    }

    /// Six-digit short authentication string derived from the transcript.
    ///
    /// Both sides must display the same value; the user confirms the match on
    /// the PC before a first pairing is accepted. This is a detection control,
    /// not a replacement for the Noise authentication itself.
    pub fn sas(&self) -> Result<String> {
        let hash = self.handshake_hash()?;
        let value = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]) % 1_000_000;
        Ok(format!("{value:06}"))
    }

    /// The transcript hash. Only meaningful once the handshake is finished.
    pub fn handshake_hash(&self) -> Result<Vec<u8>> {
        if !self.is_finished() {
            return Err(CryptoError::HandshakeNotFinished);
        }
        Ok(self.state.get_handshake_hash().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete_xx(initiator: &StaticKeypair, responder: &StaticKeypair) -> (Handshake, Handshake) {
        let mut i = Handshake::initiator_xx(initiator).unwrap();
        let mut r = Handshake::responder_xx(responder).unwrap();

        let m1 = i.write(&[]).unwrap();
        r.read(&m1).unwrap();

        let m2 = r.write(&[]).unwrap();
        i.read(&m2).unwrap();

        let m3 = i.write(&[]).unwrap();
        r.read(&m3).unwrap();

        assert!(i.is_finished());
        assert!(r.is_finished());
        (i, r)
    }

    fn complete_ik(initiator: &StaticKeypair, responder: &StaticKeypair) -> (Handshake, Handshake) {
        let mut i = Handshake::initiator_ik(initiator, &responder.public).unwrap();
        let mut r = Handshake::responder_ik(responder).unwrap();

        let m1 = i.write(&[]).unwrap();
        r.read(&m1).unwrap();

        let m2 = r.write(&[]).unwrap();
        i.read(&m2).unwrap();

        assert!(i.is_finished());
        assert!(r.is_finished());
        (i, r)
    }

    #[test]
    fn xx_handshake_has_matching_transcript() {
        let a = StaticKeypair::generate().unwrap();
        let b = StaticKeypair::generate().unwrap();
        let (i, r) = complete_xx(&a, &b);
        assert_eq!(i.handshake_hash().unwrap(), r.handshake_hash().unwrap());
    }

    #[test]
    fn ik_handshake_has_matching_transcript() {
        let a = StaticKeypair::generate().unwrap();
        let b = StaticKeypair::generate().unwrap();
        let (i, r) = complete_ik(&a, &b);
        assert_eq!(i.handshake_hash().unwrap(), r.handshake_hash().unwrap());
    }

    #[test]
    fn handshake_exposes_peer_static_and_matching_sas() {
        let a = StaticKeypair::generate().unwrap();
        let b = StaticKeypair::generate().unwrap();

        let (i, r) = complete_xx(&a, &b);
        assert_eq!(r.remote_static().unwrap(), a.public);
        assert_eq!(i.remote_static().unwrap(), b.public);
        assert_eq!(i.sas().unwrap(), r.sas().unwrap());
        assert_eq!(i.sas().unwrap().len(), 6);

        let (i, r) = complete_ik(&a, &b);
        assert_eq!(r.remote_static().unwrap(), a.public);
        assert_eq!(i.remote_static().unwrap(), b.public);
        assert_eq!(i.sas().unwrap(), r.sas().unwrap());
    }

    #[test]
    fn ik_rejects_wrong_responder_key() {
        let initiator = StaticKeypair::generate().unwrap();
        let responder = StaticKeypair::generate().unwrap();
        let wrong = StaticKeypair::generate().unwrap();

        let mut i = Handshake::initiator_ik(&initiator, &wrong.public).unwrap();
        let mut r = Handshake::responder_ik(&responder).unwrap();

        let m1 = i.write(&[]).unwrap();
        assert!(
            r.read(&m1).is_err(),
            "responder must reject the DH mismatch"
        );
    }

    #[test]
    fn xx_rejects_tampered_encrypted_message() {
        let a = StaticKeypair::generate().unwrap();
        let b = StaticKeypair::generate().unwrap();

        let mut i = Handshake::initiator_xx(&a).unwrap();
        let mut r = Handshake::responder_xx(&b).unwrap();

        let m1 = i.write(&[]).unwrap();
        r.read(&m1).unwrap();

        // XX message 2 carries the responder's encrypted static key.
        let mut m2 = r.write(&[]).unwrap();
        m2[0] ^= 0x01;
        assert!(i.read(&m2).is_err(), "tampered handshake must fail");
    }

    #[test]
    fn handshake_hash_before_finish_is_rejected() {
        let a = StaticKeypair::generate().unwrap();
        let i = Handshake::initiator_xx(&a).unwrap();
        assert!(matches!(
            i.handshake_hash(),
            Err(CryptoError::HandshakeNotFinished)
        ));
    }

    fn temp_key(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "palmpad-identity-{name}-{}-{nanos}/identity.key",
            std::process::id()
        ))
    }

    #[test]
    fn identity_survives_a_restart() {
        let path = temp_key("restart");
        let first = Identity::load_or_create(&path).unwrap();
        // A second process reading the same file must get the same identity:
        // every paired phone stores this public key and reconnects with IK.
        let second = Identity::load_or_create(&path).unwrap();
        assert_eq!(first.public_key(), second.public_key());
        assert_eq!(first.fingerprint(), second.fingerprint());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_saved_key_is_private_on_unix() {
        let path = temp_key("perms");
        Identity::load_or_create(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.trim().len(), 64, "32 bytes of hex private key");
        assert!(!text.contains("identity"), "only the key, no metadata");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "the private key must not be world-readable");
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_stored_identity_still_answers_the_paired_phone() {
        // The real failure mode of a lost identity: the phone stored the PC key
        // in the QR and now starts IK with it. If the key rotated, this fails.
        let path = temp_key("ik");
        let identity = Identity::load_or_create(&path).unwrap();
        let reloaded = Identity::load_or_create(&path).unwrap();

        let phone = StaticKeypair::generate().unwrap();
        let before = Identity::generate().unwrap();
        assert_ne!(
            before.public_key(),
            identity.public_key(),
            "a fresh identity is a different PC"
        );

        let mut i = Handshake::initiator_ik(&phone, identity.public_key()).unwrap();
        let mut r = Handshake::responder_ik(reloaded.keypair()).unwrap();
        let m1 = i.write(&[]).unwrap();
        r.read(&m1).unwrap();
        let m2 = r.write(&[]).unwrap();
        i.read(&m2).unwrap();
        assert!(i.is_finished() && r.is_finished());
        assert_eq!(i.handshake_hash().unwrap(), r.handshake_hash().unwrap());

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_corrupt_key_file_is_an_error_not_a_new_identity() {
        let path = temp_key("corrupt");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "not hex at all").unwrap();
        assert!(matches!(
            Identity::load_or_create(&path),
            Err(CryptoError::Storage(_))
        ));

        // A truncated but valid-hex key is rejected too, instead of deriving a
        // different public key from a short scalar.
        std::fs::write(&path, "00112233").unwrap();
        assert!(matches!(
            Identity::load_or_create(&path),
            Err(CryptoError::InvalidLength(4))
        ));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn an_identity_from_private_derives_the_same_public_key() {
        let identity = Identity::generate().unwrap();
        let rebuilt = Identity::from_private(identity.private_bytes()).unwrap();
        assert_eq!(rebuilt.public_key(), identity.public_key());
        assert_eq!(rebuilt.private_bytes(), identity.private_bytes());
    }
}
