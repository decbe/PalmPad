//! Host-side transport contract shared by the desktop and mobile shells.
//!
//! The shell owns the socket; the rest of the app writes to lanes through this
//! trait. Keeping lanes explicit prevents bulk transfers from blocking the
//! control lane.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum HostError {
    #[error("transport is not connected")]
    NotConnected,

    #[error("send failed: {0}")]
    Send(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostConfig {
    pub device_name: String,
    pub auto_send: bool,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            device_name: "PalmPad Phone".into(),
            auto_send: true,
        }
    }
}

pub trait Transport: Send {
    fn send_control(&mut self, bytes: &[u8]) -> Result<(), HostError>;
    fn send_media(&mut self, bytes: &[u8]) -> Result<(), HostError>;
    fn send_bulk(&mut self, bytes: &[u8]) -> Result<(), HostError>;
    fn close(&mut self);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockTransport {
        control: Vec<Vec<u8>>,
        media: Vec<Vec<u8>>,
        bulk: Vec<Vec<u8>>,
    }

    impl Transport for MockTransport {
        fn send_control(&mut self, bytes: &[u8]) -> Result<(), HostError> {
            self.control.push(bytes.to_vec());
            Ok(())
        }
        fn send_media(&mut self, bytes: &[u8]) -> Result<(), HostError> {
            self.media.push(bytes.to_vec());
            Ok(())
        }
        fn send_bulk(&mut self, bytes: &[u8]) -> Result<(), HostError> {
            self.bulk.push(bytes.to_vec());
            Ok(())
        }
        fn close(&mut self) {}
    }

    #[test]
    fn lanes_are_independent() {
        let mut transport = MockTransport::default();
        transport.send_control(b"c").unwrap();
        transport.send_media(b"m").unwrap();
        transport.send_bulk(b"b").unwrap();

        assert_eq!(transport.control, vec![b"c".to_vec()]);
        assert_eq!(transport.media, vec![b"m".to_vec()]);
        assert_eq!(transport.bulk, vec![b"b".to_vec()]);
    }
}
