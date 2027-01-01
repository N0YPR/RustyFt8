// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The station: what the operator controls, tying the QSO engine to the transmitter.
//!
//! A [`Station`] owns the [`QsoEngine`], the RX/TX audio frequencies and the **Enable TX**
//! switch, and is the [`TxSource`] the [`TxScheduler`](crate::tx::TxScheduler) asks before each
//! slot. A user interface (the websocket, in [`web`](crate::web)) drives it with commands and
//! hears back through a callback of [`StationEvent`]s. It has no network code of its own.
//!
//! Two ways to transmit, never at once:
//!
//! * **Raw:** [`transmit`](Station::transmit) queues a message of your own, once or every slot
//!   of one parity. Queuing one stops the QSO engine's transmitting.
//! * **QSO engine:** [`answer`](Station::answer) a decode or [`call_cq`](Station::call_cq), and
//!   the engine sequences the QSO from the decodes. Either cancels a queued raw message.
//!
//! Nothing goes out without a callsign ([`set_identity`](Station::set_identity), which a UI
//! can set, and which is saved when a path is given) or unless Enable TX is on. [`answer`](Station::answer) and
//! [`call_cq`](Station::call_cq) turn it on, as double-clicking a decode or pressing CQ does in
//! WSJT-X; a raw message needs [`enable_tx`](Station::enable_tx) as well. Turning Enable TX off
//! lets the current transmission finish; [`halt`](Station::halt) cuts it short and unkeys.
//!
//! The transmit level (drive) can be changed at any time, at once even while a tone is going
//! out, and is remembered per band. With a radio that reports its meters (an Icom by CI-V),
//! they are read several times a second and [`auto_drive`](Station::auto_drive) finds the level
//! from them; with any other radio there are no meters and nothing is set automatically.

use crate::qso::{Progress, QsoConfig, QsoEngine, QsoEvent, QsoRecord, Rx};
use crate::drive::{self, DriveLevels, Limit, Point, Step, Sweep, SweepConfig};
use crate::rig::{MeterKind, MeterReading, RigControl};
use crate::tx::{ft8_waveform, TxEvent, TxRequest, TxRunner, TxSource};
use rustyft8::{Decoder, Params};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// Slot length, seconds.
const PERIOD: f64 = 15.0;

/// Which slots a raw transmission goes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotChoice {
    /// :00 and :30.
    Even,
    /// :15 and :45.
    Odd,
    /// Whichever comes next (and, when repeating, that parity from then on).
    Next,
}

/// A raw transmission queued with [`Station::transmit`].
#[derive(Clone, Debug, PartialEq)]
pub struct RawTx {
    pub message: String,
    /// Audio frequency of tone 0, Hz; `None` for the current TX frequency.
    pub freq: Option<f32>,
    pub slots: SlotChoice,
    /// Send every slot of that parity until stopped, rather than once.
    pub repeat: bool,
}

/// Everything a UI shows about the QSO.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
pub struct QsoState {
    pub my_call: String,
    pub my_grid: String,
    /// `calling` (CQ, or idle), `replying`, `report`, `roger_report`, `rogers` or `signoff`.
    pub progress: &'static str,
    /// The station being worked; empty when none.
    pub partner: String,
    /// True while calling CQ and nobody has answered yet.
    pub calling_cq: bool,
    /// Tx1..Tx6 as WSJT-X generates them for the current partner.
    pub messages: [String; 6],
    /// Which of them is queued next (1..6).
    pub tx_number: u8,
    /// Slots the engine transmits in: `even` or `odd`.
    pub parity: &'static str,
    /// A raw message is queued, and the engine is not transmitting.
    pub raw: Option<String>,
}

/// Drop `shared` once the thread that also holds it has let go (it checks every 50 ms), so
/// what it owns is closed by the time this returns; after 3 s, drop it anyway.
fn release<T>(shared: Arc<T>) {
    let t = std::time::Instant::now();
    while Arc::strong_count(&shared) > 1 && t.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(shared);
}

/// Keeps a new callsign and grid: [`Station::on_identity`].
type IdentityHook = Arc<dyn Fn(&str, &str) -> Result<(), String> + Send + Sync>;

/// Everything about the station a UI shows, in one piece.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
pub struct StationState {
    /// RX audio frequency, Hz.
    pub rx: u32,
    /// TX audio frequency, Hz.
    pub tx: u32,
    /// The Enable TX switch.
    pub tx_enable: bool,
    /// Hold TX frequency: answering a station moves RX onto it but leaves TX where it is
    /// (WSJT-X's "Hold Tx Freq").
    pub hold_tx: bool,
    /// Keyed now by this server (from keying PTT until it is released), a tone included.
    pub transmitting: bool,
    /// The message going out now; `None` when not transmitting, or sending a tone.
    pub tx_msg: Option<String>,
    /// Sending a steady tone for setting drive level ([`Station::tone`]).
    pub tone: bool,
    /// The radio is running its own antenna-tuner cycle ([`Station::atu_tune`]).
    pub atu_tuning: bool,
    /// The radio's dial frequency, Hz: read from rig control (and kept up to date when the
    /// knob is turned), or the frequency a network receiver was started on; `None` if unknown.
    pub dial: Option<u64>,
    /// Rig control is attached: the dial can be changed ([`Station::set_dial`]) and the
    /// radio's tuner started ([`Station::atu_tune`]).
    pub rig_control: bool,
    /// Transmitting is possible: a transmitter is attached and a callsign is set.
    pub can_transmit: bool,
    /// The transmit level, a fraction of full scale ([`Station::set_tx_level`]).
    pub tx_level: f32,
    /// The meters the radio reports, read several times a second and sent as
    /// [`StationEvent::Meters`]; empty when it reports none.
    pub meters: Vec<MeterKind>,
    /// [`Station::auto_drive`] is possible: a transmitter, and a radio that reports output
    /// power or ALC.
    pub can_auto_drive: bool,
    /// Automatic drive setting: running, and how the last one ended.
    pub auto_drive: AutoDrive,
    pub qso: QsoState,
}

/// The state of [`Station::auto_drive`].
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
pub struct AutoDrive {
    pub running: bool,
    /// How the last run ended, for the operator ("Drive set to -9 dB: ALC rose at -7 dB").
    pub result: Option<String>,
}

/// What a station tells its UI.
#[derive(Clone, Debug, PartialEq)]
// The state is the big one and the most frequent; boxing it would only add an allocation.
#[allow(clippy::large_enum_variant)]
pub enum StationEvent {
    /// Something in the station's state changed: the frequencies (set by a UI, or the engine
    /// moving TX), Enable TX, transmitting, or the QSO.
    State(StationState),
    /// A transmission (or tone) could not be made, or failed part way; the reason. Everything
    /// else about transmitting is in the state.
    TxFailed(String),
    /// A QSO was completed and should be logged.
    Logged(QsoRecord),
    /// The radio's meters, read just now (only from a radio that reports them).
    Meters(Vec<MeterReading>),
}

type Emit = Arc<dyn Fn(StationEvent) + Send + Sync>;
type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

struct Inner {
    engine: QsoEngine,
    freqs: (u32, u32),
    enabled: bool,
    raw: Option<RawTx>,
    /// The transmission keyed now, if any: (slot, message, freq).
    current: Option<(f64, String, f32)>,
    tone: bool,
    atu_tuning: bool,
    runner: Option<Arc<TxRunner>>,
    /// Bumped whenever the runner or the rig is attached or detached: each one's thread stops
    /// once it is no longer the current one.
    runner_gen: u64,
    rig_gen: u64,
    dial: Option<u64>,
    /// Rig control, if any. Its own lock: rig I/O never holds up the station.
    rig: Option<Arc<Mutex<Box<dyn RigControl>>>>,
    /// Told of each new callsign and grid from [`set_identity`](Station::set_identity), to
    /// keep them (in the settings file).
    identity_hook: Option<IdentityHook>,
    /// The transmit level now, and the level remembered for each band.
    tx_level: f32,
    drive: DriveLevels,
    drive_file: Option<PathBuf>,
    /// The meters the radio reports.
    meter_kinds: Vec<MeterKind>,
    auto: AutoDrive,
    /// Set by `halt` to stop an automatic drive run.
    auto_stop: Arc<AtomicBool>,
    /// How long auto drive waits after each level change before reading the meters.
    auto_settle: Duration,
    /// The state last reported, to report only changes.
    last: Option<StationState>,
}

/// The operator's station. Cheap to clone; all clones are the same station.
#[derive(Clone)]
pub struct Station {
    inner: Arc<Mutex<Inner>>,
    emit: Emit,
    clock: Clock,
}

impl Station {
    /// A station for `cfg.my_call` and `cfg.my_grid` (either may be empty: nothing is
    /// transmitted until a callsign is set), reporting through `emit`, with `clock` giving
    /// corrected UTC (Unix seconds). An invalid callsign or grid is an error.
    pub fn new(
        cfg: QsoConfig,
        emit: impl Fn(StationEvent) + Send + Sync + 'static,
        clock: impl Fn() -> f64 + Send + Sync + 'static,
    ) -> Result<Station, String> {
        let (call, grid) = check_identity(&cfg.my_call, &cfg.my_grid)?;
        let cfg = QsoConfig { my_grid: grid, ..cfg };
        let tx = cfg.tx_freq.round().max(0.0) as u32;
        let engine = QsoEngine::new(QsoConfig { my_call: call, ..cfg });
        let st = Station {
            inner: Arc::new(Mutex::new(Inner {
                engine,
                freqs: (tx, tx),
                enabled: false,
                raw: None,
                current: None,
                tone: false,
                atu_tuning: false,
                runner: None,
                runner_gen: 0,
                rig_gen: 0,
                dial: None,
                rig: None,
                identity_hook: None,
                tx_level: 0.5,
                drive: DriveLevels::default(),
                drive_file: None,
                meter_kinds: Vec::new(),
                auto: AutoDrive::default(),
                auto_stop: Arc::new(AtomicBool::new(false)),
                auto_settle: Duration::from_millis(600),
                last: None,
            })),
            emit: Arc::new(emit),
            clock: Arc::new(clock),
        };
        st.with(|_| {});
        Ok(st)
    }

    /// Hand over the runner driving this station's scheduler: needed for [`halt`](Self::halt)
    /// to cut a transmission short, and for transmissions to be reported.
    ///
    /// Replaces (and so stops) a runner attached before.
    pub fn attach_runner(&self, runner: TxRunner) {
        self.detach_runner();
        let runner = Arc::new(runner);
        let (level, gen) = self.with(|i| {
            i.runner = Some(runner.clone());
            i.runner_gen += 1;
            (i.tx_level, i.runner_gen)
        });
        runner.set_level(level);
        // Forward the runner's events until it is detached or the station is gone. This thread
        // holds the station only weakly, so dropping every clone of it lets the runner go too
        // (which unkeys).
        let weak: Weak<Mutex<Inner>> = Arc::downgrade(&self.inner);
        let (emit, clock) = (self.emit.clone(), self.clock.clone());
        std::thread::Builder::new()
            .name("station-tx-events".into())
            .spawn(move || loop {
                let ev = runner.next_event(Duration::from_millis(50));
                let Some(inner) = weak.upgrade() else { return };
                if inner.lock().unwrap().runner_gen != gen {
                    return;
                }
                if let Some(ev) = ev {
                    Station { inner, emit: emit.clone(), clock: clock.clone() }.on_tx_event(ev);
                }
            })
            .expect("spawn station thread");
    }

    /// Stop transmitting through the attached runner and let it go: what it was sending is cut,
    /// Enable TX goes off, and by the time this returns the radio is unkeyed and the runner's
    /// audio output and PTT are closed (so a new connection to the same radio can be made).
    /// Nothing can transmit until another runner is attached.
    pub fn detach_runner(&self) {
        let runner = self.with(|i| {
            let r = i.runner.take()?;
            i.runner_gen += 1;
            i.auto_stop.store(true, Ordering::SeqCst);
            i.enabled = false;
            i.raw = None;
            i.engine.stop_tx();
            i.current = None;
            i.tone = false;
            Some(r)
        });
        if let Some(r) = runner {
            r.halt();
            release(r);
        }
    }

    /// Report a dial frequency that cannot be changed from here (a network receiver's).
    pub fn set_fixed_dial(&self, hz: f64) {
        self.with(|i| i.dial = Some(hz.round().max(0.0) as u64));
    }

    /// Hand over rig control. The dial is read now and every `poll` after that, so turning
    /// the radio's knob shows up; [`set_dial`](Self::set_dial) and
    /// [`atu_tune`](Self::atu_tune) go through it. Give it a connection of its own, not the
    /// one keying PTT, so a slow read can never delay keying.
    ///
    /// A rig that reports meters has them read every [`METER_POLL`] as well, each reading
    /// sent as [`StationEvent::Meters`].
    ///
    /// Replaces (and so stops polling) a rig attached before.
    pub fn attach_rig(&self, rig: Box<dyn RigControl>, poll: Duration) {
        self.detach_rig();
        let kinds = rig.meter_kinds();
        let ctl = Arc::new(Mutex::new(rig));
        let gen = self.with(|i| {
            i.rig = Some(ctl.clone());
            i.meter_kinds = kinds.clone();
            i.rig_gen += 1;
            i.rig_gen
        });
        self.read_dial(&ctl);
        let weak: Weak<Mutex<Inner>> = Arc::downgrade(&self.inner);
        let (emit, clock) = (self.emit.clone(), self.clock.clone());
        let tick = if kinds.is_empty() { poll } else { METER_POLL.min(poll) };
        std::thread::Builder::new()
            .name("station-rig".into())
            .spawn(move || {
                let mut since_dial = Duration::ZERO;
                let mut last: Option<Vec<MeterReading>> = None;
                loop {
                    // Sleep in short steps, so a detach is noticed soon.
                    let mut slept = Duration::ZERO;
                    while slept < tick {
                        let step = Duration::from_millis(50).min(tick - slept);
                        std::thread::sleep(step);
                        slept += step;
                        match weak.upgrade() {
                            Some(inner) if inner.lock().unwrap().rig_gen == gen => {}
                            _ => return,
                        }
                    }
                    let Some(inner) = weak.upgrade() else { return };
                    let st = Station { inner, emit: emit.clone(), clock: clock.clone() };
                    since_dial += tick;
                    if since_dial >= poll {
                        since_dial = Duration::ZERO;
                        st.read_dial(&ctl);
                    }
                    if !kinds.is_empty() {
                        if let Ok(m) = ctl.lock().unwrap().meters() {
                            if last.as_ref() != Some(&m) {
                                (st.emit)(StationEvent::Meters(m.clone()));
                                last = Some(m);
                            }
                        }
                    }
                }
            })
            .expect("spawn dial thread");
    }

    /// Let go of rig control: the dial becomes unknown and the meters go. By the time this
    /// returns the rig is no longer polled and its connection is closed.
    pub fn detach_rig(&self) {
        let ctl = self.with(|i| {
            let c = i.rig.take()?;
            i.rig_gen += 1;
            i.meter_kinds.clear();
            i.dial = None;
            i.atu_tuning = false;
            Some(c)
        });
        if let Some(c) = ctl {
            release(c);
        }
    }

    /// Forget the dial frequency (a receiver that is gone).
    pub fn clear_dial(&self) {
        self.with(|i| i.dial = None);
    }

    /// Tune the radio's dial, Hz, and report what it reads back. Needs rig control.
    pub fn set_dial(&self, hz: f64) -> Result<(), String> {
        if !hz.is_finite() || hz <= 0.0 {
            return Err(format!("{hz} Hz is not a dial frequency"));
        }
        let ctl = self.inner.lock().unwrap().rig.clone().ok_or("no rig control: the radio's dial cannot be changed from here")?;
        ctl.lock().unwrap().set_dial(hz).map_err(|e| e.to_string())?;
        let before = self.state();
        self.read_dial(&ctl);
        // Answer even when nothing changed, so the UI that asked hears back.
        let after = self.state();
        if after == before {
            (self.emit)(StationEvent::State(after));
        }
        Ok(())
    }

    fn read_dial(&self, ctl: &Mutex<Box<dyn RigControl>>) {
        // Read without holding the station, then record. A failed read keeps the last value.
        // On a new band, the level remembered for it comes back.
        if let Ok(hz) = ctl.lock().unwrap().dial() {
            let to = self.with(|i| {
                let was = drive::band_of(i.dial);
                i.dial = Some(hz.round().max(0.0) as u64);
                let band = drive::band_of(i.dial);
                let level = i.drive.get(band).filter(|&l| band != was && l != i.tx_level)?;
                i.tx_level = level;
                Some((i.runner.clone(), level))
            });
            if let Some((Some(r), level)) = to {
                r.set_level(level);
            }
        }
    }

    /// The [`TxSource`] for this station's [`TxScheduler`](crate::tx::TxScheduler).
    pub fn source(&self) -> Box<dyn TxSource> {
        let st = self.clone();
        Box::new(move |slot: f64| st.tx_for_slot(slot))
    }

    // ---- queries -------------------------------------------------------------------------

    pub fn tx_enabled(&self) -> bool {
        self.inner.lock().unwrap().enabled
    }

    /// True from keying until unkeying.
    pub fn transmitting(&self) -> bool {
        self.inner.lock().unwrap().current.is_some()
    }

    pub fn freqs(&self) -> (u32, u32) {
        self.inner.lock().unwrap().freqs
    }

    pub fn qso_state(&self) -> QsoState {
        qso_state(&self.inner.lock().unwrap())
    }

    /// Own callsign (empty if not set).
    pub fn my_call(&self) -> String {
        self.inner.lock().unwrap().engine.config().my_call.clone()
    }

    /// Own grid (empty if not set).
    pub fn my_grid(&self) -> String {
        self.inner.lock().unwrap().engine.config().my_grid.clone()
    }

    /// Call `keep(call, grid)` whenever [`set_identity`](Self::set_identity) changes them, to
    /// keep them for next time (the server saves them in its settings file). An error it
    /// returns is reported to whoever set them; the new identity is in use either way.
    pub fn on_identity(&self, keep: impl Fn(&str, &str) -> Result<(), String> + Send + Sync + 'static) {
        self.inner.lock().unwrap().identity_hook = Some(Arc::new(keep));
    }

    /// Set own callsign and grid (grid may be empty), as entered in a UI. Takes effect at once
    /// for the QSO engine, the decoder's a-priori decoding and distances, and is kept through
    /// [`on_identity`](Self::on_identity). Refused mid-QSO: while transmitting, with Enable TX
    /// on, or with a partner.
    pub fn set_identity(&self, call: &str, grid: &str) -> Result<(), String> {
        let (call, grid) = check_identity(call, grid)?;
        let keep = {
            let i = self.inner.lock().unwrap();
            if i.current.is_some() || i.atu_tuning {
                return Err("transmitting: halt first, then change the callsign".into());
            }
            if i.enabled {
                return Err("turn Enable TX off first, then change the callsign".into());
            }
            if !i.engine.dx_call().is_empty() {
                return Err(format!("in a QSO with {}: finish or abort it first", i.engine.dx_call()));
            }
            i.identity_hook.clone()
        };
        self.with(|i| i.engine.set_identity(&call, &grid));
        if let Some(keep) = keep {
            keep(&call, &grid).map_err(|e| format!("set, but not saved: {e}"))?;
        }
        Ok(())
    }

    fn need_call(&self) -> Result<(), String> {
        if self.my_call().is_empty() {
            return Err("set your callsign first".into());
        }
        Ok(())
    }

    /// The whole state, as [`StationEvent::State`] reports it.
    pub fn state(&self) -> StationState {
        station_state(&self.inner.lock().unwrap())
    }

    // ---- commands ------------------------------------------------------------------------

    /// Switch Enable TX. Off lets a transmission in progress finish; see [`halt`](Self::halt).
    /// Turning it on needs a callsign.
    pub fn enable_tx(&self, on: bool) -> Result<(), String> {
        if on {
            self.need_call()?;
        }
        self.with(|i| {
            i.enabled = on;
            if i.raw.is_none() {
                if on {
                    i.engine.enable_tx();
                } else {
                    i.engine.stop_tx();
                }
            }
        });
        Ok(())
    }

    /// Stop now: cut the audio, unkey, turn Enable TX off and drop any queued raw message.
    pub fn halt(&self) {
        let runner = self.with(|i| {
            i.auto_stop.store(true, Ordering::SeqCst);
            i.enabled = false;
            i.raw = None;
            i.engine.stop_tx();
            i.runner.clone()
        });
        if let Some(r) = runner {
            r.halt();
        }
    }

    /// Set the RX and/or TX audio frequency, Hz (rounded, limited to 0..=5000).
    pub fn set_freqs(&self, rx: Option<f64>, tx: Option<f64>) {
        let clamp = |v: f64| v.round().clamp(0.0, 5000.0) as u32;
        let before = self.state();
        self.with(|i| {
            if let Some(v) = rx.filter(|v| v.is_finite()) {
                i.freqs.0 = clamp(v);
                i.engine.set_rx_freq(i.freqs.0 as f32);
            }
            if let Some(v) = tx.filter(|v| v.is_finite()) {
                i.freqs.1 = clamp(v);
                i.engine.set_tx_freq(i.freqs.1 as f32);
            }
        });
        // Answer even when nothing changed, so the UI that asked hears back.
        let after = self.state();
        if after == before {
            (self.emit)(StationEvent::State(after));
        }
    }

    /// Queue a raw transmission, replacing any other and stopping the QSO engine's. It goes
    /// out once Enable TX is on. Refused if the message would not go out as written.
    pub fn transmit(&self, tx: RawTx) -> Result<(), String> {
        self.need_call()?;
        let freq = tx.freq.unwrap_or(self.freqs().1 as f32);
        ft8_waveform(&tx.message, freq).map_err(|e| e.to_string())?;
        self.with(|i| {
            i.engine.stop_tx();
            i.raw = Some(RawTx { message: tx.message.to_uppercase(), freq: Some(freq), ..tx });
        });
        Ok(())
    }

    /// Answer a decode (a CQ, a call to us, or a message to someone else), as double-clicking
    /// it does in WSJT-X: the engine queues the right reply and Enable TX goes on.
    pub fn answer(&self, rx: &Rx) -> Result<(), String> {
        self.need_call()?;
        self.with(|i| {
            i.raw = None;
            let ev = i.engine.start_qso(rx);
            i.enabled = i.engine.tx_enabled();
            ev
        });
        Ok(())
    }

    /// Call CQ in the given slots (`Next`: whichever comes next), Enable TX on.
    pub fn call_cq(&self, slots: SlotChoice) -> Result<(), String> {
        self.need_call()?;
        let parity = match slots {
            SlotChoice::Even => 0,
            SlotChoice::Odd => 1,
            SlotChoice::Next => {
                // The next slot that can still be started on time.
                let next = (((self.clock)() + 1.0) / PERIOD).ceil();
                (next as i64 & 1) as usize
            }
        };
        self.with(|i| {
            i.raw = None;
            i.engine.call_cq(parity);
            i.enabled = i.engine.tx_enabled();
        });
        Ok(())
    }

    /// Hold the TX frequency (WSJT-X's "Hold Tx Freq"): answering a station moves RX onto it
    /// but TX stays where it is. Off, TX follows the station answered.
    pub fn set_hold_tx(&self, on: bool) {
        self.with(|i| i.engine.config_mut().hold_tx_freq = on);
    }

    /// Start or stop a tone, for setting the drive level (WSJT-X's Tune): key the radio now
    /// and send a steady tone at the TX frequency. Independent of Enable TX; cuts short a
    /// transmission in progress; stops by itself after
    /// [`TxConfig::tone_max`](crate::tx::TxConfig::tone_max), or on [`halt`](Self::halt).
    pub fn tone(&self, on: bool) -> Result<(), String> {
        let (runner, freq, atu) = {
            let i = self.inner.lock().unwrap();
            (i.runner.clone(), i.freqs.1 as f32, i.atu_tuning)
        };
        let runner = runner.ok_or("no transmitter is attached")?;
        if on {
            self.need_call()?;
        }
        if on && atu {
            return Err("the radio's tuner is running".into());
        }
        runner.tone(on, freq);
        Ok(())
    }

    /// Start the radio's own antenna-tuner cycle through rig control (Hamlib's `G TUNE`): the
    /// radio keys itself, tunes, and stops when done. `atu_tuning` is reported in the state
    /// from the start until the radio stops transmitting, and no transmission is started
    /// meanwhile. Refused while this server is transmitting, or if the radio cannot do it.
    /// A [`halt`](Self::halt) cannot interrupt the radio's cycle; it ends by itself.
    pub fn atu_tune(&self) -> Result<(), String> {
        self.need_call()?;
        let rig = self.inner.lock().unwrap().rig.clone().ok_or("no rig control: start the server with --rigctld to use the radio's tuner")?;
        {
            let i = self.inner.lock().unwrap();
            if i.atu_tuning {
                return Err("the radio's tuner is already running".into());
            }
            if i.current.is_some() {
                return Err("transmitting: halt first, then start the tuner".into());
            }
        }
        self.with(|i| i.atu_tuning = true); // holds off scheduled transmissions from now
        if let Err(e) = rig.lock().unwrap().start_atu_tune() {
            self.with(|i| i.atu_tuning = false);
            return Err(e.to_string());
        }
        // Watch the radio's PTT: done once it has keyed and dropped again (or it never keyed
        // within a few seconds, or a minute has passed in any case).
        let weak: Weak<Mutex<Inner>> = Arc::downgrade(&self.inner);
        let (emit, clock) = (self.emit.clone(), self.clock.clone());
        std::thread::Builder::new()
            .name("station-atu".into())
            .spawn(move || {
                let t0 = std::time::Instant::now();
                let mut keyed = false;
                loop {
                    std::thread::sleep(Duration::from_millis(200));
                    let Some(inner) = weak.upgrade() else { return };
                    let tx = rig.lock().unwrap().transmitting().unwrap_or(false);
                    keyed |= tx;
                    let t = t0.elapsed();
                    if (!tx && (keyed || t > Duration::from_secs(3))) || t > Duration::from_secs(60) {
                        Station { inner, emit: emit.clone(), clock: clock.clone() }.with(|i| i.atu_tuning = false);
                        return;
                    }
                }
            })
            .expect("spawn atu thread");
        Ok(())
    }

    /// Remember drive levels per band in `path` (read now, written on every change). The level
    /// now is `initial` if given (the `--tx-level` option), else the one saved for this band.
    pub fn use_drive_file(&self, path: impl Into<PathBuf>, initial: Option<f32>) {
        let path = path.into();
        let saved = DriveLevels::load(&path);
        let runner = self.with(|i| {
            i.tx_level = initial.or_else(|| saved.get(drive::band_of(i.dial))).unwrap_or(i.tx_level);
            i.drive = saved;
            i.drive_file = Some(path);
            i.runner.clone()
        });
        if let Some(r) = runner {
            r.set_level(self.tx_level());
        }
    }

    /// The transmit level now, fraction of full scale.
    pub fn tx_level(&self) -> f32 {
        self.inner.lock().unwrap().tx_level
    }

    /// Set the transmit level (fraction of full scale, 0..=1): at once for a tone going out,
    /// and for every transmission after. Remembered for the band the dial is on.
    pub fn set_tx_level(&self, level: f32) -> Result<(), String> {
        if !level.is_finite() || !(0.0..=1.0).contains(&level) {
            return Err(format!("level {level} is outside 0..1"));
        }
        let (runner, file, levels) = self.with(|i| {
            i.tx_level = level;
            let band = drive::band_of(i.dial);
            i.drive.set(band, level);
            (i.runner.clone(), i.drive_file.clone(), i.drive.clone())
        });
        if let Some(r) = runner {
            r.set_level(level);
        }
        if let Some(path) = file {
            levels.save(&path).map_err(|e| format!("set, but not saved to {}: {e}", path.display()))?;
        }
        Ok(())
    }

    /// How long [`auto_drive`](Self::auto_drive) waits after each change of level before reading
    /// the meters: long enough for audio the radio has buffered to go out and its meters to
    /// follow.
    pub fn set_auto_drive_settle(&self, settle: Duration) {
        self.inner.lock().unwrap().auto_settle = settle;
    }

    /// Find the drive level from the radio's meters, as an operator does by hand: a steady tone
    /// at the TX frequency, raised in steps from well below full scale until ALC rises from rest
    /// or output power stops rising, then backed off a little ([`Sweep`]). The level found is
    /// set and remembered for the band; `auto_drive` in the state shows it running and how it
    /// ended. [`halt`](Self::halt) stops it, leaving the level as it was. Needs a transmitter
    /// and a radio that reports output power or ALC; refused while transmitting.
    pub fn auto_drive(&self) -> Result<(), String> {
        self.need_call()?;
        let (runner, rig, freq, before, stop, settle) = {
            let i = self.inner.lock().unwrap();
            if !can_auto_drive(&i) {
                return Err("automatic drive needs a radio that reports its output power or ALC (an Icom on the network)".into());
            }
            if i.auto.running {
                return Err("already setting the drive".into());
            }
            if i.current.is_some() || i.atu_tuning {
                return Err("transmitting: halt first, then set the drive".into());
            }
            (i.runner.clone().unwrap(), i.rig.clone().unwrap(), i.freqs.1 as f32, i.tx_level, i.auto_stop.clone(), i.auto_settle)
        };
        stop.store(false, Ordering::SeqCst);
        self.with(|i| i.auto = AutoDrive { running: true, result: None });
        let st = self.clone();
        std::thread::Builder::new()
            .name("station-auto-drive".into())
            .spawn(move || {
                let outcome = st.sweep(&runner, &rig, freq, &stop, settle);
                runner.tone(false, freq);
                // Done only once the radio is unkeyed: the runner stops the tone on its own
                // thread, and reports it (ToneStopped) after releasing PTT.
                let t = std::time::Instant::now();
                while st.inner.lock().unwrap().tone && t.elapsed() < Duration::from_secs(3) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let result = match outcome {
                    Ok((limit_db, chosen_db, why)) => {
                        let _ = st.set_tx_level(drive::db_to_level(chosen_db));
                        match why {
                            Limit::Alc => format!("Drive set to {chosen_db:.0} dB: ALC rose at {limit_db:.0} dB"),
                            Limit::Power => format!("Drive set to {chosen_db:.0} dB: power stopped rising at {limit_db:.0} dB"),
                            Limit::None => "Drive set to full scale: the radio never limited, so its own input level (USB/LAN MOD) may be set low".into(),
                        }
                    }
                    Err(why) => {
                        runner.set_level(before);
                        why
                    }
                };
                st.with(|i| i.auto = AutoDrive { running: false, result: Some(result) });
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The steps of [`auto_drive`](Self::auto_drive): Ok((limit, chosen, why)) in dB, or why it stopped.
    #[allow(clippy::type_complexity)]
    fn sweep(&self, runner: &TxRunner, rig: &Mutex<Box<dyn RigControl>>, freq: f32, stop: &AtomicBool, settle: Duration) -> Result<(f32, f32, Limit), String> {
        let mut sweep = Sweep::new(SweepConfig::default());
        let mut db = sweep.first();
        runner.set_level(drive::db_to_level(db));
        runner.tone(true, freq);
        // The first reading also waits for PTT to switch over.
        std::thread::sleep(settle * 2);
        loop {
            if stop.load(Ordering::SeqCst) {
                return Err("Drive not changed: stopped".into());
            }
            if !self.inner.lock().unwrap().tone {
                return Err("Drive not changed: the tone stopped".into());
            }
            let m = rig.lock().unwrap().meters().map_err(|e| format!("Drive not changed: {e}"))?;
            let read = |k: MeterKind| m.iter().find(|r| r.kind == k).map(|r| r.level);
            match sweep.record(Point { db, power: read(MeterKind::Power), alc: read(MeterKind::Alc) }) {
                Step::Try(next) => {
                    db = next;
                    runner.set_level(drive::db_to_level(db));
                    std::thread::sleep(settle);
                }
                Step::Done { limit_db, chosen_db, why } => return Ok((limit_db, chosen_db, why)),
            }
        }
    }

    /// Queue Tx1..Tx6 next, as WSJT-X's Tx buttons do.
    pub fn set_tx_number(&self, n: u8) {
        self.with(|i| i.engine.set_tx_number(n));
    }

    /// Forget the current QSO and turn Enable TX off.
    pub fn abort(&self) {
        self.with(|i| {
            i.engine.abort();
            i.enabled = false;
        });
    }

    // ---- from the decoder ----------------------------------------------------------------

    /// Decodes from one decoder pass.
    pub fn on_decodes(&self, rx: &[Rx]) {
        self.with(|i| {
            let ev = i.engine.on_decodes(rx);
            if i.raw.is_none() {
                i.enabled = i.engine.tx_enabled();
            }
            ev
        });
    }

    /// Keep the decoder in step with the QSO: own and DX calls and progress for a-priori
    /// decoding, and the RX/TX frequencies. Call before each slot is decoded.
    pub fn apply_to_decoder(&self, decoder: &mut Decoder, params: &mut Params) {
        let i = self.inner.lock().unwrap();
        i.engine.apply_to_decoder(decoder, params);
        params.rx_freq = i.freqs.0 as f32;
        params.tx_freq = i.freqs.1 as f32;
    }

    // ---- internals -----------------------------------------------------------------------

    /// Run `f` on the state, then report what it changed: the state if any of it did, and any
    /// QSOs logged by the engine events `f` returns (a `Vec<QsoEvent>`, or anything else).
    fn with<R: EngineEvents>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let mut out = Vec::new();
        let r;
        {
            let mut i = self.inner.lock().unwrap();
            r = f(&mut i);
            for e in r.events() {
                if let QsoEvent::Logged(rec) = e {
                    out.push(StationEvent::Logged(rec.clone()));
                }
            }
            // The engine moves RX onto the station being worked, and TX too unless told to hold
            // it, as WSJT-X does. Follow it, so the UI and the decoder see the same.
            let erx = i.engine.rx_freq().round() as u32;
            if erx != i.freqs.0 {
                i.freqs.0 = erx;
            }
            let etx = i.engine.tx_freq().round() as u32;
            if etx != i.freqs.1 && i.raw.is_none() {
                i.freqs.1 = etx;
            }
            if let Some(st) = changed(&mut i) {
                out.push(StationEvent::State(st));
            }
        }
        for e in out {
            (self.emit)(e);
        }
        r
    }

    fn tx_for_slot(&self, slot: f64) -> Option<TxRequest> {
        self.with(|i| {
            if !i.enabled || i.atu_tuning || i.engine.config().my_call.is_empty() {
                return (None, Vec::new());
            }
            if let Some(raw) = &mut i.raw {
                let parity = ((slot / PERIOD).floor() as i64 & 1) as usize;
                let ok = match raw.slots {
                    SlotChoice::Even => parity == 0,
                    SlotChoice::Odd => parity == 1,
                    SlotChoice::Next => {
                        if raw.repeat {
                            raw.slots = if parity == 0 { SlotChoice::Even } else { SlotChoice::Odd };
                        }
                        true
                    }
                };
                if !ok {
                    return (None, Vec::new());
                }
                let req = TxRequest { message: raw.message.clone(), freq: raw.freq.unwrap_or(i.freqs.1 as f32) };
                if !raw.repeat {
                    i.raw = None;
                    i.enabled = false; // sent once: done
                }
                return (Some(req), Vec::new());
            }
            let (plan, ev) = i.engine.tx_for_slot(slot);
            i.enabled = i.engine.tx_enabled();
            (plan.map(|p| TxRequest { message: p.message, freq: p.freq }), ev)
        })
        .0
    }

    /// What the transmitter did: a change of state, except a failure, whose reason is told.
    fn on_tx_event(&self, ev: TxEvent) {
        let (failed, state) = {
            let mut i = self.inner.lock().unwrap();
            let failed = match ev {
                TxEvent::Keyed { slot_start, message, freq } => {
                    i.current = Some((slot_start, message, freq));
                    None
                }
                TxEvent::Started { .. } => None,
                TxEvent::Finished { .. } | TxEvent::Halted { .. } => {
                    i.current = None;
                    None
                }
                TxEvent::Failed { error, .. } => {
                    i.current = None;
                    i.tone = false;
                    Some(error)
                }
                TxEvent::ToneStarted { freq } => {
                    i.current = Some(((self.clock)(), String::new(), freq));
                    i.tone = true;
                    None
                }
                TxEvent::ToneStopped { .. } => {
                    i.current = None;
                    i.tone = false;
                    None
                }
            };
            (failed, changed(&mut i))
        };
        if let Some(e) = failed {
            (self.emit)(StationEvent::TxFailed(e));
        }
        if let Some(st) = state {
            (self.emit)(StationEvent::State(st));
        }
    }
}

/// Lets [`Station::with`] report engine events from whatever its closure returns.
trait EngineEvents {
    fn events(&self) -> &[QsoEvent] {
        &[]
    }
}
impl EngineEvents for () {}
impl EngineEvents for Option<Arc<TxRunner>> {}
impl EngineEvents for f32 {}
impl EngineEvents for u64 {}
impl EngineEvents for (f32, u64) {}
impl EngineEvents for Option<Arc<Mutex<Box<dyn RigControl>>>> {}
impl EngineEvents for Option<(Option<Arc<TxRunner>>, f32)> {}
impl EngineEvents for (Option<Arc<TxRunner>>, Option<PathBuf>, DriveLevels) {}
impl EngineEvents for Vec<QsoEvent> {
    fn events(&self) -> &[QsoEvent] {
        self
    }
}
impl<T> EngineEvents for (T, Vec<QsoEvent>) {
    fn events(&self) -> &[QsoEvent] {
        &self.1
    }
}

fn station_state(i: &Inner) -> StationState {
    StationState {
        rx: i.freqs.0,
        tx: i.freqs.1,
        tx_enable: i.enabled,
        hold_tx: i.engine.config().hold_tx_freq,
        transmitting: i.current.is_some(),
        tx_msg: i.current.as_ref().filter(|_| !i.tone).map(|c| c.1.clone()),
        tone: i.tone,
        atu_tuning: i.atu_tuning,
        dial: i.dial,
        rig_control: i.rig.is_some(),
        can_transmit: i.runner.is_some() && !i.engine.config().my_call.is_empty(),
        tx_level: i.tx_level,
        meters: i.meter_kinds.clone(),
        can_auto_drive: can_auto_drive(i),
        auto_drive: i.auto.clone(),
        qso: qso_state(i),
    }
}

/// How often meters are read from a radio that reports them.
pub const METER_POLL: Duration = Duration::from_millis(250);

fn can_auto_drive(i: &Inner) -> bool {
    i.runner.is_some() && i.rig.is_some() && i.meter_kinds.iter().any(|k| matches!(k, MeterKind::Power | MeterKind::Alc))
}

/// The state, if it differs from what was last reported (and remember it).
fn changed(i: &mut Inner) -> Option<StationState> {
    let st = station_state(i);
    if i.last.as_ref() == Some(&st) {
        return None;
    }
    i.last = Some(st.clone());
    Some(st)
}

fn qso_state(i: &Inner) -> QsoState {
    let e = &i.engine;
    let cfg = e.config();
    QsoState {
        my_call: cfg.my_call.clone(),
        my_grid: cfg.my_grid.clone(),
        progress: match e.progress() {
            Progress::Calling => "calling",
            Progress::Replying => "replying",
            Progress::Report => "report",
            Progress::RogerReport => "roger_report",
            Progress::Rogers => "rogers",
            Progress::Signoff => "signoff",
        },
        partner: e.dx_call().to_string(),
        calling_cq: e.calling_cq(),
        messages: e.messages().clone(),
        tx_number: e.current_tx(),
        parity: if e.tx_parity() == 0 { "even" } else { "odd" },
        raw: i.raw.as_ref().map(|r| r.message.clone()),
    }
}

/// Validate and normalise a callsign and grid: both upper-cased; either may be empty; a grid is
/// 4 or 6 characters.
pub fn check_identity(call: &str, grid: &str) -> Result<(String, String), String> {
    let call = call.trim().to_uppercase();
    let grid = grid.trim().to_uppercase();
    if !call.is_empty() && !crate::qso::looks_like_call(&call) {
        return Err(format!("{call:?} is not a callsign"));
    }
    let grid_ok = grid.is_empty()
        || ((grid.len() == 4 || grid.len() == 6)
            && crate::qso::is_grid4(&grid[..4])
            && grid[4..].chars().all(|c| ('A'..='X').contains(&c)));
    if !grid_ok {
        return Err(format!("{grid:?} is not a grid square (4 or 6 characters, e.g. DN70 or DN70LQ)"));
    }
    Ok((call, grid))
}
