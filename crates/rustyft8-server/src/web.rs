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
//! * `tx_enable` (text): `{"type":"tx_enable","on":false,"available":true}`: the Enable TX
//!   switch. `available` is false when this server cannot transmit (no callsign or transmit
//!   audio configured). Sent after `hello`, on every change, and in reply to `get_tx_enable`.
//! * `qso` (text): the QSO state - own call and grid, `progress` (`calling`, `replying`,
//!   `report`, `roger_report`, `rogers`, `signoff`), `partner`, `calling_cq`, `messages`
//!   (Tx1..Tx6), `tx_number` (the one queued), `parity` (`even`/`odd`) and `raw` (a queued raw
//!   message, else null). Sent after `hello` and whenever it changes. See [`QsoState`].
//! * `tx` (text): a transmission's progress, `event` being `keyed`, `started`, `finished`,
//!   `halted` or `failed`, with `slot`, `msg`, `freq`, and `late` (s) or `error`.
//! * `logged` (text): a completed QSO: `call`, `grid`, `rpt_sent`, `rpt_rcvd`, `freq`,
//!   `my_grid`, `start`, `end`.
//! * `error` (text), to the client whose request failed: `{"type":"error","request":"transmit","message":"..."}`.
//!
//! Client to server:
//!
//! * `set_freq`: `{"type":"set_freq","rx":1234}`, `{"type":"set_freq","tx":1234}` or both.
//!   Values are rounded to whole Hz and clamped to 0..=5000. Answered by `freqs`.
//! * `enable_tx`: `{"type":"enable_tx","on":true}` - the Enable TX switch. Off lets a
//!   transmission in progress finish.
//! * `get_tx_enable`: answered with `tx_enable`, to the asking client only.
//! * `halt`: stop now - cut the audio, unkey, Enable TX off, drop any queued raw message.
//! * `transmit`: `{"type":"transmit","msg":"CQ N0YPR DN70","freq":1500,"slot":"even","repeat":false}`
//!   - a raw message of your own. `freq` defaults to the TX frequency, `slot` (`even`, `odd`,
//!   `next`) to `next`, `repeat` (every slot of that parity) to false. Goes out once Enable TX
//!   is on; queuing it stops the QSO engine transmitting. Refused (with `error`) if the
//!   message would not go out as written.
//! * `answer`: `{"type":"answer","slot":...,"snr":-12,"dt":0.3,"freq":1234,"msg":"CQ K1ABC FN42"}`
//!   - a decode, as received, to answer; the QSO engine takes over and Enable TX goes on.
//! * `call_cq`: `{"type":"call_cq","slot":"next"}` - call CQ (Enable TX on).
//! * `set_tx_msg`: `{"type":"set_tx_msg","n":3}` - queue Tx1..Tx6 next.
//! * `abort`: forget the current QSO, Enable TX off.
//! * `get_state`: answered with `freqs`, `tx_enable` and `qso`, to the asking client only.
//!
//! Without a [`Station`] attached only `set_freq` and the queries work; the transmit commands
//! are answered with `error`. Anything else from the client is ignored, so an older server
//! tolerates a newer client.
//!
//! Everything is broadcast: a client that falls behind (a phone on a poor link) skips
//! waterfall rows rather than slowing the audio thread or the other clients. Decodes are not
//! lost that way: the server keeps the last [`HISTORY_SECS`] of `decodes` messages, replays
//! them to every client that connects, and replays them again to a client that fell behind.
//! A client should therefore ignore a decode it already has (same slot, frequency and text).

use crate::qso::Rx;
use crate::station::{QsoState, RawTx, SlotChoice, Station, StationEvent};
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
    EnableTx { on: bool },
    GetTxEnable,
    GetState,
    Halt,
    Transmit { msg: String, freq: Option<f32>, slot: Option<String>, repeat: Option<bool> },
    Answer { slot: f64, snr: i32, dt: f32, freq: f32, msg: String },
    CallCq { slot: Option<String> },
    SetTxMsg { n: u8 },
    Abort,
}

fn slot_choice(s: Option<&str>) -> Result<SlotChoice, String> {
    match s.unwrap_or("next") {
        "even" => Ok(SlotChoice::Even),
        "odd" => Ok(SlotChoice::Odd),
        "next" => Ok(SlotChoice::Next),
        other => Err(format!("slot must be even, odd or next, not {other:?}")),
    }
}

/// `{"type": kind, ...fields of value}`.
fn tagged(kind: &str, value: impl Serialize) -> Utf8Bytes {
    let mut v = serde_json::to_value(value).expect("serialisable");
    if let serde_json::Value::Object(m) = &mut v {
        m.insert("type".into(), kind.into());
    }
    Utf8Bytes::from(v.to_string())
}

fn tx_enable_msg(on: bool, available: bool) -> Utf8Bytes {
    Utf8Bytes::from(format!(r#"{{"type":"tx_enable","on":{on},"available":{available}}}"#))
}

fn error_msg(request: &str, message: &str) -> Utf8Bytes {
    tagged("error", serde_json::json!({ "request": request, "message": message }))
}

/// Shared between the audio side and the connection handlers.
struct Shared {
    tx: broadcast::Sender<Message>,
    /// Everything a new client must be brought up to date with. Locked while sending so that
    /// a client subscribing at the same moment sees each message exactly once.
    state: Mutex<Catchup>,
    /// The station the transmit commands go to, once attached.
    station: Mutex<Option<Station>>,
}

struct Catchup {
    /// Recent `decodes` messages with their slot times, oldest first.
    history: VecDeque<(f64, Utf8Bytes)>,
    freqs: Freqs,
    tx_enable: bool,
    /// The last `qso` message, once a station is attached.
    qso: Option<Utf8Bytes>,
}

impl Shared {
    fn station(&self) -> Option<Station> {
        self.station.lock().unwrap().clone()
    }

    /// Broadcast `msg` and, when `keep` says how, remember it for clients that connect later.
    fn broadcast(&self, msg: Utf8Bytes, keep: impl FnOnce(&mut Catchup, &Utf8Bytes)) {
        let mut st = self.state.lock().unwrap();
        keep(&mut st, &msg);
        let _ = self.tx.send(Message::Text(msg));
    }

    /// The messages that describe the station's current state, for a new client or `get_state`.
    fn state_messages(&self, st: &Catchup) -> Vec<Utf8Bytes> {
        let mut v = vec![freqs_msg(st.freqs), tx_enable_msg(st.tx_enable, self.station.lock().unwrap().is_some())];
        v.extend(st.qso.clone());
        v
    }

    /// Carry out a client's request; returns what to send back to that client alone.
    fn handle(&self, msg: ClientMsg) -> Vec<Utf8Bytes> {
        let station = self.station();
        let need = |req: &str| -> Result<Station, Vec<Utf8Bytes>> {
            station.clone().ok_or_else(|| {
                vec![error_msg(req, "this server cannot transmit: start it with a callsign and a transmit device")]
            })
        };
        let r: Result<(), Vec<Utf8Bytes>> = match msg {
            ClientMsg::SetFreq { rx, tx } => {
                match &station {
                    Some(s) => s.set_freqs(rx, tx),
                    None => {
                        self.set_freqs(rx, tx);
                    }
                }
                Ok(())
            }
            ClientMsg::GetTxEnable => {
                let st = self.state.lock().unwrap();
                return vec![tx_enable_msg(st.tx_enable, station.is_some())];
            }
            ClientMsg::GetState => {
                let st = self.state.lock().unwrap();
                return self.state_messages(&st);
            }
            ClientMsg::EnableTx { on } => need("enable_tx").map(|s| s.enable_tx(on)),
            ClientMsg::Halt => {
                // Halt is honoured whatever else is going on; with no station there is nothing to stop.
                if let Some(s) = &station {
                    s.halt();
                }
                Ok(())
            }
            ClientMsg::Transmit { msg, freq, slot, repeat } => need("transmit").and_then(|s| {
                let slots = slot_choice(slot.as_deref()).map_err(|e| vec![error_msg("transmit", &e)])?;
                s.transmit(RawTx { message: msg, freq, slots, repeat: repeat.unwrap_or(false) })
                    .map_err(|e| vec![error_msg("transmit", &e)])
            }),
            ClientMsg::Answer { slot, snr, dt, freq, msg } => {
                need("answer").map(|s| s.answer(&Rx { text: msg, snr, dt, freq, slot_start: slot }))
            }
            ClientMsg::CallCq { slot } => need("call_cq").and_then(|s| {
                let slots = slot_choice(slot.as_deref()).map_err(|e| vec![error_msg("call_cq", &e)])?;
                s.call_cq(slots);
                Ok(())
            }),
            ClientMsg::SetTxMsg { n } => need("set_tx_msg").and_then(|s| {
                if !(1..=6).contains(&n) {
                    return Err(vec![error_msg("set_tx_msg", "n must be 1..6")]);
                }
                s.set_tx_number(n);
                Ok(())
            }),
            ClientMsg::Abort => need("abort").map(|s| s.abort()),
        };
        r.err().unwrap_or_default()
    }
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
        let state = Catchup { history: VecDeque::new(), freqs: Freqs::default(), tx_enable: false, qso: None };
        let shared = Arc::new(Shared { tx, state: Mutex::new(state), station: Mutex::new(None) });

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

    /// Route the transmit commands to `station` and take its state. Create the station with
    /// [`station_event`](Self::station_event) as its event callback:
    ///
    /// ```no_run
    /// # use rustyft8_server::{web::WebServer, station::Station, qso::QsoConfig, tx::system_time};
    /// let web = WebServer::start("0.0.0.0:8080")?;
    /// let w = web.clone();
    /// let cfg = QsoConfig { my_call: "N0YPR".into(), my_grid: "DN70".into(), ..QsoConfig::default() };
    /// let station = Station::new(cfg, move |ev| w.station_event(&ev), system_time).unwrap();
    /// web.attach_station(station);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn attach_station(&self, station: Station) {
        let (rx, tx) = station.freqs();
        let (on, qso) = (station.tx_enabled(), station.qso_state());
        *self.shared.station.lock().unwrap() = Some(station);
        self.station_event(&StationEvent::Freqs { rx, tx });
        self.station_event(&StationEvent::TxEnable { on });
        self.station_event(&StationEvent::Qso(qso));
    }

    /// Tell every client about something the station did (its event callback).
    pub fn station_event(&self, ev: &StationEvent) {
        let sh = &self.shared;
        match ev {
            StationEvent::Freqs { rx, tx } => {
                let f = Freqs { rx: *rx, tx: *tx };
                sh.broadcast(freqs_msg(f), |c, _| c.freqs = f);
            }
            StationEvent::TxEnable { on } => {
                let available = sh.station.lock().unwrap().is_some();
                sh.broadcast(tx_enable_msg(*on, available), |c, _| c.tx_enable = *on);
            }
            StationEvent::Qso(q) => sh.broadcast(tagged("qso", q), |c, m| c.qso = Some(m.clone())),
            StationEvent::Tx(t) => sh.broadcast(tagged("tx", t), |_, _| {}),
            StationEvent::Logged(r) => sh.broadcast(tagged("logged", r), |_, _| {}),
        }
    }
}

/// The JSON a `qso` message carries (for tests and other front ends).
pub fn qso_json(q: &QsoState) -> String {
    tagged("qso", q).to_string()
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
    let mut backlog = shared.state_messages(&st);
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
                Some(Ok(Message::Text(t))) => {
                    // Unknown or malformed messages are ignored, so old servers tolerate new clients.
                    let Ok(msg) = serde_json::from_str::<ClientMsg>(t.as_str()) else { continue };
                    for reply in shared.handle(msg) {
                        if socket.send(Message::Text(reply)).await.is_err() {
                            return;
                        }
                    }
                }
                Some(Ok(_)) => {}
            },
        }
    }
}
