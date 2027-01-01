// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Icom radios over the network (IC-705, IC-9700, IC-7610, IC-905, ...): receive audio,
//! transmit audio and CI-V control, with no sound card, USB cable, Hamlib or other program
//! in between.
//!
//! ```no_run
//! use rustyft8_server::icom::{Icom, IcomConfig};
//! use rustyft8_server::audio::AudioSource;
//!
//! let radio = Icom::connect(&IcomConfig::new("192.168.1.50", "user", "password"))?;
//! let mut rx = radio.audio_source().unwrap(); // for the decoder
//! let tx = radio.audio_sink();                // for the transmitter
//! let rig = radio.rig();                      // dial, PTT and tuner, by CI-V
//! let chunk = rx.next_chunk();
//! # Ok::<(), rustyft8_server::icom::IcomError>(())
//! ```
//!
//! The radio listens on three UDP ports: control (50001 by default), CI-V (the next) and audio
//! (the one after). On the control port we log in with the radio's network user name and
//! password, the radio describes itself, and we ask it to open the other two. Each port is a
//! link: handshake, pings, numbered packets the other end can ask for again. The radio
//! drops a client that stops renewing its login token, so that is done every minute.
//!
//! On the radio (an IC-705, for one): turn on its network (Wi-Fi) remote control, set the
//! network user name and password, and set the DATA modulation input to the network ("WLAN")
//! so what we send is what it transmits.

mod audio;
mod civ;
mod link;
pub mod wire;

pub use audio::{IcomAudioSink, IcomAudioSource};
pub use civ::IcomRig;

use link::Link;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wire::TokenOp;

/// How to reach the radio.
#[derive(Clone, Debug)]
pub struct IcomConfig {
    /// Its address or host name.
    pub host: String,
    /// Its control port; CI-V and audio are the next two.
    pub port: u16,
    /// The network user name and password set on the radio.
    pub user: String,
    pub password: String,
    /// How much transmit audio the radio holds before sending it, milliseconds. Less is less
    /// delay; too little and Wi-Fi hiccups break up the transmission. Much over 500 the
    /// radio may not transmit at all.
    pub tx_buffer_ms: u16,
    /// How long to wait for the radio at each step of connecting.
    pub timeout: Duration,
}

impl IcomConfig {
    pub fn new(host: impl Into<String>, user: impl Into<String>, password: impl Into<String>) -> Self {
        IcomConfig { host: host.into(), port: 50001, user: user.into(), password: password.into(), tx_buffer_ms: 300, timeout: Duration::from_secs(5) }
    }
}

/// What can go wrong talking to the radio.
#[derive(Clone, Debug, PartialEq)]
pub enum IcomError {
    /// The network failed, or the host could not be found.
    Network(String),
    /// The radio did not answer in time.
    Timeout(String),
    /// The radio would not let us in.
    Refused(String),
}

impl std::fmt::Display for IcomError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IcomError::Network(m) => write!(f, "radio network: {m}"),
            IcomError::Timeout(m) => write!(f, "radio did not answer: {m}"),
            IcomError::Refused(m) => write!(f, "radio refused the connection: {m}"),
        }
    }
}

impl std::error::Error for IcomError {}

/// A connected radio. Take its audio and rig from it; the connection stays up while any of
/// them, or this, is still in use, and closes cleanly (PTT off, logged out) when the last goes.
pub struct Icom {
    session: Arc<Session>,
    audio_rx: Mutex<Option<Receiver<Vec<u8>>>>,
    audio_link: Link,
}

/// The connection itself, shared by everything taken from an [`Icom`].
pub(crate) struct Session {
    name: String,
    control: Link,
    civ: Link,
    audio: Link,
    rig: IcomRig,
    token: Arc<Mutex<[u8; 6]>>,
    inner_seq: Arc<Mutex<u16>>,
    tx_buffer: Duration,
}

impl Icom {
    /// Connect and log in, and open the radio's CI-V and audio links.
    pub fn connect(cfg: &IcomConfig) -> Result<Icom, IcomError> {
        let addr = resolve(&cfg.host, cfg.port)?;
        let at = |port: u16| SocketAddr::new(addr.ip(), port);
        let (control, ctl_rx) = Link::connect("control", addr, cfg.timeout, true)?;

        // Log in.
        let mut inner_seq: u16 = 0;
        let mut next_inner = || {
            let s = inner_seq;
            inner_seq = inner_seq.wrapping_add(1);
            s
        };
        let request = token_request();
        let s = next_inner();
        control.send_data(|ids| wire::login(ids, s, request, &cfg.user, &cfg.password))?;
        let token = wait(&ctl_rx, cfg.timeout, "the login", wire::parse_login_reply)?
            .map_err(|()| IcomError::Refused("wrong network user name or password".into()))?;
        let s = next_inner();
        control.send_data(|ids| wire::token(ids, s, &token, TokenOp::Confirm))?;
        let s = next_inner();
        control.send_data(|ids| wire::token(ids, s, &token, TokenOp::Renew))?;

        // The radio describes itself and confirms the token, in either order. A server with
        // several radios lists them all; we take the first.
        let (mut caps, mut renewed) = (None, false);
        wait(&ctl_rx, cfg.timeout, "the radio's description", |p| {
            if let Some(c) = wire::parse_capabilities(p) {
                caps = Some(c);
            }
            renewed |= wire::is_token_renewed(p);
            (caps.is_some() && renewed).then_some(())
        })?;
        let mut radios = caps.unwrap();
        if radios.len() > 1 {
            let names: Vec<_> = radios.iter().map(|r| r.name.as_str()).collect();
            eprintln!("icom: the server offers {}; using the first", names.join(", "));
        }
        let caps = radios.remove(0);

        // Ask for CI-V and audio.
        let request = wire::StreamRequest { user: cfg.user.clone(), civ_port: cfg.port + 1, audio_port: cfg.port + 2, tx_buffer_ms: cfg.tx_buffer_ms };
        let s = next_inner();
        control.send_data(|ids| wire::stream_request(ids, s, &token, &caps, &request))?;
        let opened = wait(&ctl_rx, cfg.timeout, "opening audio and CI-V", wire::parse_streams_opened)?;
        control.set_ids(opened.ids);
        let name = if opened.name.is_empty() { caps.name.clone() } else { opened.name.clone() };

        let (civ, civ_rx) = Link::connect("civ", at(cfg.port + 1), cfg.timeout, true)?;
        let (audio_link, audio_rx) = Link::connect("audio", at(cfg.port + 2), cfg.timeout, false)?;
        let rig = IcomRig::start(civ.clone(), civ_rx, caps.civ_address, name.clone());
        rig.open().map_err(|e| IcomError::Network(e.to_string()))?;
        // Read the dial once: it tells us how the radio writes frequencies (the IC-905 uses six
        // bytes), which setting it must match.
        let _ = crate::rig::RigControl::dial(&mut rig.clone());
        rig.probe_meters();

        let session = Arc::new(Session {
            name,
            control: control.clone(),
            civ,
            audio: audio_link.clone(),
            rig,
            token: Arc::new(Mutex::new(opened.token)),
            inner_seq: Arc::new(Mutex::new(next_inner())),
            tx_buffer: Duration::from_millis(cfg.tx_buffer_ms as u64),
        });
        session.watch_control(ctl_rx);
        Ok(Icom { session, audio_rx: Mutex::new(Some(audio_rx)), audio_link })
    }

    /// The radio's model, as it reports it ("IC-705").
    pub fn name(&self) -> &str {
        &self.session.name
    }

    /// Received audio, for the decoder. There is one stream, so this is `Some` once.
    pub fn audio_source(&self) -> Option<IcomAudioSource> {
        let rx = self.audio_rx.lock().unwrap().take()?;
        Some(IcomAudioSource::new(rx, self.session.name.clone(), self.session.clone()))
    }

    /// Transmit audio. Start transmissions [`IcomAudioSink::latency`] early to be on time.
    pub fn audio_sink(&self) -> IcomAudioSink {
        IcomAudioSink::new(self.audio_link.clone(), self.session.name.clone(), self.session.tx_buffer, self.session.clone())
    }

    /// How long the radio holds transmit audio before sending it.
    pub fn tx_latency(&self) -> Duration {
        self.session.tx_buffer
    }

    /// The dial, PTT and tuner, by CI-V.
    pub fn rig(&self) -> IcomRig {
        self.session.rig.kept_by(self.session.clone())
    }
}

impl Session {
    /// Renew the login token every minute, and notice the radio dropping us.
    fn watch_control(&self, rx: Receiver<Vec<u8>>) {
        let (control, token, inner) = (self.control.clone(), self.token.clone(), self.inner_seq.clone());
        let name = self.name.clone();
        std::thread::Builder::new()
            .name("icom-control".into())
            .spawn(move || {
                let mut renewed = Instant::now();
                while !control.is_closed() {
                    match rx.recv_timeout(Duration::from_millis(500)) {
                        Ok(p) => match wire::parse_status(&p) {
                            Some(wire::Status::Disconnected) => eprintln!("icom: the {name} dropped the connection"),
                            Some(wire::Status::Refused) => eprintln!("icom: the {name} refused the login token; try restarting the radio"),
                            None => {}
                        },
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                    if renewed.elapsed() >= Duration::from_secs(60) {
                        let t = *token.lock().unwrap();
                        let s = next(&inner);
                        let _ = control.send_data(|ids| wire::token(ids, s, &t, TokenOp::Renew));
                        renewed = Instant::now();
                    }
                }
            })
            .expect("spawn control watcher");
    }
}

impl Drop for Session {
    /// Unkey, close CI-V, give up the token and say goodbye on every link.
    fn drop(&mut self) {
        if self.rig.keyed() {
            let _ = self.rig.set_ptt(false);
        }
        self.rig.close();
        let t = *self.token.lock().unwrap();
        let s = next(&self.inner_seq);
        let _ = self.control.send_data(|ids| wire::token(ids, s, &t, TokenOp::Remove));
        // Give the radio a moment to ask for anything it missed before the links go.
        std::thread::sleep(Duration::from_millis(200));
        self.audio.close();
        self.civ.close();
        self.control.close();
    }
}

fn next(seq: &Mutex<u16>) -> u16 {
    let mut s = seq.lock().unwrap();
    let v = *s;
    *s = s.wrapping_add(1);
    v
}

fn resolve(host: &str, port: u16) -> Result<SocketAddr, IcomError> {
    (host, port)
        .to_socket_addrs()
        .map_err(|e| IcomError::Network(format!("{host}: {e}")))?
        .find(|a| a.is_ipv4())
        .ok_or_else(|| IcomError::Network(format!("{host}: no IPv4 address")))
}

/// Two bytes the radio echoes in the token it issues.
fn token_request() -> [u8; 2] {
    use std::hash::{BuildHasher, Hasher};
    let v = std::collections::hash_map::RandomState::new().build_hasher().finish();
    [v as u8, (v >> 8) as u8]
}

/// Read the control link until `f` finds what it wants, or time runs out. A refusal from the
/// radio at any point ends the wait.
fn wait<T>(rx: &Receiver<Vec<u8>>, timeout: Duration, what: &str, mut f: impl FnMut(&[u8]) -> Option<T>) -> Result<T, IcomError> {
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let p = rx.recv_timeout(left).map_err(|_| IcomError::Timeout(what.into()))?;
        if wire::parse_status(&p) == Some(wire::Status::Refused) {
            return Err(IcomError::Refused(format!("during {what}; if this repeats, restart the radio")));
        }
        if let Some(v) = f(&p) {
            return Ok(v);
        }
    }
}

#[cfg(test)]
mod tests;
