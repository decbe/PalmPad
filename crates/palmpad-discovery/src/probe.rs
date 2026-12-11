//! A deliberately small HTTP client for `GET /health`.
//!
//! The discovery crate must stay usable from the Android build, where pulling
//! a full HTTP stack would cost more than it is worth: the only request is a
//! fixed GET against an IP on the LAN. No TLS, no redirects, no chunked
//! encoding (the server always sets Content-Length via `Json`).

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthInfo {
    pub name: String,
    pub fp: String,
    pub pk: String,
    pub port: u16,
    pub protocol: u16,
}

/// Probe `/health` on one address. Returns the parsed identity and the
/// round-trip time, or `None` when the port is closed or the response is not a
/// PalmPad health document.
pub fn probe_health(host: Ipv4Addr, port: u16, timeout: Duration) -> Option<(HealthInfo, u32)> {
    let address = SocketAddr::from((host, port));
    let started = Instant::now();
    let mut stream = TcpStream::connect_timeout(&address, timeout).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    let request = format!(
        "GET /health HTTP/1.1\r\nHost: {host}:{port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;

    let mut response = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                response.extend_from_slice(&chunk[..read]);
                if response.len() > 8192 {
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                break;
            }
            Err(_) => return None,
        }
    }
    let rtt = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);

    let text = String::from_utf8_lossy(&response);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.lines().next()?;
    if !status.starts_with("HTTP/1.") || !status.contains(" 200") {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    if value.get("service").and_then(|item| item.as_str()) != Some("palmpad") {
        return None;
    }
    let fp = value.get("fp")?.as_str()?.to_ascii_uppercase();
    if fp.len() != 16 || !fp.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let pk = value.get("pk")?.as_str()?.to_owned();
    if !crate::txt::valid_public_key(&pk) {
        return None;
    }
    let name = value
        .get("name")
        .and_then(|item| item.as_str())
        .unwrap_or("PalmPad")
        .to_owned();
    let protocol = value
        .get("protocol")
        .and_then(|item| item.as_u64())
        .and_then(|value| u16::try_from(value).ok())
        .unwrap_or(0);
    let reported_port = value
        .get("port")
        .and_then(|item| item.as_u64())
        .and_then(|value| u16::try_from(value).ok())
        .unwrap_or(port);
    Some((
        HealthInfo {
            name,
            fp,
            pk,
            port: reported_port,
            protocol,
        },
        rtt,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn serve_once(body: &str) -> (u16, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let body = body.to_owned();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 512];
                let _ = stream.read(&mut buffer);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (port, handle)
    }

    #[test]
    fn parses_a_health_document() {
        let body = r#"{"status":"ok","service":"palmpad","protocol":3,"name":"Desk","fp":"0123456789abcdef","pk":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","port":12007}"#;
        let (port, handle) = serve_once(body);
        let (info, _) = probe_health(Ipv4Addr::LOCALHOST, port, Duration::from_secs(1))
            .expect("probe should succeed");
        assert_eq!(info.name, "Desk");
        assert_eq!(info.fp, "0123456789ABCDEF");
        assert_eq!(info.port, 12007);
        assert_eq!(info.protocol, 3);
        handle.join().expect("server thread");
    }

    #[test]
    fn rejects_a_non_palmpad_or_old_response() {
        let (port, handle) = serve_once(r#"{"status":"ok","protocol":3}"#);
        assert!(probe_health(Ipv4Addr::LOCALHOST, port, Duration::from_secs(1)).is_none());
        handle.join().expect("server thread");
    }

    #[test]
    fn a_closed_port_is_none() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        assert!(probe_health(Ipv4Addr::LOCALHOST, port, Duration::from_millis(100)).is_none());
    }
}
