//! Listening-port selection.
//!
//! The documented behaviour is "12000, falling back to the next free port in
//! 12000–12099". Discovery is what makes the fallback acceptable: the QR still
//! carries the real port, mDNS SRV carries the real port, and the UDP beacon
//! carries the real port, so a phone never has to know the range.

use std::io;
use std::net::IpAddr;

use tokio::net::TcpListener;

pub const DEFAULT_PORT: u16 = 12000;
pub const LAST_PORT: u16 = 12099;

/// Bind an explicit port when the operator asked for one (strict: a busy port
/// is an error), otherwise walk the default range and finally an ephemeral
/// port so a server is never unavailable just because 12100 processes are
/// running.
pub async fn bind_with_fallback(
    ip: IpAddr,
    preferred: Option<u16>,
) -> io::Result<(TcpListener, u16)> {
    match preferred {
        Some(port) => bind_exact(ip, port).await,
        None => bind_in_range(ip, DEFAULT_PORT, LAST_PORT).await,
    }
}

async fn bind_exact(ip: IpAddr, port: u16) -> io::Result<(TcpListener, u16)> {
    let listener = TcpListener::bind((ip, port)).await?;
    let bound = listener.local_addr()?.port();
    Ok((listener, bound))
}

/// Try every port in `start..=end`, then `:0`. Public so tests can use a
/// narrow range instead of relying on the real 12000 range being free.
pub async fn bind_in_range(ip: IpAddr, start: u16, end: u16) -> io::Result<(TcpListener, u16)> {
    for port in start..=end {
        match TcpListener::bind((ip, port)).await {
            Ok(listener) => {
                let bound = listener.local_addr()?.port();
                return Ok((listener, bound));
            }
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => continue,
            Err(error) => return Err(error),
        }
    }
    bind_exact(ip, 0).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[tokio::test]
    async fn explicit_port_is_taken_or_reported() {
        let (listener, port) = bind_with_fallback(IpAddr::V4(Ipv4Addr::LOCALHOST), Some(0))
            .await
            .expect("bind ephemeral");
        assert_ne!(port, 0);
        drop(listener);

        let occupied = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("occupy");
        let busy = occupied.local_addr().expect("addr").port();
        let error = bind_with_fallback(IpAddr::V4(Ipv4Addr::LOCALHOST), Some(busy))
            .await
            .expect_err("explicit busy port must fail");
        assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);
    }

    #[tokio::test]
    async fn range_skips_a_busy_port() {
        let occupied = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("occupy");
        let busy = occupied.local_addr().expect("addr").port();
        let (listener, port) = bind_in_range(IpAddr::V4(Ipv4Addr::LOCALHOST), busy, busy + 8)
            .await
            .expect("bind in range");
        assert_ne!(port, busy);
        assert!((busy..=busy + 8).contains(&port), "{busy} -> {port}");
        drop(listener);
    }

    #[tokio::test]
    async fn exhausted_range_falls_back_to_an_ephemeral_port() {
        let occupied = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("occupy");
        let busy = occupied.local_addr().expect("addr").port();
        let (listener, port) = bind_in_range(IpAddr::V4(Ipv4Addr::LOCALHOST), busy, busy)
            .await
            .expect("bind fallback");
        assert_ne!(port, busy);
        drop(listener);
    }
}
