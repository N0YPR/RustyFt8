// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole station as `rustyft8 server` runs it, from its [settings](crate::settings).
//!
//! Some parts are made once and kept for as long as the server runs: the web server, the
//! [`Station`] (QSO engine, identity, drive levels), decoding (which keeps the clock
//! correction) and PSKReporter. The parts that connect to the radio - the audio source,
//! the transmitter, rig control, and an Icom connection behind all three - are the *radio
//! stack*, which a supervisor thread builds from the settings and rebuilds when they change,
//! without a restart. Nothing the radio does stops the server: a radio that cannot be reached,
//! or drops off, is reported in [`Status`] and tried again every little while.
//!
//! [`Server::apply`] takes new settings: checks them, saves them, and puts them into effect,
//! each part as it needs (most at once; a new radio or transmitter by rebuilding the stack).

mod decode;
mod stack;

pub use decode::{DecodeConfig, Decoding};
pub use stack::{fixed_dial, open_rig, open_source, open_transmitter, rigctld_addr, AudioThread, Icom, Transmitter};

use crate::audio::AudioChunk;
use crate::qso::QsoConfig;
use crate::settings::{describe, FieldError, Settings, SettingsFile};
use crate::station::Station;
use crate::tx::{TxConfig, TxRunner, TxScheduler};
use crate::waterfall::Waterfall;
use crate::web::WebServer;
use rustyft8::clock::SharedOffset;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How the server is run, beyond its settings.
#[derive(Clone, Debug)]
pub struct Options {
    /// Where the drive level for each band is kept (`~/.rustyft8/drive.json`); none: not kept.
    pub drive_file: Option<PathBuf>,
    /// How long to wait before trying a radio or transmitter that failed again.
    pub retry: Duration,
    /// Print each decode to stdout, as `rustyft8 listen` does.
    pub print_decodes: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { drive_file: None, retry: Duration::from_secs(10), print_decodes: false }
    }
}

/// How one part of the radio stack is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase", tag = "state", content = "detail")]
pub enum Part {
    /// Not set up: nothing to do.
    #[default]
    Off,
    /// Being opened: what.
    Connecting(String),
    /// Working: what it is.
    Ok(String),
    /// Failed: why (and it is being tried again).
    Error(String),
}

/// How the radio stack is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    /// The audio source (and for an Icom, the radio).
    pub radio: Part,
    /// The transmitter and rig control.
    pub transmit: Part,
}

enum SupMsg {
    /// Build the radio stack for these settings (after taking down the one there is).
    Build(Box<Settings>),
    /// The audio of stack generation `.0` failed or ended: why.
    AudioEnded(u64, String),
    /// Take the stack down, then say so.
    Stop(mpsc::Sender<()>),
}

enum DecodeMsg {
    Audio(AudioChunk),
    Restart,
    Configure(DecodeConfig),
    /// Finish: the server is stopping.
    Stop,
}

/// What the supervisor and [`Server`] share.
struct Shared {
    settings: Arc<Mutex<SettingsFile>>,
    web: WebServer,
    station: Station,
    utc: SharedOffset,
    decode: mpsc::Sender<DecodeMsg>,
    status: Mutex<Status>,
    #[cfg(feature = "pskreporter")]
    psk: Mutex<Option<crate::pskreporter::Monitor>>,
    opts: Options,
}

impl Shared {
    /// Tell the web UI the settings and status as they are now.
    fn publish(&self) {
        let settings = self.settings.lock().unwrap().settings().to_public();
        let status = self.status.lock().unwrap().clone();
        self.web.send_settings(&settings, status);
    }

    fn set_status(&self, change: impl FnOnce(&mut Status)) {
        let (before, s) = {
            let mut s = self.status.lock().unwrap();
            let before = s.clone();
            change(&mut s);
            (before, s.clone())
        };
        let changed = s != before;
        let show = |what: &str, p: &Part| match p {
            Part::Off => eprintln!("{what}: off"),
            Part::Connecting(d) => eprintln!("{what}: connecting to {d}"),
            Part::Ok(d) => eprintln!("{what}: {d}"),
            Part::Error(e) => eprintln!("{what}: {e}"),
        };
        if s.radio != before.radio {
            show("radio", &s.radio);
        }
        if s.transmit != before.transmit {
            show("transmit", &s.transmit);
        }
        if changed {
            self.publish();
        }
    }

    #[cfg(feature = "pskreporter")]
    fn set_psk(&self, s: &Settings) {
        let mut psk = self.psk.lock().unwrap();
        *psk = None; // the old one stops
        if s.pskreporter.query {
            let (st, web) = (self.station.clone(), self.web.clone());
            eprintln!("PSKReporter: asking who heard us every 5 minutes, last {} min", s.pskreporter.minutes);
            *psk = Some(crate::pskreporter::Monitor::start(
                s.pskreporter.minutes,
                move || Some(st.my_call()).filter(|c| !c.is_empty()),
                move |report| web.send_heardby(report),
            ));
        }
    }
}

/// The running station. Dropping it does not stop it; call [`stop`](Self::stop).
pub struct Server {
    shared: Arc<Shared>,
    supervisor: mpsc::Sender<SupMsg>,
    decoder: Option<std::thread::JoinHandle<()>>,
}

fn system_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// `[transmit]` as far as the radio stack is concerned (Hold TX is a station setting).
fn stack_settings(s: &Settings) -> (crate::settings::RadioSettings, crate::settings::TransmitSettings) {
    let mut t = s.transmit.clone();
    t.hold_tx = false;
    (s.radio.clone(), t)
}

impl Server {
    /// Start the station from the settings in `file`. Only the web server failing to start is
    /// an error; the radio is connected in the background, and [`status`](Self::status) says
    /// how that is going.
    pub fn start(file: SettingsFile, opts: Options) -> Result<Server, String> {
        let s = file.settings().clone();
        let settings = Arc::new(Mutex::new(file));
        let web = WebServer::start(s.web.listen.as_str()).map_err(|e| format!("cannot serve the web UI on {}: {e}", s.web.listen))?;
        // The web UI's password and sessions, kept in the settings file.
        let mut secret = s.web.session_secret.clone();
        if !s.web.password.is_empty() && secret.is_empty() {
            secret = crate::auth::new_secret();
            let _ = settings.lock().unwrap().update_with(|s| s.web.session_secret = secret.clone());
        }
        let file = settings.clone();
        web.set_access(crate::web::Access {
            hash: s.web.password.clone(),
            secret,
            keep: Box::new(move |hash, secret| {
                file.lock().unwrap().update_with(|s| {
                    s.web.password = hash.into();
                    s.web.session_secret = secret.into();
                })
                .map_err(|e| describe(&e))
            }),
        });
        if s.web.password.is_empty() {
            eprintln!("web UI: no password yet: the first browser to open it chooses one (or stop the server and run `rustyft8 password`)");
        }

        // Decoding keeps the clock correction, which the station and transmitter keep time by.
        let (mut decoding, utc) = Decoding::new(DecodeConfig::from_settings(&s), Some(web.clone()), opts.print_decodes);
        let cfg = QsoConfig { my_call: s.station.call.clone(), my_grid: s.station.grid.clone(), hold_tx_freq: s.transmit.hold_tx, ..QsoConfig::default() };
        let w = web.clone();
        let station = Station::new(cfg, move |ev| w.station_event(&ev), utc.clock())?;
        let file = settings.clone();
        station.on_identity(move |call, grid| {
            file.lock().unwrap().update_with(|s| {
                s.station.call = call.into();
                s.station.grid = grid.into();
            })
            .map_err(|e| describe(&e))
        });
        if let Some(path) = &opts.drive_file {
            station.use_drive_file(path, None);
        }
        web.attach_station(station.clone());
        decoding.set_station(station.clone());
        eprintln!(
            "station: {}{}",
            if s.station.call.is_empty() { "no callsign yet: set one in the web UI".to_string() } else { s.station.call.clone() },
            if s.station.grid.is_empty() { String::new() } else { format!(" {}", s.station.grid) },
        );

        let (decode_tx, decode_rx) = mpsc::channel::<DecodeMsg>();
        let decoder = std::thread::Builder::new()
            .name("decoder".into())
            .spawn(move || {
                for msg in decode_rx {
                    match msg {
                        DecodeMsg::Audio(c) => decoding.push(c),
                        DecodeMsg::Restart => decoding.restart(),
                        DecodeMsg::Configure(c) => decoding.configure(c),
                        DecodeMsg::Stop => break,
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        let shared = Arc::new(Shared {
            settings,
            web,
            station,
            utc,
            decode: decode_tx,
            status: Mutex::new(Status::default()),
            #[cfg(feature = "pskreporter")]
            psk: Mutex::new(None),
            opts,
        });
        #[cfg(feature = "pskreporter")]
        shared.set_psk(&s);
        let (sup_tx, sup_rx) = mpsc::channel();
        shared.web.set_settings_control(Arc::new(Control { shared: shared.clone(), supervisor: sup_tx.clone() }));
        shared.publish();
        let (sh, me) = (shared.clone(), sup_tx.clone());
        std::thread::Builder::new()
            .name("supervisor".into())
            .spawn(move || supervise(sh, sup_rx, me))
            .map_err(|e| e.to_string())?;
        let _ = sup_tx.send(SupMsg::Build(Box::new(s)));
        Ok(Server { shared, supervisor: sup_tx, decoder: Some(decoder) })
    }

    /// Where the web UI is served.
    pub fn web_addr(&self) -> std::net::SocketAddr {
        self.shared.web.local_addr()
    }

    /// The web server (to attach more to it).
    pub fn web(&self) -> &WebServer {
        &self.shared.web
    }

    pub fn station(&self) -> &Station {
        &self.shared.station
    }

    /// How the radio stack is doing.
    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    /// The settings in effect.
    pub fn settings(&self) -> Settings {
        self.shared.settings.lock().unwrap().settings().clone()
    }

    /// Take new settings: check them, save them, and put them into effect. Callsign and grid
    /// are refused mid-QSO, as from the web UI. Returns notes on anything that only takes
    /// effect after a restart.
    pub fn apply(&self, new: Settings) -> Result<Vec<String>, Vec<FieldError>> {
        apply(&self.shared, &self.supervisor, new)
    }

    /// Stop: halt any transmission, unkey, close the radio, and finish decoding.
    pub fn stop(mut self) {
        self.shared.station.halt();
        let (done_tx, done) = mpsc::channel();
        if self.supervisor.send(SupMsg::Stop(done_tx)).is_ok() {
            let _ = done.recv_timeout(Duration::from_secs(10));
        }
        #[cfg(feature = "pskreporter")]
        {
            *self.shared.psk.lock().unwrap() = None;
        }
        // Told to stop, not left to notice every sender is gone: the web server keeps one
        // (through the settings menu's control) for as long as the process runs.
        let _ = self.shared.decode.send(DecodeMsg::Stop);
        if let Some(d) = self.decoder.take() {
            let _ = d.join();
        }
    }
}

/// Put new settings into effect: [`Server::apply`].
fn apply(sh: &Shared, supervisor: &mpsc::Sender<SupMsg>, mut new: Settings) -> Result<Vec<String>, Vec<FieldError>> {
    new.normalise();
    new.validate()?;
    let old = sh.settings.lock().unwrap().settings().clone();
    if (&old.station.call, &old.station.grid) != (&new.station.call, &new.station.grid) {
        // The station keeps them in the settings file itself (through its identity hook).
        sh.station
            .set_identity(&new.station.call, &new.station.grid)
            .map_err(|e| vec![FieldError { section: "station", field: "call", message: e }])?;
    }
    sh.settings.lock().unwrap().update(new.clone())?;
    let mut notes = Vec::new();
    if old.transmit.hold_tx != new.transmit.hold_tx {
        sh.station.set_hold_tx(new.transmit.hold_tx);
    }
    if DecodeConfig::from_settings(&old) != DecodeConfig::from_settings(&new) {
        let _ = sh.decode.send(DecodeMsg::Configure(DecodeConfig::from_settings(&new)));
    }
    #[cfg(feature = "pskreporter")]
    if (old.pskreporter.query, old.pskreporter.minutes) != (new.pskreporter.query, new.pskreporter.minutes) {
        sh.set_psk(&new);
    }
    if stack_settings(&old) != stack_settings(&new) {
        let _ = supervisor.send(SupMsg::Build(Box::new(new.clone())));
    }
    if old.web.listen != new.web.listen {
        notes.push("[web] listen takes effect when the server is restarted".into());
    }
    sh.publish();
    Ok(notes)
}

/// The settings menu's requests, from the web server.
struct Control {
    shared: Arc<Shared>,
    supervisor: mpsc::Sender<SupMsg>,
}

impl crate::web::SettingsControl for Control {
    fn save(&self, sent: &serde_json::Value) -> Result<Vec<String>, Vec<FieldError>> {
        let current = self.shared.settings.lock().unwrap().settings().clone();
        apply(&self.shared, &self.supervisor, current.with_changes(sent)?)
    }

    fn devices(&self) -> serde_json::Value {
        #[cfg(feature = "soundcard")]
        {
            use crate::audio::soundcard::{input_devices, output_devices};
            let list = |l: Result<Vec<crate::audio::soundcard::DeviceInfo>, _>| -> Vec<serde_json::Value> {
                l.unwrap_or_default().into_iter().map(|d| serde_json::json!({ "name": d.name, "default": d.is_default })).collect()
            };
            serde_json::json!({ "inputs": list(input_devices()), "outputs": list(output_devices()) })
        }
        #[cfg(not(feature = "soundcard"))]
        serde_json::json!({ "inputs": [], "outputs": [] })
    }
}

/// The radio stack now up.
#[derive(Default)]
struct Stack {
    audio: Option<AudioThread>,
    icom: Option<Icom>,
}

/// Build and rebuild the radio stack, as settings change and parts fail.
fn supervise(sh: Arc<Shared>, rx: mpsc::Receiver<SupMsg>, me: mpsc::Sender<SupMsg>) {
    let mut settings: Option<Settings> = None;
    let mut stack = Stack::default();
    let mut gen = 0u64;
    // When to try the whole stack again, or only the transmitter.
    let mut retry_radio: Option<Instant> = None;
    let mut retry_tx: Option<Instant> = None;
    loop {
        let next = [retry_radio, retry_tx].into_iter().flatten().min();
        let msg = match next {
            Some(t) => rx.recv_timeout(t.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match msg {
            Ok(SupMsg::Build(s)) => {
                take_down(&sh, &mut stack);
                gen += 1;
                (retry_radio, retry_tx) = build(&sh, &s, &mut stack, gen, &me);
                settings = Some(*s);
            }
            Ok(SupMsg::AudioEnded(g, why)) if g == gen => {
                take_down(&sh, &mut stack);
                let again = sh.opts.retry.as_secs();
                sh.set_status(|st| {
                    st.radio = Part::Error(format!("{why}; trying again in {again} s"));
                    st.transmit = Part::Off;
                });
                retry_radio = Some(Instant::now() + sh.opts.retry);
                retry_tx = None;
            }
            Ok(SupMsg::AudioEnded(..)) => {} // a stack already taken down
            Ok(SupMsg::Stop(done)) => {
                take_down(&sh, &mut stack);
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                let Some(s) = &settings else { continue };
                let now = Instant::now();
                if retry_radio.is_some_and(|t| t <= now) {
                    take_down(&sh, &mut stack);
                    gen += 1;
                    (retry_radio, retry_tx) = build(&sh, s, &mut stack, gen, &me);
                } else if retry_tx.is_some_and(|t| t <= now) {
                    retry_tx = build_transmit(&sh, s, &stack);
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                take_down(&sh, &mut stack);
                return;
            }
        }
    }
}

/// Close everything the stack has open, the transmitter first so the radio is unkeyed before
/// its connection goes.
fn take_down(sh: &Shared, stack: &mut Stack) {
    sh.station.detach_runner();
    sh.station.detach_rig();
    if let Some(a) = stack.audio.take() {
        a.stop();
    }
    stack.icom = None;
    sh.station.clear_dial();
    let _ = sh.decode.send(DecodeMsg::Restart);
}

/// Open the audio source (and the radio), then the transmitter. Returns when to try again:
/// the whole stack, or only the transmitter.
fn build(sh: &Arc<Shared>, s: &Settings, stack: &mut Stack, gen: u64, me: &mpsc::Sender<SupMsg>) -> (Option<Instant>, Option<Instant>) {
    let what = match s.radio.source {
        crate::settings::Source::File => format!("file {}", s.radio.file),
        src => format!("{} {}", src.name(), s.radio.host).trim().to_string(),
    };
    sh.set_status(|st| st.radio = Part::Connecting(what));
    let (src, icom) = match open_source(&s.radio, system_now()) {
        Ok(x) => x,
        Err(e) => {
            let again = sh.opts.retry.as_secs();
            sh.set_status(|st| {
                st.radio = Part::Error(format!("{e}; trying again in {again} s"));
                st.transmit = Part::Off;
            });
            return (Some(Instant::now() + sh.opts.retry), None);
        }
    };
    // Audio to the waterfall (stamped in corrected UTC, so its slot lines match the decoder's)
    // and on to the decoder, on a thread of its own: a decoder pass holds its thread for up to
    // a second at each slot mark, and the waterfall must not stall for that.
    let (web, utc, decode) = (sh.web.clone(), sh.utc.clone(), sh.decode.clone());
    let mut waterfall = Waterfall::new(Default::default());
    let me = me.clone();
    let audio = AudioThread::spawn(
        src,
        move |c| {
            for row in waterfall.push(&c.samples, utc.system_to_utc(c.time)) {
                web.send_row(&row);
            }
            let _ = decode.send(DecodeMsg::Audio(c));
        },
        move |why| {
            let _ = me.send(SupMsg::AudioEnded(gen, why));
        },
    );
    let heard = audio.describe().to_string();
    sh.set_status(|st| st.radio = Part::Ok(format!("listening to {heard}")));
    stack.audio = Some(audio);
    stack.icom = icom;
    if let Some(hz) = fixed_dial(&s.radio) {
        sh.station.set_fixed_dial(hz);
    }
    (None, build_transmit(sh, s, stack))
}

/// Open the transmitter and rig control. Returns when to try again, if it failed.
fn build_transmit(sh: &Shared, s: &Settings, stack: &Stack) -> Option<Instant> {
    let icom = stack.icom.as_ref();
    let fail = |e: String| {
        let again = sh.opts.retry.as_secs();
        sh.set_status(|st| st.transmit = Part::Error(format!("{e}; trying again in {again} s")));
        Some(Instant::now() + sh.opts.retry)
    };
    let rig = match open_rig(&s.transmit, icom) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let tx = match open_transmitter(&s.transmit, icom) {
        Ok(t) => t,
        Err(e) => return fail(e),
    };
    // The dial is polled so the radio's knob shows up.
    if let Some(rig) = rig {
        sh.station.attach_rig(rig, Duration::from_secs(1));
    }
    let Some(tx) = tx else {
        sh.set_status(|st| st.transmit = Part::Off);
        return None;
    };
    let what = tx.describe();
    let latency = tx.latency;
    // Auto drive waits, after each change of level, for the radio's buffered audio to go out
    // and its meters to follow.
    sh.station.set_auto_drive_settle(Duration::from_secs_f64(0.35 + latency));
    let defaults = TxConfig::default();
    let cfg = TxConfig { level: sh.station.tx_level(), audio_offset: defaults.audio_offset - latency, ..defaults };
    let sched = TxScheduler::new(cfg, sh.station.source(), tx.sink, tx.ptt);
    sh.station.attach_runner(TxRunner::spawn(sched, sh.utc.clock()));
    sh.set_status(|st| st.transmit = Part::Ok(what));
    None
}
