// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The web interface: a page for a phone's browser and the websocket it talks over.
//!
//! **Experimental.** [`WebServer::start`] runs an HTTP server on its own thread (with its own
//! small Tokio runtime, so the rest of the server can stay plain threads), serving:
//!
//! * `GET /ws` - the websocket.
//! * `/auth` - logging in (below).
//! * everything else - the browser UI from `web/` at the repository root, built by Vite and
//!   embedded in the binary by `build.rs`. If it was not built, `/` explains how.
//!
//! # Logging in
//!
//! With [`WebServer::set_access`] (as `rustyft8 server` does), the websocket needs a session: a
//! `rustyft8_session` cookie, which the UI gets by giving the station's password (see
//! [`crate::auth`]). Without it, `/ws` answers 401. Bodies and answers are JSON; an answer that
//! refuses has `{"error":"..."}`.
//!
//! * `GET /auth`: `{"state":"ok"}` (this browser has a session), `"login"` (it needs one),
//!   `"setup"` (no password has been chosen yet), or `"open"` (no login on this server).
//! * `POST /auth/setup` `{"password":"..."}`: choose the password, only while there is none
//!   (the first browser to reach a new server chooses it); logs this browser in.
//! * `POST /auth/login` `{"password":"..."}`: answers 200 with the cookie, 401 for a wrong
//!   password, 429 after too many wrong ones from one address (with how long to wait).
//! * `POST /auth/logout`: clears the cookie.
//! * `POST /auth/password` `{"current":"...","password":"..."}`: change the password, from a
//!   logged-in browser. Every other session ends; this browser gets a new one.
//!
//! The cookie is `HttpOnly` and `SameSite=Strict`, and `/ws` also refuses a browser page from
//! another site (its `Origin` is not this server), so another page cannot use a session.
//!
//! # The websocket protocol
//!
//! Text frames carry JSON objects with a `"type"` field; binary frames start with a message
//! type byte.
//!
//! Server to client:
//!
//! * `hello` (text), sent first: `{"type":"hello","protocol":1}`.
//! * `state` (text): everything about the station, in one message, sent after `hello`, to every
//!   client whenever any of it changes (whoever changed it), and in reply to `get_state`:
//!
//!   ```json
//!   {"type":"state","rx":1500,"tx":1500,"tx_enable":false,"hold_tx":false,"transmitting":false,"tx_msg":null,
//!    "tone":false,"atu_tuning":false,"dial":14074000,"rig_control":true,
//!    "can_transmit":true,"tx_level":0.35,"meters":["s","power","swr","alc"],
//!    "can_auto_drive":true,"auto_drive":{"running":false,"result":null},"qso":{"my_call":"N0YPR",...}}
//!   ```
//!
//!   `tx_level` is the transmit level, a fraction of full scale (`set_tx_level`). `meters`
//!   lists the meters the radio reports (`s`, `power`, `swr`, `alc`, `comp`, `voltage`,
//!   `current`), empty for a radio that reports none; `can_auto_drive` says `auto_drive` can
//!   run (a radio that reports power or ALC), and `auto_drive` shows it running and how the
//!   last run ended.
//!
//!   `rx`/`tx` are the audio frequencies in Hz; `tx_enable` is the Enable TX switch; `hold_tx`
//!   keeps TX where it is when a station is answered (RX still moves onto it); `transmitting`
//!   is true from keying to unkeying, and `tx_msg` is the message going out; `tone` is true
//!   while a drive-level tone is going out (`transmitting` is too); `atu_tuning` while the
//!   radio runs its own tuner cycle; `dial` is the
//!   radio's dial frequency in Hz (null if unknown), kept up to date from rig control, and
//!   `rig_control` says whether rig control is attached (`set_dial` and `atu_tune` need it);
//!   `can_transmit` is true when a transmitter is attached and a callsign is set (`qso` is
//!   null only when the server has no station at all).
//!   `qso` holds own call and grid (`my_call`, `my_grid`, set by `set_identity`), `progress` (`calling`, `replying`, `report`,
//!   `roger_report`, `rogers`, `signoff`), `partner`, `calling_cq`, `messages` (Tx1..Tx6),
//!   `tx_number` (the one queued), `parity` (`even`/`odd`) and `raw` (a queued raw message,
//!   else null); see [`QsoState`].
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
//!   A decode may carry `info`, what the server knows about the sender
//!   ([`crate::enrich::Info`]): `call`, `grid`, `grid_in_msg`, `km`, `bearing`, `country`
//!   (`name`, `prefix`, `continent`, `cq_zone`, `itu_zone`, `lat`, `lon`), `regions` (e.g.
//!   `["US-CO"]`), `lat`/`lon` for a map with `pos` (`grid` or `country`) saying where from,
//!   and `new` (worked-before flags: `call`, `call_band`, `country`, `country_band`, `region`,
//!   `grid`), which is null until a QSO log is kept.
//!
//! * `logged` (text): a completed QSO: `call`, `grid`, `rpt_sent`, `rpt_rcvd`, `freq`,
//!   `my_grid`, `start`, `end`. The QSOs logged since the server started (the last
//!   [`MAX_LOGGED`]) are replayed to every client that connects, each with `"replay":true`, so
//!   a phone that slept or reloaded still has this session's QSOs (and need not announce them
//!   again).
//! * `heardby` (text): who heard us, from PSKReporter, after each query (at most every five
//!   minutes) and on connect: `{"type":"heardby","call":"N0YPR","generated":...,"minutes":10,
//!   "spots":[{"call","grid","snr","freq","mode","time","lat","lon"}],"error":null}`. `freq`
//!   is RF Hz; `minutes` is the window asked for; `error` says why the last query failed (the
//!   spots are then the last good ones still inside the window).
//! * `meters` (text): the radio's meters, several times a second while they change, only from
//!   a radio that reports them: `{"type":"meters","meters":[{"kind":"alc","level":0.12,
//!   "value":25.5}]}`. `level` is the needle, 0..1 of full scale; `value` is in the meter's
//!   unit where its scale is known (S: dB relative to S9; power: % of the set power; SWR: the
//!   ratio; ALC: % of its zone; COMP: dB), else null.
//! * `settings` (text): the server's settings for its settings menu, on connect and to every
//!   client whenever they or the radio's status change:
//!   `{"type":"settings","settings":{"station":{...},"radio":{...},...},"status":{"radio":
//!   {"state":"ok","detail":"listening to ..."},"transmit":{"state":"error","detail":"..."}}}`.
//!   `settings` is shaped as `server.toml` is ([`crate::settings::Settings::to_public`]),
//!   without the secrets: the radio's password shows only as `radio.password_set`, and the
//!   web password and session secret not at all. A status `state` is `off`, `connecting`, `ok`
//!   or `error`.
//! * `settings_saved` (text): to the client that saved, `{"notes":[...]}`: anything that
//!   takes effect only after a restart.
//! * `settings_error` (text): to the client that saved, when the settings were not
//!   acceptable: `{"errors":[{"section":"radio","field":"host","message":"..."}]}`. Nothing
//!   was changed.
//! * `devices` (text): in reply to `list_devices`, `{"inputs":[{"name","default"}],
//!   "outputs":[...]}`: the sound cards there are.
//! * `error` (text): to the client whose request failed,
//!   `{"type":"error","request":"transmit","message":"..."}`; and to every client when a
//!   transmission fails (PTT refused, audio device gone), with `"request":"tx"`.
//!
//! Client to server:
//!
//! * `set_freq`: `{"type":"set_freq","rx":1234}`, `{"type":"set_freq","tx":1234}` or both.
//!   Values are rounded to whole Hz and clamped to 0..=5000. Answered by `state`.
//! * `enable_tx`: `{"type":"enable_tx","on":true}` - the Enable TX switch. Off lets a
//!   transmission in progress finish.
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
//! * `set_hold_tx`: `{"type":"set_hold_tx","on":true}` - Hold TX frequency, as WSJT-X's
//!   "Hold Tx Freq": answering a station moves RX onto it but TX stays put.
//! * `tone`: `{"type":"tone","on":true}` - for setting the drive level (WSJT-X's Tune): key
//!   now and send a steady tone at the TX frequency until `"on":false`, `halt`, or a 60 s
//!   limit. Independent of Enable TX; cuts short a transmission in progress. `tone` in `state`
//!   shows it (an `error` says why if it could not start).
//! * `set_tx_level`: `{"type":"set_tx_level","level":0.35}` - the transmit level, 0..1 of full
//!   scale: at once for a tone going out (turn it up until the ALC shows, then back off), and
//!   for every transmission after. Remembered for the band the dial is on.
//! * `auto_drive`: `{"type":"auto_drive"}` - find the level from the radio's meters (only when
//!   `can_auto_drive`): a tone, raised in steps until ALC rises or power stops rising, then
//!   backed off. `auto_drive` in `state` shows it; `halt` stops it, leaving the level alone.
//! * `atu_tune`: `{"type":"atu_tune"}` - start the radio's own antenna-tuner cycle through rig
//!   control; the radio keys and stops by itself, `atu_tuning` in `state` meanwhile. Answered
//!   with `error` if the radio cannot, or while transmitting.
//! * `set_identity`: `{"type":"set_identity","call":"N0YPR","grid":"DN70"}` - own callsign and
//!   grid (grid optional, 4 or 6 characters), from the UI; saved for next time. Refused
//!   mid-QSO (transmitting, Enable TX on, or a partner). Nothing transmits without a callsign:
//!   until one is set, the transmit commands are answered with `error`.
//! * `set_dial`: `{"type":"set_dial","hz":14074000}` - tune the radio (needs rig control); the
//!   new frequency comes back in `state`, read back from the radio.
//! * `abort`: forget the current QSO, Enable TX off.
//! * `get_state`: answered with `state`, to the asking client only.
//! * `save_settings`: `{"type":"save_settings","settings":{"radio":{"source":"icom",...}}}` -
//!   change settings: sections and settings left out stay as they are; `radio.password` is
//!   sent only to change it. Checked, saved to `server.toml` and put into effect (a new radio
//!   or transmitter is connected without a restart). Answered with `settings_saved` or
//!   `settings_error`; every client then gets the new `settings`.
//! * `list_devices`: answered with `devices`.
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

use crate::auth::{self, Throttle};
use crate::qso::Rx;
use crate::station::{RawTx, SlotChoice, Station, StationEvent, StationState};
#[cfg(doc)]
use crate::station::QsoState;
use crate::waterfall::WaterfallRow;
use axum::{
    body::Bytes,
    extract::{
        ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade},
        ConnectInfo, State,
    },
    http::{header, HeaderMap, StatusCode, Uri},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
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
    /// What the server knows about the sender (see [`crate::enrich`]); absent when nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub info: Option<crate::enrich::Info>,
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
    GetState,
    Halt,
    Transmit { msg: String, freq: Option<f32>, slot: Option<String>, repeat: Option<bool> },
    Answer { slot: f64, snr: i32, dt: f32, freq: f32, msg: String },
    CallCq { slot: Option<String> },
    SetTxMsg { n: u8 },
    SetHoldTx { on: bool },
    SetDial { hz: f64 },
    SetIdentity { call: String, grid: Option<String> },
    Tone { on: bool },
    SetTxLevel { level: f32 },
    AutoDrive,
    AtuTune,
    Abort,
    SaveSettings { settings: serde_json::Value },
    ListDevices,
}

/// What the settings menu's requests go to ([`WebServer::set_settings_control`]).
pub trait SettingsControl: Send + Sync {
    /// Change the settings as the UI sent them (see `save_settings`); notes, or what is wrong.
    fn save(&self, sent: &serde_json::Value) -> Result<Vec<String>, Vec<crate::settings::FieldError>>;
    /// The audio devices there are, as the `devices` message has them.
    fn devices(&self) -> serde_json::Value;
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


fn error_msg(request: &str, message: &str) -> Utf8Bytes {
    tagged("error", serde_json::json!({ "request": request, "message": message }))
}

/// How many logged QSOs are kept to replay to clients that connect.
pub const MAX_LOGGED: usize = 1000;

/// Shared between the audio side and the connection handlers.
struct Shared {
    tx: broadcast::Sender<Message>,
    /// Everything a new client must be brought up to date with. Locked while sending so that
    /// a client subscribing at the same moment sees each message exactly once.
    state: Mutex<Catchup>,
    /// The station the transmit commands go to, once attached.
    station: Mutex<Option<Station>>,
    /// Who may connect; none: anyone.
    access: Mutex<Option<Access>>,
    throttle: Mutex<Throttle>,
    settings: Mutex<Option<Arc<dyn SettingsControl>>>,
}

/// The station's password and session secret as kept (in the settings file), and how to keep
/// new ones: [`WebServer::set_access`].
pub struct Access {
    /// The password's hash ([`auth::hash_password`]); empty while none has been chosen.
    pub hash: String,
    /// The secret session tokens are signed with ([`auth::new_secret`]).
    pub secret: String,
    /// Keep a new `(hash, secret)`; an error refuses the change.
    pub keep: KeepPassword,
}

/// Keeps a new password hash and session secret: [`Access::keep`].
pub type KeepPassword = Box<dyn Fn(&str, &str) -> Result<(), String> + Send + Sync>;

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

struct Catchup {
    /// Recent `decodes` messages with their slot times, oldest first.
    history: VecDeque<(f64, Utf8Bytes)>,
    /// The frequencies (kept here without a station; mirrored from it with one).
    freqs: Freqs,
    /// The station's last reported state, once one is attached.
    station: Option<StationState>,
    /// The last `heardby` message (who heard us, from PSKReporter).
    heardby: Option<Utf8Bytes>,
    /// This session's QSOs, as `logged` messages marked `"replay":true`, oldest first.
    logged: VecDeque<Utf8Bytes>,
    /// The last `settings` message.
    settings: Option<Utf8Bytes>,
}

impl Catchup {
    /// The `state` message: the station's whole state as it serialises, so a field added to
    /// [`StationState`] reaches the clients without being listed here too.
    fn state_msg(&self) -> Utf8Bytes {
        match &self.station {
            Some(s) => tagged("state", s),
            None => tagged("state", serde_json::json!({
                "rx": self.freqs.rx, "tx": self.freqs.tx, "tx_enable": false, "hold_tx": false, "transmitting": false, "tx_msg": null,
                "tone": false, "atu_tuning": false, "dial": null, "rig_control": false,
                "can_transmit": false, "tx_level": 0.5, "meters": [], "can_auto_drive": false,
                "auto_drive": { "running": false, "result": null }, "qso": null,
            })),
        }
    }
}

impl Shared {
    /// Whether the request carries a valid session (always, with no access control).
    fn session_ok(&self, headers: &HeaderMap) -> bool {
        let access = self.access.lock().unwrap();
        let Some(a) = access.as_ref() else { return true };
        let token = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).find_map(auth::token_from_cookies);
        !a.hash.is_empty() && token.is_some_and(|t| auth::check_token(&a.secret, t, unix_now()))
    }

    fn station(&self) -> Option<Station> {
        self.station.lock().unwrap().clone()
    }

    /// Broadcast `msg` and, when `keep` says how, remember it for clients that connect later.
    fn broadcast(&self, msg: Utf8Bytes, keep: impl FnOnce(&mut Catchup, &Utf8Bytes)) {
        let mut st = self.state.lock().unwrap();
        keep(&mut st, &msg);
        let _ = self.tx.send(Message::Text(msg));
    }


    /// Carry out a client's request; returns what to send back to that client alone.
    fn handle(&self, msg: ClientMsg) -> Vec<Utf8Bytes> {
        let station = self.station();
        let need = |req: &str| -> Result<Station, Vec<Utf8Bytes>> {
            station.clone().ok_or_else(|| {
                vec![error_msg(req, "this server has no station: start it with --web")]
            })
        };
        // A station refusal, as an error for `req` sent back to this client.
        let fail = |req: &'static str| move |e: String| vec![error_msg(req, &e)];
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
            ClientMsg::GetState => return vec![self.state.lock().unwrap().state_msg()],
            ClientMsg::EnableTx { on } => need("enable_tx").and_then(|s| s.enable_tx(on).map_err(fail("enable_tx"))),
            ClientMsg::SetIdentity { call, grid } => {
                need("set_identity").and_then(|s| s.set_identity(&call, grid.as_deref().unwrap_or("")).map_err(fail("set_identity")))
            }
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
            ClientMsg::Answer { slot, snr, dt, freq, msg } => need("answer")
                .and_then(|s| s.answer(&Rx { text: msg, snr, dt, freq, slot_start: slot }).map_err(fail("answer"))),
            ClientMsg::CallCq { slot } => need("call_cq").and_then(|s| {
                let slots = slot_choice(slot.as_deref()).map_err(|e| vec![error_msg("call_cq", &e)])?;
                s.call_cq(slots).map_err(fail("call_cq"))
            }),
            ClientMsg::SetTxMsg { n } => need("set_tx_msg").and_then(|s| {
                if !(1..=6).contains(&n) {
                    return Err(vec![error_msg("set_tx_msg", "n must be 1..6")]);
                }
                s.set_tx_number(n);
                Ok(())
            }),
            ClientMsg::SetHoldTx { on } => need("set_hold_tx").map(|s| s.set_hold_tx(on)),
            ClientMsg::Tone { on } => need("tone").and_then(|s| s.tone(on).map_err(|e| vec![error_msg("tone", &e)])),
            ClientMsg::SetTxLevel { level } => {
                need("set_tx_level").and_then(|s| s.set_tx_level(level).map_err(|e| vec![error_msg("set_tx_level", &e)]))
            }
            ClientMsg::AutoDrive => need("auto_drive").and_then(|s| s.auto_drive().map_err(|e| vec![error_msg("auto_drive", &e)])),
            ClientMsg::AtuTune => need("atu_tune").and_then(|s| s.atu_tune().map_err(|e| vec![error_msg("atu_tune", &e)])),
            ClientMsg::SetDial { hz } => {
                need("set_dial").and_then(|s| s.set_dial(hz).map_err(|e| vec![error_msg("set_dial", &e)]))
            }
            ClientMsg::Abort => need("abort").map(|s| s.abort()),
            ClientMsg::SaveSettings { settings } => {
                let Some(ctl) = self.settings.lock().unwrap().clone() else {
                    return vec![error_msg("save_settings", "this server has no settings to change")];
                };
                return vec![match ctl.save(&settings) {
                    Ok(notes) => tagged("settings_saved", serde_json::json!({ "notes": notes })),
                    Err(errors) => tagged("settings_error", serde_json::json!({ "errors": errors })),
                }];
            }
            ClientMsg::ListDevices => {
                let Some(ctl) = self.settings.lock().unwrap().clone() else {
                    return vec![error_msg("list_devices", "this server has no settings to change")];
                };
                return vec![tagged("devices", ctl.devices())];
            }
        };
        r.err().unwrap_or_default()
    }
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
        let _ = self.tx.send(Message::Text(st.state_msg()));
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
        let state = Catchup { history: VecDeque::new(), freqs: Freqs::default(), station: None, heardby: None, logged: VecDeque::new(), settings: None };
        let shared = Arc::new(Shared {
            tx,
            state: Mutex::new(state),
            station: Mutex::new(None),
            access: Mutex::new(None),
            throttle: Mutex::new(Throttle::default()),
            settings: Mutex::new(None),
        });

        let app = Router::new()
            .route("/ws", get(upgrade))
            .route("/auth", get(auth_state))
            .route("/auth/setup", post(auth_setup))
            .route("/auth/login", post(auth_login))
            .route("/auth/logout", post(auth_logout))
            .route("/auth/password", post(auth_password))
            .fallback(get(asset))
            .with_state(shared.clone())
            .into_make_service_with_connect_info::<SocketAddr>();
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

    /// Require a session for the websocket: the station's password, as kept in `access`
    /// (see [Logging in](self#logging-in)).
    pub fn set_access(&self, access: Access) {
        *self.shared.access.lock().unwrap() = Some(access);
    }

    /// Send the settings menu's requests (`save_settings`, `list_devices`) to `ctl`.
    pub fn set_settings_control(&self, ctl: Arc<dyn SettingsControl>) {
        *self.shared.settings.lock().unwrap() = Some(ctl);
    }

    /// Tell every client the settings (as [`Settings::to_public`](crate::settings::Settings::to_public)
    /// gives them) and the radio's status, and remember them for clients that connect later.
    pub fn send_settings(&self, settings: &serde_json::Value, status: impl Serialize) {
        let msg = tagged("settings", serde_json::json!({ "settings": settings, "status": status }));
        self.shared.broadcast(msg, |c, m| c.settings = Some(m.clone()));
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
        let state = station.state();
        *self.shared.station.lock().unwrap() = Some(station);
        self.station_event(&StationEvent::State(state));
    }

    /// Tell every client who heard us (a PSKReporter query's outcome), and remember it for
    /// clients that connect later.
    #[cfg(feature = "pskreporter")]
    pub fn send_heardby(&self, report: &crate::pskreporter::HeardReport) {
        self.shared.broadcast(tagged("heardby", report), |c, m| c.heardby = Some(m.clone()));
    }

    /// A completed QSO: sent to every client, and kept to replay to clients that connect.
    pub fn send_logged(&self, r: &crate::qso::QsoRecord) {
        let mut replay = serde_json::to_value(r).expect("serialisable");
        if let serde_json::Value::Object(m) = &mut replay {
            m.insert("type".into(), "logged".into());
            m.insert("replay".into(), true.into());
        }
        let replay = Utf8Bytes::from(replay.to_string());
        self.shared.broadcast(tagged("logged", r), |c, _| {
            c.logged.push_back(replay);
            while c.logged.len() > MAX_LOGGED {
                c.logged.pop_front();
            }
        });
    }

    /// Tell every client about something the station did (its event callback).
    pub fn station_event(&self, ev: &StationEvent) {
        let sh = &self.shared;
        match ev {
            StationEvent::State(s) => {
                let mut c = sh.state.lock().unwrap();
                c.freqs = Freqs { rx: s.rx, tx: s.tx };
                c.station = Some(s.clone());
                let _ = sh.tx.send(Message::Text(c.state_msg()));
            }
            StationEvent::TxFailed(e) => sh.broadcast(error_msg("tx", e), |_, _| {}),
            StationEvent::Logged(r) => self.send_logged(r),
            StationEvent::Meters(m) => sh.broadcast(tagged("meters", serde_json::json!({ "meters": m })), |_, _| {}),
        }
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

async fn upgrade(ws: WebSocketUpgrade, headers: HeaderMap, State(shared): State<Arc<Shared>>) -> Response {
    // A page from another site must not use this browser's session.
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
        let from = origin.split_once("://").map_or(origin, |(_, rest)| rest);
        if host.is_empty() || from != host {
            return refuse(StatusCode::FORBIDDEN, "a page from another site cannot connect");
        }
    }
    if !shared.session_ok(&headers) {
        return refuse(StatusCode::UNAUTHORIZED, "log in first");
    }
    ws.on_upgrade(move |socket| client(socket, shared))
}

fn answer(status: StatusCode, body: serde_json::Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")], body.to_string()).into_response()
}

fn refuse(status: StatusCode, why: &str) -> Response {
    answer(status, serde_json::json!({ "error": why }))
}

/// 200, logged in: the session cookie for `secret`.
fn logged_in(secret: &str) -> Response {
    let token = auth::make_token(secret, unix_now() + auth::SESSION_SECS);
    let cookie = format!("{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}", auth::COOKIE, auth::SESSION_SECS);
    let mut r = answer(StatusCode::OK, serde_json::json!({ "state": "ok" }));
    r.headers_mut().insert(header::SET_COOKIE, cookie.parse().expect("a valid header"));
    r
}

#[derive(Deserialize)]
struct PasswordBody {
    password: String,
    #[serde(default)]
    current: String,
}

fn password_body(body: &Bytes) -> Result<PasswordBody, Response> {
    serde_json::from_slice(body).map_err(|_| refuse(StatusCode::BAD_REQUEST, "expected {\"password\": \"...\"}"))
}

/// Hash or check a password off the async threads: Argon2 takes a noticeable moment, longer
/// on a Pi.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.expect("password work does not panic")
}

async fn auth_state(headers: HeaderMap, State(shared): State<Arc<Shared>>) -> Response {
    let state = match shared.access.lock().unwrap().as_ref() {
        None => "open",
        Some(a) if a.hash.is_empty() => "setup",
        Some(_) => "",
    };
    let state = if state.is_empty() { if shared.session_ok(&headers) { "ok" } else { "login" } } else { state };
    answer(StatusCode::OK, serde_json::json!({ "state": state }))
}

/// Keep a new password (hash) and a new session secret, if there is access control and `ok`
/// agrees given the current hash; returns the new secret.
fn replace_password(shared: &Shared, hash: String, ok: impl FnOnce(&str) -> Result<(), Response>) -> Result<String, Response> {
    let mut access = shared.access.lock().unwrap();
    let a = access.as_mut().ok_or_else(|| refuse(StatusCode::NOT_FOUND, "this server has no login"))?;
    ok(&a.hash)?;
    let secret = auth::new_secret();
    (a.keep)(&hash, &secret).map_err(|e| refuse(StatusCode::INTERNAL_SERVER_ERROR, &format!("not saved: {e}")))?;
    a.hash = hash;
    a.secret = secret.clone();
    Ok(secret)
}

async fn auth_setup(State(shared): State<Arc<Shared>>, body: Bytes) -> Response {
    let b = match password_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(e) = auth::check_new_password(&b.password) {
        return refuse(StatusCode::BAD_REQUEST, &e);
    }
    let hash = match blocking(move || auth::hash_password(&b.password)).await {
        Ok(h) => h,
        Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    let done = replace_password(&shared, hash, |cur| {
        if cur.is_empty() { Ok(()) } else { Err(refuse(StatusCode::CONFLICT, "a password has been chosen already: log in")) }
    });
    match done {
        Ok(secret) => logged_in(&secret),
        Err(r) => r,
    }
}

async fn auth_login(ConnectInfo(peer): ConnectInfo<SocketAddr>, State(shared): State<Arc<Shared>>, body: Bytes) -> Response {
    let b = match password_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let now = std::time::Instant::now();
    if let Some(wait) = shared.throttle.lock().unwrap().wait(peer.ip(), now) {
        let msg = format!("too many wrong passwords: try again in {} s", wait.as_secs().max(1));
        return answer(StatusCode::TOO_MANY_REQUESTS, serde_json::json!({ "error": msg, "wait": wait.as_secs().max(1) }));
    }
    let (hash, secret) = match shared.access.lock().unwrap().as_ref() {
        None => return refuse(StatusCode::NOT_FOUND, "this server has no login"),
        Some(a) if a.hash.is_empty() => return refuse(StatusCode::CONFLICT, "no password has been chosen yet"),
        Some(a) => (a.hash.clone(), a.secret.clone()),
    };
    if blocking(move || auth::verify_password(&b.password, &hash)).await {
        shared.throttle.lock().unwrap().succeeded(peer.ip());
        logged_in(&secret)
    } else {
        shared.throttle.lock().unwrap().failed(peer.ip(), now);
        refuse(StatusCode::UNAUTHORIZED, "wrong password")
    }
}

async fn auth_logout() -> Response {
    let mut r = answer(StatusCode::OK, serde_json::json!({ "state": "login" }));
    let cookie = format!("{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0", auth::COOKIE);
    r.headers_mut().insert(header::SET_COOKIE, cookie.parse().expect("a valid header"));
    r
}

async fn auth_password(headers: HeaderMap, State(shared): State<Arc<Shared>>, body: Bytes) -> Response {
    if !shared.session_ok(&headers) {
        return refuse(StatusCode::UNAUTHORIZED, "log in first");
    }
    let b = match password_body(&body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(e) = auth::check_new_password(&b.password) {
        return refuse(StatusCode::BAD_REQUEST, &e);
    }
    let cur = shared.access.lock().unwrap().as_ref().map(|a| a.hash.clone()).unwrap_or_default();
    let current = b.current.clone();
    if !blocking(move || auth::verify_password(&current, &cur)).await {
        return refuse(StatusCode::FORBIDDEN, "the current password is wrong");
    }
    let hash = match blocking(move || auth::hash_password(&b.password)).await {
        Ok(h) => h,
        Err(e) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, &e),
    };
    match replace_password(&shared, hash, |_| Ok(())) {
        Ok(secret) => logged_in(&secret),
        Err(r) => r,
    }
}

/// Subscribe and take what a client needs to catch up (the state, then the decode history)
/// in one step, so nothing is missed or doubled.
fn subscribe(shared: &Shared) -> (broadcast::Receiver<Message>, Vec<Utf8Bytes>) {
    let st = shared.state.lock().unwrap();
    let mut backlog = vec![st.state_msg()];
    backlog.extend(st.settings.clone());
    backlog.extend(st.heardby.clone());
    backlog.extend(st.logged.iter().cloned());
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
