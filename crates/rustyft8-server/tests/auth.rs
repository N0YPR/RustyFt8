// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Logging in to the web UI, over HTTP as a browser does: choosing the password on a new
//! server, logging in and out, the websocket refused without a session or from another site,
//! changing the password (which ends other sessions), and guessing slowed down.
#![cfg(feature = "web")]

use rustyft8_server::web::{Access, WebServer};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};

struct Reply {
    status: u16,
    cookie: Option<String>,
    body: serde_json::Value,
}

/// One HTTP/1.1 request; `cookie` is sent as the session cookie.
fn http(addr: SocketAddr, method: &str, path: &str, body: &str, cookie: Option<&str>) -> Reply {
    let mut s = TcpStream::connect(addr).unwrap();
    let cookie = cookie.map(|c| format!("Cookie: rustyft8_session={c}\r\n")).unwrap_or_default();
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{cookie}Connection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut text = String::new();
    s.read_to_string(&mut text).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    let cookie = head
        .lines()
        .find_map(|l| l.strip_prefix("set-cookie: ").or_else(|| l.strip_prefix("Set-Cookie: ")))
        .map(|c| c.split(';').next().unwrap().trim_start_matches("rustyft8_session=").to_string());
    Reply { status, cookie, body: serde_json::from_str(body).unwrap_or(serde_json::Value::Null) }
}

/// A websocket handshake: the status it is answered with.
fn ws_status(addr: SocketAddr, cookie: Option<&str>, origin: Option<&str>) -> u16 {
    let mut s = TcpStream::connect(addr).unwrap();
    let cookie = cookie.map(|c| format!("Cookie: rustyft8_session={c}\r\n")).unwrap_or_default();
    let origin = origin.map(|o| format!("Origin: {o}\r\n")).unwrap_or_default();
    write!(
        s,
        "GET /ws HTTP/1.1\r\nHost: {addr}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{cookie}{origin}\r\n"
    )
    .unwrap();
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).unwrap();
    String::from_utf8_lossy(&buf[..n]).split(' ').nth(1).unwrap().parse().unwrap()
}

/// Each (hash, secret) the server asked to keep.
type Kept = Arc<Mutex<Vec<(String, String)>>>;

/// A server with login, its password kept in `kept`.
fn server() -> (WebServer, Kept) {
    let web = WebServer::start("127.0.0.1:0").unwrap();
    let kept: Kept = Arc::default();
    let k = kept.clone();
    web.set_access(Access {
        hash: String::new(),
        secret: String::new(),
        keep: Box::new(move |h, s| {
            k.lock().unwrap().push((h.into(), s.into()));
            Ok(())
        }),
    });
    (web, kept)
}

#[test]
fn a_new_server_lets_the_first_browser_choose_the_password() {
    let (web, kept) = server();
    let a = web.local_addr();
    assert_eq!(http(a, "GET", "/auth", "", None).body["state"], "setup");
    assert_eq!(ws_status(a, None, None), 401, "no websocket before a password exists");
    let r = http(a, "POST", "/auth/setup", r#"{"password":"short"}"#, None);
    assert_eq!(r.status, 400);
    assert!(r.body["error"].as_str().unwrap().contains("8 characters"));

    let r = http(a, "POST", "/auth/setup", r#"{"password":"correct horse"}"#, None);
    assert_eq!(r.status, 200);
    let session = r.cookie.expect("logged in");
    let (hash, secret) = kept.lock().unwrap()[0].clone();
    assert!(hash.starts_with("$argon2id$") && !hash.contains("correct horse"), "kept hashed: {hash}");
    assert_eq!(secret.len(), 64);
    assert_eq!(http(a, "GET", "/auth", "", Some(&session)).body["state"], "ok");
    assert_eq!(ws_status(a, Some(&session), None), 101);
    // Only once.
    assert_eq!(http(a, "POST", "/auth/setup", r#"{"password":"another one"}"#, None).status, 409);
    assert_eq!(http(a, "GET", "/auth", "", None).body["state"], "login");
}

#[test]
fn logging_in_and_out_and_the_websocket() {
    let (web, _) = server();
    let a = web.local_addr();
    http(a, "POST", "/auth/setup", r#"{"password":"correct horse"}"#, None);
    let r = http(a, "POST", "/auth/login", r#"{"password":"wrong horse"}"#, None);
    assert_eq!((r.status, r.cookie.is_none()), (401, true));
    let r = http(a, "POST", "/auth/login", r#"{"password":"correct horse"}"#, None);
    assert_eq!(r.status, 200);
    let session = r.cookie.unwrap();
    assert_eq!(ws_status(a, Some(&session), None), 101);
    assert_eq!(ws_status(a, Some("123.abcd"), None), 401, "a forged session");
    assert_eq!(ws_status(a, None, None), 401);
    // The page this server serves may connect; a page from elsewhere may not, session or not.
    assert_eq!(ws_status(a, Some(&session), Some(&format!("http://{a}"))), 101);
    assert_eq!(ws_status(a, Some(&session), Some("http://evil.example.com")), 403);
    // Logging out clears the cookie.
    let r = http(a, "POST", "/auth/logout", "", Some(&session));
    assert_eq!((r.status, r.cookie.as_deref()), (200, Some("")));
}

#[test]
fn changing_the_password_ends_the_other_sessions() {
    let (web, kept) = server();
    let a = web.local_addr();
    let first = http(a, "POST", "/auth/setup", r#"{"password":"correct horse"}"#, None).cookie.unwrap();
    let phone = http(a, "POST", "/auth/login", r#"{"password":"correct horse"}"#, None).cookie.unwrap();
    assert_eq!(http(a, "POST", "/auth/password", r#"{"current":"correct horse","password":"battery staple"}"#, None).status, 401, "needs a session");
    let r = http(a, "POST", "/auth/password", r#"{"current":"wrong","password":"battery staple"}"#, Some(&first));
    assert_eq!(r.status, 403);
    let r = http(a, "POST", "/auth/password", r#"{"current":"correct horse","password":"battery staple"}"#, Some(&first));
    assert_eq!(r.status, 200);
    let renewed = r.cookie.unwrap();
    {
        let k = kept.lock().unwrap();
        assert_eq!(k.len(), 2, "kept again");
        assert_ne!(k[0].1, k[1].1, "with a new secret");
    }
    assert_eq!(ws_status(a, Some(&phone), None), 401, "the other browser must log in again");
    assert_eq!(ws_status(a, Some(&first), None), 401, "so must this one's old session");
    assert_eq!(ws_status(a, Some(&renewed), None), 101, "but it was given a new one");
    assert_eq!(http(a, "POST", "/auth/login", r#"{"password":"correct horse"}"#, None).status, 401);
    assert_eq!(http(a, "POST", "/auth/login", r#"{"password":"battery staple"}"#, None).status, 200);
}

#[test]
fn guessing_is_held_off() {
    let (web, _) = server();
    let a = web.local_addr();
    http(a, "POST", "/auth/setup", r#"{"password":"correct horse"}"#, None);
    for _ in 0..5 {
        assert_eq!(http(a, "POST", "/auth/login", r#"{"password":"guess"}"#, None).status, 401);
    }
    let r = http(a, "POST", "/auth/login", r#"{"password":"correct horse"}"#, None);
    assert_eq!(r.status, 429, "even the right password waits");
    assert!(r.body["error"].as_str().unwrap().contains("try again"), "{}", r.body);
    assert!(r.cookie.is_none());
}

#[test]
fn a_server_without_login_is_open() {
    let web = WebServer::start("127.0.0.1:0").unwrap();
    assert_eq!(http(web.local_addr(), "GET", "/auth", "", None).body["state"], "open");
    assert_eq!(ws_status(web.local_addr(), None, None), 101);
}
