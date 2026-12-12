use crate::{ControlMessage, Error, Result};

/// Encode a control message as a named MessagePack map.
///
/// `to_vec_named` keeps string field names, which is what the TypeScript
/// decoder expects and what makes captured frames debuggable.
pub fn encode_control(message: &ControlMessage) -> Result<Vec<u8>> {
    rmp_serde::to_vec_named(message).map_err(|e| Error::Codec(e.to_string()))
}

/// Decode a control message from a MessagePack map.
pub fn decode_control(bytes: &[u8]) -> Result<ControlMessage> {
    rmp_serde::from_slice(bytes).map_err(|e| Error::Codec(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientRole, FileChunk, Hello, Key, KeyAction, KeyEvent, Modifiers, TextCommit};

    #[test]
    fn hello_round_trips() {
        let msg = ControlMessage::Hello(Hello {
            protocol: 1,
            device_id: Some("dev-1".into()),
            device_name: Some("iPhone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["text".into(), "mouse".into()],
        });

        let bytes = encode_control(&msg).expect("encode");
        let decoded = decode_control(&bytes).expect("decode");
        assert_eq!(msg, decoded);
    }

    #[test]
    fn text_commit_round_trips() {
        let msg = ControlMessage::TextCommit(TextCommit {
            id: "8f14e45f".into(),
            text: "你好，PalmPad".into(),
            auto_send: true,
            live_id: None,
            force: false,
        });

        let bytes = encode_control(&msg).expect("encode");
        let decoded = decode_control(&bytes).expect("decode");
        assert_eq!(msg, decoded);
    }

    #[test]
    fn key_event_round_trips() {
        let msg = ControlMessage::Key(KeyEvent {
            key: Key::Enter,
            mods: Modifiers {
                ctrl: true,
                alt: false,
                shift: false,
                meta: false,
            },
            action: KeyAction::Press,
        });

        let bytes = encode_control(&msg).expect("encode");
        let decoded = decode_control(&bytes).expect("decode");
        assert_eq!(msg, decoded);
    }

    #[test]
    fn file_chunk_keeps_binary_bytes() {
        let payload = vec![0u8, 1, 2, 0xfe, 0xff, 0x80];
        let msg = ControlMessage::FileChunk(FileChunk {
            id: "file-1".into(),
            offset: 4096,
            data: payload.clone(),
        });

        let bytes = encode_control(&msg).expect("encode");
        let decoded = decode_control(&bytes).expect("decode");

        match decoded {
            ControlMessage::FileChunk(chunk) => {
                assert_eq!(chunk.offset, 4096);
                assert_eq!(chunk.data, payload);
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[test]
    fn unknown_type_is_rejected() {
        // A map with a discriminator but no matching variant.
        let mut bytes = Vec::new();
        rmp::encode::write_map_len(&mut bytes, 1).unwrap();
        rmp::encode::write_str(&mut bytes, "type").unwrap();
        rmp::encode::write_str(&mut bytes, "nope").unwrap();

        let err = decode_control(&bytes).expect_err("must reject unknown type");
        assert!(matches!(err, Error::Codec(_)));
    }

    #[test]
    fn malformed_bytes_are_rejected() {
        let err = decode_control(&[0xc1]).expect_err("must reject malformed msgpack");
        assert!(matches!(err, Error::Codec(_)));
    }
}
