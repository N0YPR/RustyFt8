// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The web interface: a page for a phone's browser and the websocket it talks over.
//!
//! **Experimental.** [`WebServer::start`] runs an HTTP server on its own thread (with its own
//! small Tokio runtime, so the rest of the server can stay plain threads), serving:
//!
//! * `GET /ws` - the websocket.
//! * everything else - the browser UI from `web/` at the repository root, built by Vite and
//!   embedded in the binary by `build.rs`. If it was not built, `/` explains how.
//!
//! # The websocket protocol
//!
//! Text frames carry JSON objects with a `"type"` field; binary frames start with a message
//! type byte.
//!
//! Server to client:
//!
//! * `hello` (text), sent first: `{"type":"hello","protocol":1}`.
//! * `freqs` (text), the RX and TX audio frequencies in Hz: `{"type":"freqs","rx":1500,"tx":1500}`.
//!   Sent after `hello` and to every client whenever either changes, whoever changed it, so
//!   every phone and the decoder agree.
//! * waterfall row (binary, type 1), one per row; layout in [`WaterfallRow::encode`].
//! * `decodes` (text), one per decoder pass that found something new:
//!
//!   ```json
//!   {"type":"decodes","mode":"FT8","slot":1766448030.0,"stage":"early",
//!    "decodes":[{"snr":-12,"dt":0.3,"freq":1234.0,"msg":"CQ K1ABC FN42","ap":0}]}
//!   ```
//!
//!   `slot` is the UTC start of the slot (Unix seconds). `stage` is `early` (~11.8 s into
//!   the slot), `final` (~14.4 s; only decodes not already sent) or `rescue`. `freq` is tone 0
//!   in Hz, and `ap` is the a-priori type, 0 for a plain decode (9 marks a rescue decode).
//!
//! Client to server:
//!
//! * `set_freq` (text): `{"type":"set_freq","rx":1234}`, `{"type":"set_freq","tx":1234}` or
//!   both. Values are rounded to whole Hz and clamped to 0..=5000. Answered by `freqs`.
//!
//! Anything else from the client is ignored.
//!
//! Everything is broadcast: a client that falls behind (a phone on a poor link) skips
//! waterfall rows rather than slowing the audio thread or the other clients. Decodes are not
//! lost that way: the server keeps the last [`HISTORY_SECS`] of `decodes` messages, replays
//! them to every client that connects, and replays them again to a client that fell behind.
//! A client should therefore ignore a decode it already has (same slot, frequency and text).

use crate::waterfall::WaterfallRow;
use axum::{
    body::Bytes,
    extract::{
        ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{header, StatusCode, Uri},
    response::{Html, IntoResponse, Response},
    routing::get,
    Router,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast::{self, error::RecvError};

/// The built UI: `web/dist`, embedded by `build.rs`.
mod ui {
    include!(concat!(env!("OUT_DIR"), "/ui_assets.rs"));
}

/// Served at `/` when the binary was built without the UI.
const NOT_BUILT: &str = "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width'>\
<title>RustyFT8</title><body style='font:16px system-ui;background:#0b0f14;color:#d6dde6;padding:2em'>\
<h1>RustyFT8</h1><p>The server is running, but this binary was built without the web UI \
(npm was not available). Install Node.js and rebuild, or run <code>npm ci &amp;&amp; npm run build</code> \
in <code>web/</code> and then <code>cargo build</code>.</p><p>The websocket is at <code>/ws</code>.</p>";

/// Version of the websocket protocol, sent in the `hello` message.
pub const PROTOCOL_VERSION: u32 = 1;

/// How many messages are queued per client before a slow one starts skipping (about 10 s of
/// waterfall).
const QUEUE_LEN: usize = 64;

/// How far back the decode history replayed to new clients reaches, seconds.
pub const HISTORY_SECS: f64 = 300.0;

/// One decoded message, as sent to the UI.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WebDecode {
    pub snr: i32,
    pub dt: f32,
    pub freq: f32,
    #[serde(rename = "msg")]
    pub message: String,
    pub ap: u8,
}

/// Which decoder pass produced a batch of decodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DecodeStage {
    Early,
    Final,
    Rescue,
}

#[derive(Serialize)]
struct DecodesMsg<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    mode: &'a str,
    slot: f64,
    stage: DecodeStage,
    decodes: &'a [WebDecode],
}

/// The RX and TX audio frequencies, Hz.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Freqs {
    pub rx: u32,
    pub tx: u32,
}

impl Default for Freqs {
    fn default() -> Self {
        Freqs { rx: 1500, tx: 1500 }
    }
}

/// Highest RX or TX frequency accepted from a client, Hz.
pub const MAX_FREQ: u32 = 5000;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientMsg {
    SetFreq { rx: Option<f64>, tx: Option<f64> },
}

/// Shared between the audio side and the connection handlers.
struct Shared {
    tx: broadcast::Sender<Message>,
    /// Everything a new client must be brought up to date with. Locked while sending so that
    /// a client subscribing at the same moment sees each message exactly once.
    state: Mutex<Catchup>,
}

struct Catchup {
    /// Recent `decodes` messages with their slot times, oldest first.
    history: VecDeque<(f64, Utf8Bytes)>,
    freqs: Freqs,
}

fn freqs_msg(f: Freqs) -> Utf8Bytes {
    Utf8Bytes::from(format!(r#"{{"type":"freqs","rx":{},"tx":{}}}"#, f.rx, f.tx))
}

impl Shared {
    /// Apply a change to the frequencies and tell every client. Returns the new values.
    fn set_freqs(&self, rx: Option<f64>, tx: Option<f64>) -> Freqs {
        let clamp = |v: f64| if v.is_finite() { v.round().clamp(0.0, MAX_FREQ as f64) as u32 } else { 0 };
        let mut st = self.state.lock().unwrap();
        let mut f = st.freqs;
        if let Some(v) = rx.filter(|v| v.is_finite()) {
            f.rx = clamp(v);
        }
        if let Some(v) = tx.filter(|v| v.is_finite()) {
            f.tx = clamp(v);
        }
        st.freqs = f;
        let _ = self.tx.send(Message::Text(freqs_msg(f)));
        f
    }
}

/// A running web server. Cheap to clone (all clones talk to the same server), so the audio
/// thread and the decoder thread can each hold one. Dropping it does not stop the server; it
/// runs until the process exits.
#[derive(Clone)]
pub struct WebServer {
    shared: Arc<Shared>,
    addr: SocketAddr,
}

impl WebServer {
    /// Bind to `addr` (e.g. `"0.0.0.0:8080"` to be reachable from a phone on the LAN, or
    /// `"127.0.0.1:0"` for any free local port) and start serving.
    pub fn start(addr: impl ToSocketAddrs) -> std::io::Result<WebServer> {
        let listener = std::net::TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let (tx, _) = broadcast::channel(QUEUE_LEN);
        let state = Catchup { history: VecDeque::new(), freqs: Freqs::default() };
        let shared = Arc::new(Shared { tx, state: Mutex::new(state) });

        let app = Router::new()
            .route("/ws", get(upgrade))
            .fallback(get(asset))
            .with_state(shared.clone());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rustyft8-web")
            .enable_all()
            .build()?;
        std::thread::Builder::new().name("rustyft8-web".into()).spawn(move || {
            rt.block_on(async move {
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(l) => l,
                    Err(e) => return eprintln!("web server: {e}"),
                };
                if let Err(e) = axum::serve(listener, app).await {
                    eprintln!("web server stopped: {e}");
                }
            })
        })?;
        Ok(WebServer { shared, addr })
    }

    /// The address actually bound (useful after binding port 0).
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Number of connected websocket clients.
    pub fn clients(&self) -> usize {
        self.shared.tx.receiver_count()
    }

    /// Send a waterfall row to every connected client. Never blocks.
    pub fn send_row(&self, row: &WaterfallRow) {
        if self.shared.tx.receiver_count() > 0 {
            // Only fails when there are no receivers, which is fine.
            let _ = self.shared.tx.send(Message::Binary(Bytes::from(row.encode())));
        }
    }

    /// Send a batch of decodes from one decoder pass to every client, and remember it for
    /// clients that connect later. `mode` is `"FT8"` or `"FT4"`; `slot` is the slot's UTC
    /// start in Unix seconds. An empty batch is not sent.
    pub fn send_decodes(&self, mode: &str, slot: f64, stage: DecodeStage, decodes: &[WebDecode]) {
        if decodes.is_empty() {
            return;
        }
        let msg = DecodesMsg { kind: "decodes", mode, slot, stage, decodes };
        let text = Utf8Bytes::from(serde_json::to_string(&msg).expect("decodes serialise"));
        let mut st = self.shared.state.lock().unwrap();
        while st.history.front().is_some_and(|(t, _)| *t < slot - HISTORY_SECS) {
            st.history.pop_front();
        }
        st.history.push_back((slot, text.clone()));
        let _ = self.shared.tx.send(Message::Text(text));
    }

    /// The current RX and TX frequencies, as last set by a client or [`set_freqs`](Self::set_freqs).
    pub fn freqs(&self) -> Freqs {
        self.shared.state.lock().unwrap().freqs
    }

    /// Set either or both frequencies from the server side and tell every client.
    pub fn set_freqs(&self, rx: Option<u32>, tx: Option<u32>) -> Freqs {
        self.shared.set_freqs(rx.map(f64::from), tx.map(f64::from))
    }
}

/// Whether this binary carries the built UI.
pub fn ui_embedded() -> bool {
    ui::ASSETS.iter().any(|(p, _)| *p == "index.html")
}

/// A file of the embedded UI. Vite puts a content hash in every asset name under `assets/`,
/// so those can be cached for good; everything else is revalidated.
async fn asset(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let Some((_, body)) = ui::ASSETS.iter().find(|(p, _)| *p == path) else {
        if path == "index.html" {
            return ([(header::CACHE_CONTROL, "no-cache")], Html(NOT_BUILT)).into_response();
        }
        return StatusCode::NOT_FOUND.into_response();
    };
    let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    ([(header::CONTENT_TYPE, content_type(path)), (header::CACHE_CONTROL, cache)], *body).into_response()
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn upgrade(ws: WebSocketUpgrade, State(shared): State<Arc<Shared>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| client(socket, shared))
}

/// Subscribe and take what a client needs to catch up (the frequencies, then the decode
/// history) in one step, so nothing is missed or doubled.
fn subscribe(shared: &Shared) -> (broadcast::Receiver<Message>, Vec<Utf8Bytes>) {
    let st = shared.state.lock().unwrap();
    let mut backlog = vec![freqs_msg(st.freqs)];
    backlog.extend(st.history.iter().map(|(_, m)| m.clone()));
    (shared.tx.subscribe(), backlog)
}

async fn client(mut socket: WebSocket, shared: Arc<Shared>) {
    let hello = format!(r#"{{"type":"hello","protocol":{PROTOCOL_VERSION}}}"#);
    if socket.send(Message::Text(hello.into())).await.is_err() {
        return;
    }
    let (mut rx, backlog) = subscribe(&shared);
    for m in backlog {
        if socket.send(Message::Text(m)).await.is_err() {
            return;
        }
    }
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(m) => {
                    if socket.send(m).await.is_err() {
                        break;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    // Rows are gone for good, but decodes may have been among what was
                    // skipped: resend the history and let the client drop duplicates.
                    let (fresh, backlog) = subscribe(&shared);
                    rx = fresh;
                    for m in backlog {
                        if socket.send(Message::Text(m)).await.is_err() {
                            return;
                        }
                    }
                }
                Err(RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                Some(Ok(Message::Text(t))) => match serde_json::from_str::<ClientMsg>(t.as_str()) {
                    Ok(ClientMsg::SetFreq { rx, tx }) => {
                        shared.set_freqs(rx, tx);
                    }
                    Err(_) => {} // unknown or malformed: ignored, so old servers tolerate new clients
                },
                Some(Ok(_)) => {}
            },
        }
    }
}
