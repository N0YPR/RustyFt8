// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The HTTP side of opening a WebSocket, shared by the network audio sources.
//!
//! Beyond the RFC 6455 upgrade this deals with two things that bite in practice: servers that
//! redirect to another host or path, and corporate proxies that intercept the request. An
//! intercepted connection otherwise surfaces as a baffling "handshake refused: 307", so the
//! error says what actually happened and names the proxy when it can.

use super::AudioError;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// Where a redirect points.
#[derive(Debug, PartialEq)]
pub(super) struct Redirect {
    pub host: String,
    pub port: u16,
    pub path: String,
}

/// The outcome of one handshake attempt.
#[derive(Debug)]
pub(super) enum Handshake {
    /// The upgrade succeeded; the socket is now a WebSocket.
    Upgraded,
    /// The server redirected us somewhere else.
    Redirected(Redirect),
}

/// How many redirects to follow before giving up.
pub(super) const MAX_REDIRECTS: usize = 5;

/// Send the upgrade request on `stream` and read the response.
pub(super) fn request(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    path: &str,
    extra: &[(&str, &str)],
) -> Result<Handshake, AudioError> {
    let extra: String = extra.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    let req = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: {host}:{port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n{extra}\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| AudioError::Open(e.to_string()))?;

    let head = read_headers(stream)?;
    classify(&head, host, port)
}

/// Read response headers up to the blank line, tolerating read timeouts on a slow link.
fn read_headers(stream: &mut TcpStream) -> Result<String, AudioError> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    let deadline = Instant::now() + Duration::from_secs(20);
    while !head.ends_with(b"\r\n\r\n") {
        if Instant::now() > deadline {
            return Err(AudioError::Open("timed out waiting for the HTTP upgrade".into()));
        }
        match stream.read(&mut byte) {
            Ok(0) => return Err(AudioError::Open("connection closed during handshake".into())),
            Ok(_) => head.push(byte[0]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue
            }
            Err(e) => return Err(AudioError::Open(e.to_string())),
        }
        if head.len() > 16384 {
            return Err(AudioError::Open("handshake response too long".into()));
        }
    }
    Ok(String::from_utf8_lossy(&head).to_string())
}

/// Turn a response into an outcome, or an error that explains itself.
pub(super) fn classify(head: &str, host: &str, port: u16) -> Result<Handshake, AudioError> {
    let status_line = head.lines().next().unwrap_or("").trim().to_string();
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);

    if code == 101 {
        return Ok(Handshake::Upgraded);
    }

    // A proxy in the way is the most common cause of a non-101 reply on these ports, and the
    // least obvious from the status code alone.
    if let Some(proxy) = intercepting_proxy(head) {
        let reason = blocked_reason(head)
            .map(|r| format!(" ({r})"))
            .unwrap_or_default();
        return Err(AudioError::Open(format!(
            "the connection to {host}:{port} was intercepted by {proxy}{reason}. \
             This is a network policy on your side, not a problem with the receiver - \
             many are on dynamic-DNS names that corporate filters block. Try another network."
        )));
    }

    if matches!(code, 301 | 302 | 303 | 307 | 308) {
        match location(head).and_then(|l| parse_location(&l, host, port)) {
            Some(r) => return Ok(Handshake::Redirected(r)),
            None => {
                return Err(AudioError::Open(format!(
                    "{host}:{port} redirected ({status_line}) but gave no usable Location"
                )))
            }
        }
    }

    Err(AudioError::Open(format!(
        "{host}:{port} refused the WebSocket upgrade: {status_line}"
    )))
}

/// The name of an intercepting proxy, if the response looks like one.
fn intercepting_proxy(head: &str) -> Option<String> {
    let lower = head.to_ascii_lowercase();
    for line in head.lines() {
        let l = line.to_ascii_lowercase();
        if let Some(v) = l.strip_prefix("server:") {
            let v = v.trim();
            // A real receiver answers 101; any server header on a failure is suspect, but
            // only name it when it is a known filtering product.
            for known in ["zscaler", "squid", "bluecoat", "forcepoint", "mcafee", "fortigate", "websense"] {
                if v.contains(known) {
                    return Some(line.trim_start_matches("Server:").trim().to_string());
                }
            }
        }
    }
    // Some proxies do not set Server but redirect to their own block page.
    for marker in ["qs-error.html", "block.html", "blockpage", "url_filtering", "category_denied"] {
        if lower.contains(marker) {
            return Some("a filtering proxy".to_string());
        }
    }
    None
}

/// A human-readable reason out of a proxy block page URL, if it states one.
fn blocked_reason(head: &str) -> Option<String> {
    let loc = location(head)?;
    let reason = loc
        .split(['?', '&'])
        .find_map(|p| p.strip_prefix("reason="))?
        .replace('+', " ");
    let decoded: String = percent_decode(&reason);
    Some(decoded.trim().to_string()).filter(|s| !s.is_empty())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v as char);
                i += 3;
                continue;
            }
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

fn location(head: &str) -> Option<String> {
    head.lines()
        .find(|l| l.to_ascii_lowercase().starts_with("location:"))
        .map(|l| l[9..].trim().to_string())
}

/// Resolve a `Location` value against the current host, returning where to go next.
pub(super) fn parse_location(loc: &str, host: &str, port: u16) -> Option<Redirect> {
    if loc.is_empty() {
        return None;
    }
    // Relative: same host and port.
    if loc.starts_with('/') {
        return Some(Redirect { host: host.to_string(), port, path: loc.to_string() });
    }
    let (scheme, rest) = loc.split_once("://")?;
    let default_port = match scheme.to_ascii_lowercase().as_str() {
        "https" | "wss" => 443,
        _ => 80,
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (h, p) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().unwrap_or(default_port)),
        None => (authority, default_port),
    };
    Some(Redirect { host: h.to_string(), port: p, path: path.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(head: &str) -> String {
        match classify(head, "rx.example", 8073) {
            Err(e) => e.to_string(),
            Ok(o) => panic!("expected an error, got {o:?}"),
        }
    }

    #[test]
    fn accepts_an_upgrade() {
        let head = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n";
        assert!(matches!(classify(head, "h", 1).unwrap(), Handshake::Upgraded));
    }

    #[test]
    fn follows_absolute_and_relative_redirects() {
        let head = "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://other.example:9000/ws/\r\n\r\n";
        match classify(head, "rx.example", 8073).unwrap() {
            Handshake::Redirected(r) => {
                assert_eq!(r, Redirect { host: "other.example".into(), port: 9000, path: "/ws/".into() })
            }
            o => panic!("{o:?}"),
        }
        let head = "HTTP/1.1 302 Found\r\nLocation: /elsewhere/ws/\r\n\r\n";
        match classify(head, "rx.example", 8073).unwrap() {
            Handshake::Redirected(r) => {
                assert_eq!(r, Redirect { host: "rx.example".into(), port: 8073, path: "/elsewhere/ws/".into() })
            }
            o => panic!("{o:?}"),
        }
        // A scheme with no explicit port uses the scheme's default.
        let r = parse_location("https://x.example/ws/", "h", 1).unwrap();
        assert_eq!((r.host.as_str(), r.port), ("x.example", 443));
    }

    /// A real corporate-proxy response of the kind that made this worth doing (the block-page
    /// host anonymised): it must explain itself rather than report a bare "307".
    #[test]
    fn explains_proxy_interception() {
        let head = "HTTP/1.0 307 Moved Temporarily\r\n\
                    Server: Zscaler/6.2\r\n\
                    Content-Length: 0\r\n\
                    Location: https://proxy.example.com/pdf/qs-error.html?url=http%3a%2f%2frx%2eexample%2eorg%3a8073%2fws%2f&reason=Not+allowed+to+browse+Dynamic+DNS+Host+category&action=deny&kind=url_filtering\r\n\r\n";
        let msg = err(head);
        assert!(msg.contains("intercepted by Zscaler"), "{msg}");
        assert!(msg.contains("Dynamic DNS Host"), "the stated reason should be quoted: {msg}");
        assert!(msg.contains("network policy on your side"), "{msg}");
        assert!(!msg.contains("handshake refused"), "the old cryptic wording should be gone");
    }

    /// A proxy that blocks without naming itself is still recognised by its block page.
    #[test]
    fn recognises_an_unnamed_block_page() {
        let head = "HTTP/1.1 302 Found\r\nLocation: http://proxy.local/blockpage?cat=denied\r\n\r\n";
        assert!(err(head).contains("intercepted by a filtering proxy"));
    }

    #[test]
    fn reports_an_ordinary_refusal_plainly() {
        let head = "HTTP/1.1 404 Not Found\r\nServer: nginx\r\n\r\n";
        let msg = err(head);
        assert!(msg.contains("refused the WebSocket upgrade"), "{msg}");
        assert!(msg.contains("404"), "{msg}");
    }
}
