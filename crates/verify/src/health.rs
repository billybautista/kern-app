//! One-shot HTTP probe against `127.0.0.1`. Redirects are not followed.

use std::io;
use std::net::Ipv4Addr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Debug)]
pub(crate) enum ProbeError {
    Retry,
}

/// A health path is a single origin-relative path. It cannot leave loopback.
pub(crate) fn valid_health_path(path: &str) -> bool {
    if path.len() > 256 || !path.starts_with('/') || path.contains("://") {
        return false;
    }
    if path.split('/').any(|segment| segment == "..") {
        return false;
    }
    path.bytes().all(|byte| {
        byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'/' | b'-' | b'_' | b'.' | b'~' | b'?' | b'=' | b'&' | b'%'
            )
    })
}

pub(crate) async fn probe_status(
    port: u16,
    path: &str,
    timeout: Duration,
) -> Result<u16, ProbeError> {
    if !valid_health_path(path) {
        return Err(ProbeError::Retry);
    }
    let attempt = async {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .map_err(classify_connect)?;
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nUser-Agent: kern-verify\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|_| ProbeError::Retry)?;
        let mut buf = [0u8; 256];
        let mut filled = 0usize;
        while filled < buf.len() {
            let n = stream
                .read(&mut buf[filled..])
                .await
                .map_err(|_| ProbeError::Retry)?;
            if n == 0 {
                break;
            }
            filled += n;
            if buf[..filled].contains(&b'\n') {
                break;
            }
        }
        parse_status(&buf[..filled]).ok_or(ProbeError::Retry)
    };
    match tokio::time::timeout(timeout, attempt).await {
        Ok(result) => result,
        Err(_) => Err(ProbeError::Retry),
    }
}

fn classify_connect(err: io::Error) -> ProbeError {
    let _ = err;
    ProbeError::Retry
}

fn parse_status(buf: &[u8]) -> Option<u16> {
    let text = std::str::from_utf8(buf).ok()?;
    let line = text.lines().next()?.trim();
    let mut parts = line.split_whitespace();
    let version = parts.next()?;
    if !version.starts_with("HTTP/") {
        return None;
    }
    parts.next()?.parse().ok()
}

pub(crate) fn is_success(status: u16) -> bool {
    (200..300).contains(&status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_paths_stay_on_an_origin_relative_path() {
        assert!(valid_health_path("/health"));
        assert!(valid_health_path("/health?ready=1"));
        assert!(!valid_health_path("health"));
        assert!(!valid_health_path("/health\n"));
        assert!(!valid_health_path("http://127.0.0.1/health"));
        assert!(!valid_health_path("/../health"));
    }

    #[test]
    fn status_line_parser_reads_the_code_and_ignores_redirects_as_non_2xx() {
        assert_eq!(parse_status(b"HTTP/1.1 204 No Content\r\n"), Some(204));
        assert_eq!(
            parse_status(b"HTTP/1.0 503 Service Unavailable\r\n"),
            Some(503)
        );
        assert!(!is_success(503));
        assert!(is_success(200));
        assert_eq!(parse_status(b"not http"), None);
    }
}
