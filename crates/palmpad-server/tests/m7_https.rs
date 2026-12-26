//! LAN HTTPS listener: rustls client verification against the local CA,
//! `/health` and CA downloads over TLS, loopback `ConnectInfo` over TLS, and a
//! WebSocket upgrade on `wss://…/ws/control` speaking the same protocol.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, ClientRole, ControlMessage, Hello, PROTOCOL_VERSION,
};
use palmpad_input::UnsupportedBackend;
use palmpad_server::pairing::AutoApprover;
use palmpad_server::tls;
use palmpad_server::{app, AppState, MemoryDeviceStore, RecordingTextSink};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::Message;

fn temp_dir(tag: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "palmpad-https-{tag}-{}-{}-{seq}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn client_config(ca_der: &[u8]) -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(ca_der.to_vec()))
        .expect("load test CA");
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

async fn connect_tls(
    port: u16,
    config: Arc<ClientConfig>,
    server_name: &str,
) -> Result<TlsStream<TcpStream>, std::io::Error> {
    let tcp = TcpStream::connect(("127.0.0.1", port)).await?;
    let connector = TlsConnector::from(config);
    let name = ServerName::try_from(server_name.to_owned())
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    connector.connect(name, tcp).await
}

async fn http_get(port: u16, config: Arc<ClientConfig>, path: &str) -> String {
    let mut stream = connect_tls(port, config, "127.0.0.1")
        .await
        .expect("tls handshake with IP SAN");
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buffer = Vec::new();
    let _ = stream.read_to_end(&mut buffer).await;
    String::from_utf8_lossy(&buffer).into_owned()
}

#[tokio::test]
async fn https_listener_serves_health_ca_and_wss_control() {
    let root = temp_dir("listener");
    let tls_dir = root.join("tls");
    let hosts = vec!["localhost".to_string(), "127.0.0.1".to_string()];
    let material = tls::ensure_tls(&tls_dir, &hosts).expect("tls material");

    let http_listener = TcpListener::bind((IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .await
        .unwrap();
    let http_port = http_listener.local_addr().unwrap().port();
    let tls_listener = TcpListener::bind((IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .await
        .unwrap();
    let tls_port = tls_listener.local_addr().unwrap().port();

    let state = AppState::with_identity(
        "127.0.0.1",
        http_port,
        palmpad_crypto::Identity::generate().unwrap(),
        Arc::new(MemoryDeviceStore::new()),
        Arc::new(UnsupportedBackend),
        Arc::new(RecordingTextSink::new()),
        Arc::new(AutoApprover),
    );
    state.configure_tls_ca(material.ca.clone());
    state.set_tls_port(tls_port);

    let router = app(state.clone());
    let http_router = router.clone();
    let http_task = tokio::spawn(async move {
        axum::serve(
            http_listener,
            http_router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let config = material.server_config.clone();
    let tls_task = tokio::spawn(async move {
        tls::serve_tls(tls_listener, config, router).await.unwrap();
    });

    let client = client_config(&material.ca.der);

    // rustls validates the chain against the CA and the IP SAN for 127.0.0.1.
    let health = http_get(tls_port, client.clone(), "/health").await;
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");
    assert!(health.contains("\"status\":\"ok\""), "{health}");
    assert!(
        health.contains(&format!("\"tls_port\":{tls_port}")),
        "{health}"
    );

    // ConnectInfo<SocketAddr> must still work over the TLS listener.
    let devices = http_get(tls_port, client.clone(), "/devices").await;
    assert!(devices.starts_with("HTTP/1.1 200"), "{devices}");
    assert!(devices.contains("\"devices\":[]"), "{devices}");

    // The iOS profile and DER certificate are downloadable over HTTPS too.
    let profile = http_get(tls_port, client.clone(), "/palm-pad-ca.mobileconfig").await;
    assert!(profile.starts_with("HTTP/1.1 200"), "{profile}");
    assert!(
        profile.contains("application/x-apple-aspen-config"),
        "{profile}"
    );
    assert!(profile.contains("com.apple.security.root"), "{profile}");

    let cert = http_get(tls_port, client.clone(), "/palm-pad-ca.crt").await;
    assert!(cert.starts_with("HTTP/1.1 200"), "{cert}");
    assert!(cert.contains("application/x-x509-ca-cert"), "{cert}");

    // The HTTP listener stays up and shares the same router/CA endpoints.
    let mut plain = TcpStream::connect(("127.0.0.1", http_port)).await.unwrap();
    plain
        .write_all(
            format!(
                "GET /palm-pad-ca.crt HTTP/1.1\r\nHost: 127.0.0.1:{http_port}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut plain_buffer = Vec::new();
    let _ = plain.read_to_end(&mut plain_buffer).await;
    let plain_text = String::from_utf8_lossy(&plain_buffer);
    assert!(plain_text.starts_with("HTTP/1.1 200"), "{plain_text}");
    assert!(
        plain_text.contains("application/x-x509-ca-cert"),
        "{plain_text}"
    );

    // A name outside the SAN must fail verification, proving SAN checking is
    // actually enforced by the client.
    let rejected = connect_tls(tls_port, client.clone(), "wrong.example").await;
    assert!(
        rejected.is_err(),
        "certificate SAN mismatch must be rejected"
    );

    // WebSocket upgrade on TLS speaks the same binary control protocol.
    let tls_stream = connect_tls(tls_port, client.clone(), "127.0.0.1")
        .await
        .expect("tls for wss");
    let (mut ws, response) = tokio_tungstenite::client_async(
        format!("wss://127.0.0.1:{tls_port}/ws/control"),
        tls_stream,
    )
    .await
    .expect("wss upgrade");
    assert_eq!(response.status(), 101);

    let hello = ControlMessage::Hello(Hello {
        protocol: PROTOCOL_VERSION,
        device_id: None,
        device_name: Some("TLS Test Phone".into()),
        role: ClientRole::Phone,
        capabilities: vec!["text".into(), "asr".into()],
    });
    ws.send(Message::Binary(encode_control(&hello).unwrap().into()))
        .await
        .unwrap();
    let reply = ws.next().await.unwrap().unwrap();
    let reply_bytes = match reply {
        Message::Binary(bytes) => bytes,
        other => panic!("expected binary frame, got {other:?}"),
    };
    let decoded = decode_control(&reply_bytes).unwrap();
    let ControlMessage::Hello(server_hello) = decoded else {
        panic!("expected server hello");
    };
    assert_eq!(server_hello.protocol, PROTOCOL_VERSION);
    assert_eq!(server_hello.role, ClientRole::Desktop);
    let _ = ws.close(None).await;

    http_task.abort();
    tls_task.abort();
    let _ = std::fs::remove_dir_all(&root);
}
