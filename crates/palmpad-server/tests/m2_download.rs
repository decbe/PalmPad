//! PC → phone download: list the shared folder, then fetch a file as an
//! acknowledged chunk stream and verify the bytes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, Auth, AuthChallenge, ClientRole, ControlMessage, FileFetch,
    FileList, Hello, PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::UnsupportedBackend;
use palmpad_server::pairing::AutoApprover;
use palmpad_server::{app, AppState, MemoryDeviceStore, RecordingTextSink};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "palmpad-dl-{tag}-{}-{nanos}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct TestServer {
    url: String,
    state: Arc<AppState>,
    share: std::path::PathBuf,
}

async fn start() -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let share = temp_dir("share");
    let state = AppState::new(
        addr.ip().to_string(),
        addr.port(),
        Arc::new(MemoryDeviceStore::new()),
        Arc::new(UnsupportedBackend),
        Arc::new(RecordingTextSink::new()),
        Arc::new(AutoApprover),
    );
    state.configure_share(&share).unwrap();
    let server_state = state.clone();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app(server_state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    TestServer {
        url: format!("ws://{addr}/ws/control"),
        state,
        share,
    }
}

async fn send_plain(ws: &mut Ws, message: &ControlMessage) {
    ws.send(Message::Binary(encode_control(message).unwrap().into()))
        .await
        .unwrap();
}

async fn recv_plain(ws: &mut Ws) -> ControlMessage {
    match ws.next().await.unwrap().unwrap() {
        Message::Binary(bytes) => decode_control(&bytes).unwrap(),
        other => panic!("expected binary frame, got {other:?}"),
    }
}

async fn send_lane(ws: &mut Ws, tx: &mut LaneCipher, message: &ControlMessage) {
    let bytes = encode_control(message).unwrap();
    ws.send(Message::Binary(tx.seal(&bytes).unwrap().into()))
        .await
        .unwrap();
}

async fn recv_lane(ws: &mut Ws, rx: &mut LaneCipher) -> ControlMessage {
    let message = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("timed out")
        .expect("socket closed")
        .expect("socket error");
    match message {
        Message::Binary(bytes) => decode_control(&rx.open(&bytes).unwrap()).unwrap(),
        other => panic!("expected binary frame, got {other:?}"),
    }
}

async fn pair(server: &TestServer, keys: &StaticKeypair) -> (Ws, LaneCipher, LaneCipher) {
    let pairing = server.state.rotate_pairing_token();
    let (mut ws, _) = connect_async(format!("{}?token={}", server.url, pairing.token))
        .await
        .unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: None,
            device_name: Some("Download Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["files".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(server) => assert_eq!(server.protocol, PROTOCOL_VERSION),
        other => panic!("expected hello, got {other:?}"),
    }
    let mut handshake = Handshake::initiator_xx(keys).unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Auth(Auth {
            message: handshake.write(&[]).unwrap(),
        }),
    )
    .await;
    let challenge = match recv_plain(&mut ws).await {
        ControlMessage::AuthChallenge(AuthChallenge { message }) => message,
        other => panic!("expected auth challenge, got {other:?}"),
    };
    handshake.read(&challenge).unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Auth(Auth {
            message: handshake.write(&[]).unwrap(),
        }),
    )
    .await;
    let hash = handshake.handshake_hash().unwrap();
    let (tx, mut rx) =
        LaneCipher::for_peer(&hash, b"control", Direction::InitiatorToResponder).unwrap();
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AuthOk(_) => {}
        other => panic!("expected auth ok, got {other:?}"),
    }
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => assert_eq!(config.key, "auto_send"),
        other => panic!("expected config, got {other:?}"),
    }
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => assert_eq!(config.key, "control"),
        other => panic!("expected initial control config, got {other:?}"),
    }
    (ws, tx, rx)
}

#[tokio::test]
async fn lists_and_downloads_a_shared_file() {
    let server = start().await;
    let body: Vec<u8> = (0..(300 * 1024u32))
        .map(|index| (index % 251) as u8)
        .collect();
    std::fs::write(server.share.join("数据.bin"), &body).unwrap();
    std::fs::write(server.share.join("notes.txt"), b"hello").unwrap();
    std::fs::write(server.share.join(".secret"), b"hidden").unwrap();

    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx) = pair(&server, &keys).await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileList(FileList { path: None }),
    )
    .await;
    let entries = match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::FileListResult(result) => {
            assert!(result.detail.is_none(), "{result:?}");
            result.entries
        }
        other => panic!("expected a file list, got {other:?}"),
    };
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert!(names.contains(&"数据.bin"));
    assert!(names.contains(&"notes.txt"));
    assert!(!names.contains(&".secret"));

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileFetch(FileFetch {
            id: "dl-1".into(),
            name: "数据.bin".into(),
            path: None,
        }),
    )
    .await;

    let mut received = Vec::new();
    let expected_hash = blake3::hash(&body).to_hex().to_string();
    loop {
        match recv_lane(&mut ws, &mut rx).await {
            ControlMessage::FileOffer(offer) => {
                assert_eq!(offer.id, "dl-1");
                assert_eq!(offer.name, "数据.bin");
                assert_eq!(offer.size, body.len() as u64);
                assert_eq!(offer.hash.as_deref(), Some(expected_hash.as_str()));
            }
            ControlMessage::FileChunk(chunk) => {
                assert_eq!(chunk.id, "dl-1");
                assert_eq!(chunk.offset, received.len() as u64);
                received.extend_from_slice(&chunk.data);
                send_lane(
                    &mut ws,
                    &mut tx,
                    &ControlMessage::FileAck(palmpad_core::FileAck {
                        id: chunk.id,
                        offset: received.len() as u64,
                    }),
                )
                .await;
            }
            ControlMessage::FileResult(result) => {
                assert_eq!(result.status, palmpad_core::FileStatus::Done, "{result:?}");
                break;
            }
            other => panic!("unexpected message during download: {other:?}"),
        }
    }
    assert_eq!(received, body);
    assert_eq!(blake3::hash(&received).to_hex().to_string(), expected_hash);

    // Unknown names fail without leaking a path.
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileFetch(FileFetch {
            id: "dl-2".into(),
            name: "../../etc/passwd".into(),
            path: None,
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::FileResult(result) => {
            assert_eq!(result.status, palmpad_core::FileStatus::Failed);
            assert_eq!(result.detail.as_deref(), Some("file not found"));
        }
        other => panic!("expected a failed result, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&server.share);
}

#[tokio::test]
async fn lists_and_downloads_from_a_subdirectory() {
    let server = start().await;
    std::fs::create_dir_all(server.share.join("docs/2026")).unwrap();
    std::fs::write(server.share.join("docs/2026/report.txt"), b"quarterly").unwrap();
    std::fs::write(server.share.join("docs/readme.txt"), b"read me").unwrap();

    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx) = pair(&server, &keys).await;

    // The root lists the folder (with the dir flag) but not its contents.
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileList(FileList { path: None }),
    )
    .await;
    let entries = match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::FileListResult(result) => {
            assert!(result.detail.is_none(), "{result:?}");
            result.entries
        }
        other => panic!("expected a file list, got {other:?}"),
    };
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].name, "docs");
    assert!(entries[0].dir);

    // Listing the folder shows the nested folder first, then the file.
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileList(FileList {
            path: Some("docs".into()),
        }),
    )
    .await;
    let entries = match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::FileListResult(result) => {
            assert!(result.detail.is_none(), "{result:?}");
            result.entries
        }
        other => panic!("expected a file list, got {other:?}"),
    };
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, vec!["2026", "readme.txt"]);
    assert!(entries[0].dir);
    assert!(!entries[1].dir);

    // Fetch the nested file by naming the folder.
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileFetch(FileFetch {
            id: "sub-1".into(),
            name: "report.txt".into(),
            path: Some("docs/2026".into()),
        }),
    )
    .await;
    let mut received = Vec::new();
    let expected_hash = blake3::hash(b"quarterly").to_hex().to_string();
    loop {
        match recv_lane(&mut ws, &mut rx).await {
            ControlMessage::FileOffer(offer) => {
                assert_eq!(offer.id, "sub-1");
                assert_eq!(offer.size, 9);
                assert_eq!(offer.hash.as_deref(), Some(expected_hash.as_str()));
            }
            ControlMessage::FileChunk(chunk) => {
                received.extend_from_slice(&chunk.data);
                send_lane(
                    &mut ws,
                    &mut tx,
                    &ControlMessage::FileAck(palmpad_core::FileAck {
                        id: chunk.id,
                        offset: received.len() as u64,
                    }),
                )
                .await;
            }
            ControlMessage::FileResult(result) => {
                assert_eq!(result.status, palmpad_core::FileStatus::Done, "{result:?}");
                break;
            }
            other => panic!("unexpected message during download: {other:?}"),
        }
    }
    assert_eq!(received, b"quarterly");

    // Traversal is refused for both listing and fetching.
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileList(FileList {
            path: Some("../".into()),
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::FileListResult(result) => {
            assert_eq!(result.detail.as_deref(), Some("invalid folder path"));
            assert!(result.entries.is_empty());
        }
        other => panic!("expected a file list, got {other:?}"),
    }

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileFetch(FileFetch {
            id: "sub-2".into(),
            name: "passwd".into(),
            path: Some("../../etc".into()),
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::FileResult(result) => {
            assert_eq!(result.status, palmpad_core::FileStatus::Failed);
            assert_eq!(result.detail.as_deref(), Some("invalid folder path"));
        }
        other => panic!("expected a failed result, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&server.share);
}

#[tokio::test]
async fn download_requires_the_files_scope() {
    let server = start().await;
    std::fs::write(server.share.join("a.txt"), b"data").unwrap();
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, _tx, _rx) = pair(&server, &keys).await;

    // Pairing grants `files`; drop it and reconnect so the session sees it.
    let device_id = server
        .state
        .devices
        .all()
        .first()
        .map(|device| device.id.clone())
        .expect("paired device");
    server
        .state
        .set_scopes(&device_id, &["text".into()])
        .unwrap();
    let _ = ws.close(None).await;
    drop(ws);

    let (mut ws, _) = connect_async(server.url.clone()).await.unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: Some(device_id),
            device_name: Some("Download Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["files".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(_) => {}
        other => panic!("expected hello, got {other:?}"),
    }
    let mut handshake = Handshake::initiator_ik(&keys, server.state.identity.public_key()).unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Auth(Auth {
            message: handshake.write(&[]).unwrap(),
        }),
    )
    .await;
    let challenge = match recv_plain(&mut ws).await {
        ControlMessage::AuthChallenge(AuthChallenge { message }) => message,
        other => panic!("expected auth challenge, got {other:?}"),
    };
    handshake.read(&challenge).unwrap();
    let hash = handshake.handshake_hash().unwrap();
    let (mut tx, mut rx) =
        LaneCipher::for_peer(&hash, b"control", Direction::InitiatorToResponder).unwrap();
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AuthOk(_) => {}
        other => panic!("expected auth ok, got {other:?}"),
    }
    // auto_send then the initial control state.
    for _ in 0..2 {
        match recv_lane(&mut ws, &mut rx).await {
            ControlMessage::Config(_) => {}
            other => panic!("expected config, got {other:?}"),
        }
    }

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileList(FileList { path: None }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Error(error) => assert_eq!(error.code, "permission"),
        other => panic!("expected permission error, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&server.share);
}
