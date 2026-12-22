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
            attachments: vec![],
        });

        let bytes = encode_control(&msg).expect("encode");
        let decoded = decode_control(&bytes).expect("decode");
        assert_eq!(msg, decoded);
    }

    #[test]
    fn text_commit_keeps_attachment_paths_in_order() {
        let msg = ControlMessage::TextCommit(TextCommit {
            id: "8f14e45f".into(),
            text: "看看这两张图".into(),
            auto_send: false,
            attachments: vec![
                "/home/me/Downloads/PalmPad/a.png".into(),
                "/home/me/Downloads/PalmPad/b (1).jpg".into(),
            ],
        });

        let bytes = encode_control(&msg).expect("encode");
        let decoded = decode_control(&bytes).expect("decode");
        assert_eq!(msg, decoded);
    }

    #[test]
    fn text_commit_without_attachments_decodes_as_empty() {
        // A v6 client that predates the field sends the same map without it.
        let mut bytes = Vec::new();
        rmp::encode::write_map_len(&mut bytes, 4).unwrap();
        rmp::encode::write_str(&mut bytes, "type").unwrap();
        rmp::encode::write_str(&mut bytes, "text_commit").unwrap();
        rmp::encode::write_str(&mut bytes, "id").unwrap();
        rmp::encode::write_str(&mut bytes, "old-1").unwrap();
        rmp::encode::write_str(&mut bytes, "text").unwrap();
        rmp::encode::write_str(&mut bytes, "旧客户端").unwrap();
        rmp::encode::write_str(&mut bytes, "auto_send").unwrap();
        rmp::encode::write_bool(&mut bytes, false).unwrap();

        match decode_control(&bytes).expect("decode") {
            ControlMessage::TextCommit(commit) => {
                assert_eq!(commit.id, "old-1");
                assert!(commit.attachments.is_empty());
            }
            other => panic!("unexpected message: {other:?}"),
        }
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
    fn asr_messages_round_trip_with_binary_chunks() {
        let messages = vec![
            ControlMessage::AsrStart(crate::AsrStart { id: "asr-1".into() }),
            ControlMessage::AsrChunk(crate::AsrChunk {
                id: "asr-1".into(),
                data: vec![0x00, 0x80, 0xff, 0x7f, 0x10, 0x20],
            }),
            ControlMessage::AsrStop(crate::AsrStop { id: "asr-1".into() }),
            ControlMessage::AsrCancel(crate::AsrCancel { id: "asr-1".into() }),
            ControlMessage::AsrResult(crate::AsrResult {
                id: "asr-1".into(),
                text: "你好世界".into(),
                language: Some("zh".into()),
            }),
            ControlMessage::AsrError(crate::AsrError {
                id: "asr-1".into(),
                code: "empty_audio".into(),
                message: "没有听到语音".into(),
            }),
        ];
        for message in messages {
            let bytes = encode_control(&message).expect("encode");
            let decoded = decode_control(&bytes).expect("decode");
            assert_eq!(message, decoded);

            // The discriminator is the snake_case wire name and the chunk
            // payload is MessagePack bin, not a base64 string.
            let raw = String::from_utf8_lossy(&bytes);
            match &message {
                ControlMessage::AsrStart(_) => assert!(raw.contains("asr_start")),
                ControlMessage::AsrChunk(chunk) => {
                    assert!(raw.contains("asr_chunk"));
                    assert!(raw.contains("data"));
                    // Base64 of the payload would be visible as text; the bin
                    // header keeps the raw bytes in the stream instead.
                    let encoded = base64_encode(&chunk.data);
                    assert!(!raw.contains(&encoded));
                    assert_eq!(chunk.data.len(), 6);
                }
                ControlMessage::AsrStop(_) => assert!(raw.contains("asr_stop")),
                ControlMessage::AsrCancel(_) => assert!(raw.contains("asr_cancel")),
                ControlMessage::AsrResult(_) => assert!(raw.contains("asr_result")),
                ControlMessage::AsrError(_) => assert!(raw.contains("asr_error")),
                _ => unreachable!(),
            }
        }
    }

    fn base64_encode(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
            let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
            let group = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((group >> 18) & 63) as usize] as char);
            out.push(TABLE[((group >> 12) & 63) as usize] as char);
            out.push(if chunk.len() > 1 {
                TABLE[((group >> 6) & 63) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[(group & 63) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    #[test]
    fn ws_video_messages_round_trip() {
        use crate::{
            ControlMessage, RtcOptions, VideoError, VideoKeyframe, VideoStart, VideoStop,
            VideoTicket,
        };
        let messages = [
            ControlMessage::VideoStart(VideoStart {
                request_id: Some("v-1".into()),
                options: Some(RtcOptions {
                    max_fps: Some(30),
                    max_width: Some(1920),
                    max_height: Some(1080),
                    max_bitrate_kbps: Some(8000),
                }),
            }),
            ControlMessage::VideoTicket(VideoTicket {
                request_id: Some("v-1".into()),
                ticket: "t-1".into(),
                expires_ms: 1_700_000_000_000,
                codec: "avc1.42c028".into(),
                width: 1920,
                height: 1080,
                max_width: 1920,
                max_height: 1080,
                fps: 30,
                bitrate_kbps: 8000,
            }),
            ControlMessage::VideoStop(VideoStop { request_id: None }),
            ControlMessage::VideoKeyframe(VideoKeyframe {
                request_id: Some("k-1".into()),
            }),
            ControlMessage::VideoError(VideoError {
                request_id: None,
                code: "capture_denied".into(),
                message: "无屏幕捕获权限".into(),
            }),
        ];
        for message in messages {
            let bytes = encode_control(&message).expect("encode");
            assert_eq!(decode_control(&bytes).expect("decode"), message);
        }
    }

    #[test]
    fn ws_mic_messages_round_trip() {
        use crate::{ControlMessage, MicError, MicStart, MicStop, MicTicket};
        let messages = [
            ControlMessage::MicStart(MicStart {
                request_id: Some("m-1".into()),
            }),
            ControlMessage::MicTicket(MicTicket {
                request_id: Some("m-1".into()),
                ticket: "t-2".into(),
                expires_ms: 1_700_000_000_000,
                codec: "pcm16".into(),
                sample_rate: 48_000,
                channels: 1,
                frame_ms: 20,
            }),
            ControlMessage::MicStop(MicStop { request_id: None }),
            ControlMessage::MicError(MicError {
                request_id: None,
                code: "mic_unavailable".into(),
                message: "虚拟麦克风不可用".into(),
            }),
        ];
        for message in messages {
            let bytes = encode_control(&message).expect("encode");
            assert_eq!(decode_control(&bytes).expect("decode"), message);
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
