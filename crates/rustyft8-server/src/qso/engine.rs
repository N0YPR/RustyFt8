// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! QSO state machine: auto-sequencing, CQ handling and transmit scheduling.
//!
//! The behaviour is modelled on WSJT-X's `MainWindow::auto_sequence`, `processMessage` and
//! `genStdMsgs` (standard FT8 mode, no contest exchanges) but with the state held explicitly
//! instead of in GUI widgets. The engine is pure logic: it never touches audio, a clock or a
//! radio. See the module docs in `qso/mod.rs` for the intended call pattern.

use super::messages::gen_std_msgs;
use super::parse::{base_call, grid_distance_km, is_grid4, looks_like_call, parse, Parsed, Tail};
use rustyft8::ft8::decode::{Decoded, Decoder, Params};

/// WSJT-X `m_QSOProgress`; the numeric values are what the decoder uses for AP (`qso_progress`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Progress {
    /// Calling CQ, or idle.
    Calling = 0,
    /// Answering someone: we have sent our grid (Tx1).
    Replying = 1,
    /// We have sent a signal report (Tx2).
    Report = 2,
    /// We have sent `R` plus a report (Tx3).
    RogerReport = 3,
    /// We have sent `RRR`/`RR73` (Tx4).
    Rogers = 4,
    /// We have sent `73` (Tx5); the QSO is finishing.
    Signoff = 5,
}

/// How to choose among several candidate stations in one batch of decodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Select {
    /// The first one decoded.
    First,
    /// The farthest away (needs a grid in the message; stations without one count as 1 km).
    MaxDistance,
    /// The strongest signal.
    MaxSnr,
    /// The weakest signal.
    MinSnr,
}

/// Engine settings. `Default` gives WSJT-X-like behaviour with manual station selection.
#[derive(Clone)]
pub struct QsoConfig {
    /// Our own callsign, e.g. `"K1ABC"`.
    pub my_call: String,
    /// Own grid (first four characters are sent).
    pub my_grid: String,
    /// Close with `RR73` (true) or `RRR` (false).
    pub send_rr73: bool,
    /// Directed-CQ modifier for Tx6, e.g. `DX` or `POTA`.
    pub cq_modifier: Option<String>,
    /// Keep the TX frequency fixed instead of moving it onto the partner's frequency.
    pub hold_tx_freq: bool,
    /// Initial TX/RX audio frequency (Hz).
    pub tx_freq: f32,
    /// React to decodes automatically. When false the engine only acts on `start_qso`.
    pub auto_seq: bool,
    /// While calling CQ, automatically answer stations that reply (None = wait for a click).
    pub reply_to_my_cq: Option<Select>,
    /// While idle, automatically answer CQs from other stations (None = off).
    pub answer_cqs: Option<Select>,
    /// After a QSO is logged, go back to calling CQ instead of stopping.
    pub continue_cq: bool,
    /// Stop transmitting after this many minutes of sending the same message (WSJT-X watchdog).
    pub watchdog_minutes: u32,
    /// Give up on a QSO after this many consecutive transmissions of the same non-CQ message.
    pub max_repeats: Option<u32>,
    /// An auto-answered CQ is abandoned after this many unanswered calls.
    pub pounce_max_tx: u32,
    /// Frequency window (Hz) for matching 73s to the current QSO.
    pub freq_tolerance: f32,
    /// Another station replying to the partner within this many Hz of our TX stops us.
    pub stop_tolerance: f32,
}

impl Default for QsoConfig {
    fn default() -> Self {
        QsoConfig {
            my_call: String::new(),
            my_grid: String::new(),
            send_rr73: true,
            cq_modifier: None,
            hold_tx_freq: false,
            tx_freq: 1500.0,
            auto_seq: true,
            reply_to_my_cq: Some(Select::First),
            answer_cqs: None,
            continue_cq: false,
            watchdog_minutes: 6,
            max_repeats: Some(8),
            pounce_max_tx: 6,
            freq_tolerance: 25.0,
            stop_tolerance: 50.0,
        }
    }
}

/// One received message with the slot information needed for sequencing.
#[derive(Clone, Debug)]
pub struct Rx {
    /// The decoded message text, e.g. `"CQ K1ABC FN42"`.
    pub text: String,
    /// Signal-to-noise ratio in dB (2500 Hz reference bandwidth).
    pub snr: i32,
    /// Time offset of the signal from the slot's nominal start (s).
    pub dt: f32,
    /// Audio frequency of tone 0 (Hz).
    pub freq: f32,
    /// UTC start of the slot the message was received in (Unix seconds).
    pub slot_start: f64,
}

impl Rx {
    /// Wrap a decode with the UTC start of the slot it came from.
    pub fn from_decoded(d: &Decoded, slot_start: f64) -> Rx {
        Rx { text: d.message.clone(), snr: d.snr, dt: d.dt, freq: d.freq, slot_start }
    }
    /// Slot parity: 0 for :00/:30, 1 for :15/:45.
    pub fn parity(&self) -> usize {
        ((self.slot_start / 15.0).floor() as i64 & 1) as usize
    }
}

/// A transmission the UI should make.
#[derive(Clone, Debug, PartialEq)]
pub struct TxPlan {
    /// The message to transmit, e.g. `"W9XYZ K1ABC -11"`.
    pub message: String,
    /// Audio frequency of tone 0 (Hz).
    pub freq: f32,
    /// UTC start of the slot to transmit in.
    pub slot_start: f64,
    /// Which of Tx1..Tx6 this is.
    pub tx_number: u8,
}

/// A completed QSO, ready to log.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
pub struct QsoRecord {
    /// The station worked.
    pub call: String,
    /// Their 4-character grid, if they sent one.
    pub grid: Option<String>,
    /// The report we sent them (e.g. `"-11"`).
    pub rpt_sent: Option<String>,
    /// The report they sent us (e.g. `"-11"`).
    pub rpt_rcvd: Option<String>,
    /// Audio frequency of the partner (Hz).
    pub freq: f32,
    /// Our own grid, as configured.
    pub my_grid: String,
    /// UTC start of the first slot of the QSO (Unix seconds).
    pub start: f64,
    /// UTC start of the slot in which it completed (Unix seconds).
    pub end: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// The QSO finished normally and was logged.
    QsoComplete,
    /// The same message was sent for `watchdog_minutes` without a reply.
    Watchdog,
    /// The same message was repeated `max_repeats` times.
    TooManyRepeats,
    /// An auto-answered CQ got no reply.
    NoReply,
    /// The partner is answering someone else on top of our frequency.
    PartnerBusy,
    /// The operator stopped it.
    User,
}

#[derive(Clone, Debug, PartialEq)]
pub enum QsoEvent {
    /// A QSO with `call` began (either side initiated).
    Started { call: String },
    /// The QSO is complete.
    Logged(QsoRecord),
    /// Transmit was disabled by the engine.
    TxStopped(StopReason),
}

#[derive(Clone, Debug)]
struct Partner {
    call: String,
    grid: Option<String>,
    rpt_sent: Option<String>,
    rpt_rcvd: Option<String>,
    freq: f32,
    started: f64,
}

/// The QSO engine. Feed it decodes with [`on_decodes`](Self::on_decodes) and ask it what to
/// transmit with [`tx_for_slot`](Self::tx_for_slot).
pub struct QsoEngine {
    cfg: QsoConfig,
    my_base: String,
    progress: Progress,
    ntx: u8,
    partner: Option<Partner>,
    tx_parity: usize,
    tx_freq: f32,
    rx_freq: f32,
    tx_enabled: bool,
    rpt: i32,
    msgs: [String; 6],
    last_sent: Option<String>,
    same_count: u32,
    last_was_73: bool,
    pounce: bool,
    last_slot_seen: f64,
}

fn is_73ish(t: &Tail) -> bool {
    matches!(t, Tail::Seventy3 | Tail::Rr73)
}

fn fmt_rpt(n: i32) -> String {
    format!("{:+03}", n.clamp(-50, 49))
}

impl QsoEngine {
    pub fn new(cfg: QsoConfig) -> Self {
        let my_base = base_call(&cfg.my_call.trim().to_uppercase());
        let tx_freq = cfg.tx_freq;
        let mut e = QsoEngine {
            cfg,
            my_base,
            progress: Progress::Calling,
            ntx: 6,
            partner: None,
            tx_parity: 0,
            tx_freq,
            rx_freq: tx_freq,
            tx_enabled: false,
            rpt: 0,
            msgs: Default::default(),
            last_sent: None,
            same_count: 0,
            last_was_73: false,
            pounce: false,
            last_slot_seen: 0.0,
        };
        e.regen();
        e
    }

    // ---- state queries -------------------------------------------------------------------

    pub fn config(&self) -> &QsoConfig {
        &self.cfg
    }
    pub fn config_mut(&mut self) -> &mut QsoConfig {
        &mut self.cfg
    }
    pub fn progress(&self) -> Progress {
        self.progress
    }
    /// Current QSO partner, if any.
    pub fn dx_call(&self) -> &str {
        self.partner.as_ref().map(|p| p.call.as_str()).unwrap_or("")
    }
    pub fn tx_enabled(&self) -> bool {
        self.tx_enabled
    }
    pub fn tx_freq(&self) -> f32 {
        self.tx_freq
    }
    pub fn rx_freq(&self) -> f32 {
        self.rx_freq
    }
    /// The six prepared messages Tx1..Tx6 (empty strings when not applicable).
    pub fn messages(&self) -> &[String; 6] {
        &self.msgs
    }
    /// Which of Tx1..Tx6 is queued (1..=6).
    pub fn current_tx(&self) -> u8 {
        self.ntx
    }
    /// True while sending CQ (Tx6) with TX enabled.
    pub fn calling_cq(&self) -> bool {
        self.ntx == 6
    }
    /// Slot parity (0/1) we transmit in.
    pub fn tx_parity(&self) -> usize {
        self.tx_parity
    }

    /// Point the decoder at this QSO: own/DX call, QSO progress (selects AP message types)
    /// and the RX/TX frequencies that gate AP decoding.
    pub fn apply_to_decoder(&self, decoder: &mut Decoder, params: &mut Params) {
        decoder.set_calls(&self.cfg.my_call, self.dx_call());
        params.qso_progress = self.progress as usize;
        params.rx_freq = self.rx_freq;
        params.tx_freq = self.tx_freq;
        params.use_ap = true;
    }

    // ---- user actions --------------------------------------------------------------------

    /// Start calling CQ in slots of the given parity (0: :00/:30, 1: :15/:45).
    pub fn call_cq(&mut self, parity: usize) {
        self.partner = None;
        self.progress = Progress::Calling;
        self.ntx = 6;
        self.tx_parity = parity & 1;
        self.tx_enabled = true;
        self.pounce = false;
        self.reset_repeat_counters();
        self.regen();
    }

    /// The user picked a station from the decodes (a CQ, a message to someone else, or a call
    /// to us). Enables transmit and queues the right reply; returns events and nothing else —
    /// ask [`tx_for_slot`](Self::tx_for_slot) for the transmission.
    pub fn start_qso(&mut self, rx: &Rx) -> Vec<QsoEvent> {
        let mut ev = Vec::new();
        if let Some(p) = parse(&rx.text) {
            if self.process(rx, &p, true, &mut ev) {
                self.tx_enabled = true;
            }
        }
        ev
    }

    /// Start (or take over) a QSO at an arbitrary point in the cycle, like clicking one of
    /// WSJT-X's Tx1..Tx6 buttons: set the partner and which message to send, then let
    /// auto-sequencing continue from there.
    ///
    /// * `tx_number` is 1..=6 (6 = CQ, which ignores `dx_call`).
    /// * `parity` is the slot parity to transmit in (0 = :00/:30, 1 = :15/:45).
    /// * `rpt` is the report to send in Tx2/Tx3; `None` keeps the current one. Once the partner
    ///   is heard, the report we send becomes the SNR we measure on them.
    ///
    /// Transmit is enabled; use [`stop_tx`](Self::stop_tx) to arm it without transmitting.
    /// Returns [`QsoEvent::Started`] when this sets a new partner.
    pub fn start_at(
        &mut self,
        tx_number: u8,
        dx_call: &str,
        parity: usize,
        rpt: Option<i32>,
    ) -> Vec<QsoEvent> {
        let mut ev = Vec::new();
        let n = tx_number.clamp(1, 6);
        let call = dx_call.trim().to_uppercase();
        if n == 6 || call.is_empty() {
            self.call_cq(parity);
            return ev;
        }
        if self.partner.as_ref().map(|q| base_call(&q.call) != base_call(&call)).unwrap_or(true) {
            self.partner = Some(Partner {
                call: call.clone(),
                grid: None,
                rpt_sent: None,
                rpt_rcvd: None,
                freq: self.tx_freq,
                started: self.last_slot_seen,
            });
            ev.push(QsoEvent::Started { call });
        }
        if let Some(r) = rpt {
            self.rpt = r.clamp(-50, 49);
        }
        self.ntx = n;
        // Mirror the progress WSJT-X records when it sends this message.
        self.progress = match n {
            1 => Progress::Replying,
            2 => Progress::Report,
            3 => Progress::RogerReport,
            4 => Progress::Rogers,
            _ => Progress::Signoff,
        };
        self.tx_parity = parity & 1;
        self.tx_enabled = true;
        self.pounce = false;
        self.reset_repeat_counters();
        self.regen();
        ev
    }

    /// Switch which of Tx1..Tx6 is queued next, keeping the current partner and state (the
    /// "Tx1..Tx6" radio buttons while a QSO is already running). Auto-sequencing continues to
    /// take over from the next received message.
    pub fn set_tx_number(&mut self, tx_number: u8) {
        let n = tx_number.clamp(1, 6);
        if n != 6 && self.partner.is_none() {
            return;
        }
        self.ntx = n;
        self.reset_repeat_counters();
    }

    /// Change own callsign and grid (regenerating the messages). Meant for between QSOs.
    pub fn set_identity(&mut self, my_call: &str, my_grid: &str) {
        self.cfg.my_call = my_call.trim().to_uppercase();
        self.cfg.my_grid = my_grid.trim().to_uppercase();
        self.my_base = base_call(&self.cfg.my_call);
        self.regen();
    }

    /// Stop transmitting; keep the QSO state.
    pub fn stop_tx(&mut self) {
        self.tx_enabled = false;
    }

    /// Resume transmitting whatever is queued, with the current partner and state (WSJT-X's
    /// "Enable Tx" after it was turned off). With no QSO this resumes calling CQ.
    pub fn enable_tx(&mut self) {
        self.tx_enabled = true;
        self.reset_repeat_counters();
    }

    /// Forget the current QSO and stop transmitting (WSJT-X `abortQSO`).
    pub fn abort(&mut self) {
        self.partner = None;
        self.tx_enabled = false;
        self.ntx = 6;
        self.progress = Progress::Calling;
        self.pounce = false;
        self.reset_repeat_counters();
        self.regen();
    }

    /// Set the audio frequency we transmit on (Hz).
    pub fn set_tx_freq(&mut self, hz: f32) {
        self.tx_freq = hz;
    }

    /// Set the audio frequency we listen on (Hz): 73s and replies near it are matched to the QSO.
    pub fn set_rx_freq(&mut self, hz: f32) {
        self.rx_freq = hz;
    }

    // ---- decodes in ----------------------------------------------------------------------

    /// Process a batch of decodes (one early or final event). May be called several times per
    /// slot. Returns what happened; read the next transmission via `tx_for_slot`.
    pub fn on_decodes(&mut self, rx: &[Rx]) -> Vec<QsoEvent> {
        let mut ev = Vec::new();
        let parsed: Vec<(usize, Parsed)> = rx
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                self.last_slot_seen = self.last_slot_seen.max(r.slot_start);
                parse(&r.text).map(|p| (i, p))
            })
            .filter(|(_, p)| base_call(&p.from) != self.my_base)
            .collect();

        if self.cfg.auto_seq {
            for (i, p) in &parsed {
                if self.partner_busy(&rx[*i], p) {
                    self.tx_enabled = false;
                    ev.push(QsoEvent::TxStopped(StopReason::PartnerBusy));
                }
                if self.gate(&rx[*i], p) {
                    self.process(&rx[*i], p, false, &mut ev);
                }
            }
            self.select_candidates(rx, &parsed, &mut ev);
        }
        ev
    }

    /// Someone else is being worked by our partner on our frequency: stop to avoid QRM.
    fn partner_busy(&self, rx: &Rx, p: &Parsed) -> bool {
        self.tx_enabled
            && matches!(self.progress, Progress::Replying | Progress::Report)
            && (self.tx_freq - rx.freq).abs() <= self.cfg.stop_tolerance
            && p.to != "DE"
            && !p.cq
            && base_call(&p.to) != self.my_base
            && self.partner.as_ref().map(|q| base_call(&q.call) == base_call(&p.from)).unwrap_or(false)
    }

    /// `auto_sequence`: should this message advance the current QSO automatically?
    fn gate(&self, rx: &Rx, p: &Parsed) -> bool {
        if !self.tx_enabled || self.calling_cq() || self.last_was_73 {
            return false;
        }
        let Some(q) = &self.partner else { return false };
        let from_partner = base_call(&p.from) == base_call(&q.call);
        let to_me = base_call(&p.to) == self.my_base;
        if to_me && from_partner {
            return true;
        }
        let within = (self.rx_freq - rx.freq).abs() <= self.cfg.freq_tolerance
            || (self.tx_freq - rx.freq).abs() <= self.cfg.freq_tolerance;
        within
            && is_73ish(&p.tail)
            && self.progress >= Progress::RogerReport
            && (to_me || from_partner || base_call(&p.to) == base_call(&q.call))
    }

    /// Choose among replies to my CQ, or among CQs to answer, according to the policies.
    fn select_candidates(&mut self, rx: &[Rx], parsed: &[(usize, Parsed)], ev: &mut Vec<QsoEvent>) {
        let calling = self.tx_enabled && self.ntx == 6 && self.partner.is_none();
        let idle = self.partner.is_none() && self.ntx == 6 && !self.tx_enabled;
        let (sel, cands): (Option<Select>, Vec<usize>) = if calling {
            (
                self.cfg.reply_to_my_cq,
                parsed
                    .iter()
                    .filter(|(_, p)| {
                        !p.cq && base_call(&p.to) == self.my_base && !is_73ish(&p.tail) && p.tail != Tail::Rrr
                    })
                    .map(|(i, _)| *i)
                    .collect(),
            )
        } else if idle {
            (
                self.cfg.answer_cqs,
                parsed.iter().filter(|(_, p)| p.cq).map(|(i, _)| *i).collect(),
            )
        } else {
            return;
        };
        let (Some(sel), false) = (sel, cands.is_empty()) else { return };
        let pick = self.pick(rx, parsed, &cands, sel);
        let r = &rx[pick];
        let p = parsed.iter().find(|(i, _)| *i == pick).map(|(_, p)| p.clone()).unwrap();
        if self.process(r, &p, true, ev) {
            self.tx_enabled = true;
            self.pounce = idle;
        }
    }

    fn pick(&self, rx: &[Rx], parsed: &[(usize, Parsed)], cands: &[usize], sel: Select) -> usize {
        let score = |i: usize| -> f64 {
            match sel {
                Select::First => -(i as f64),
                Select::MaxSnr => rx[i].snr as f64,
                Select::MinSnr => -(rx[i].snr as f64),
                Select::MaxDistance => {
                    let grid = parsed.iter().find(|(j, _)| *j == i).and_then(|(_, p)| match &p.tail {
                        Tail::Grid(g) | Tail::R(Some(g)) => Some(g.clone()),
                        _ => None,
                    });
                    grid.and_then(|g| grid_distance_km(&self.cfg.my_grid, &g)).unwrap_or(1.0)
                }
            }
        };
        let mut best = cands[0];
        for &c in &cands[1..] {
            if score(c) > score(best) {
                best = c;
            }
        }
        best
    }

    /// Port of `processMessage` for standard QSOs. Returns true if the engine reacted.
    fn process(&mut self, rx: &Rx, p: &Parsed, dbl: bool, ev: &mut Vec<QsoEvent>) -> bool {
        let me = self.my_base.clone();
        let from_base = base_call(&p.from);
        let to_base = base_call(&p.to);
        if !looks_like_call(&p.from) {
            return false;
        }
        // Prevent starting a QSO with ourselves.
        if dbl && from_base == me {
            return false;
        }
        let partner_base = self.partner.as_ref().map(|q| base_call(&q.call));
        let to_me = to_base == me && !p.cq;
        let from_partner = partner_base.as_deref() == Some(from_base.as_str());
        // Don't call CQ when picking the final "73" of our own QSO.
        if dbl && to_me && p.tail == Tail::Seventy3 {
            return false;
        }

        let mut ntx = self.ntx;
        let mut progress = self.progress;
        let mut log_now = false;
        let mentions_me = to_me || from_base == me;

        if mentions_me {
            if to_me && (from_partner || dbl || self.progress == Progress::Calling) {
                match &p.tail {
                    Tail::Grid(_) => {
                        ntx = 2;
                        progress = Progress::Report;
                    }
                    Tail::None => {
                        // A bare call to us: answer with a report. (WSJT-X's text-based chain
                        // would mis-read the empty tail as a number.)
                        ntx = 2;
                        progress = Progress::Report;
                    }
                    Tail::Other(_) => return false,
                    tail => {
                        let lone_r = matches!(tail, Tail::R(_));
                        let cond_a = matches!(tail, Tail::Rrr | Tail::Rr73)
                            || (*tail == Tail::Seventy3 && self.progress == Progress::Rogers)
                            || (lone_r && self.progress != Progress::Report);
                        if cond_a {
                            if lone_r && self.progress != Progress::RogerReport {
                                ntx = 4;
                            } else if (self.progress > Progress::Calling && self.progress < Progress::Rogers)
                                || matches!(tail, Tail::Rrr | Tail::Rr73)
                            {
                                ntx = 5;
                            } else if self.progress == Progress::Rogers {
                                log_now = true;
                                ntx = 6;
                            } else {
                                ntx = 1;
                                progress = Progress::Replying;
                            }
                            if self.progress >= Progress::RogerReport {
                                progress = Progress::Signoff;
                            }
                        } else if self.progress >= Progress::Replying
                            && (lone_r || matches!(tail, Tail::RReport(_)))
                        {
                            ntx = 4;
                            progress = Progress::Rogers;
                        } else {
                            match tail {
                                Tail::Report(_) => {
                                    ntx = 3;
                                    progress = Progress::RogerReport;
                                }
                                Tail::RReport(_) => {
                                    ntx = 4;
                                    progress = Progress::Rogers;
                                }
                                _ => return false,
                            }
                        }
                    }
                }
            } else if self.progress >= Progress::Rogers && to_me && p.tail == Tail::Seventy3 && from_partner {
                ntx = 5;
                progress = Progress::Signoff;
            } else if !is_73ish(&p.tail) && dbl {
                ntx = 2;
                progress = Progress::Report;
            } else {
                return false;
            }
        } else if !(self.tx_enabled && self.ntx == 3 && p.tail == Tail::Seventy3) {
            // Not for us (a CQ, or a message to someone else): just work them.
            ntx = 1;
            progress = Progress::Replying;
        }

        // ---- we are reacting ----
        if self.partner.is_none() || !from_partner {
            self.partner = Some(Partner {
                call: p.from.clone(),
                grid: None,
                rpt_sent: None,
                rpt_rcvd: None,
                freq: rx.freq,
                started: rx.slot_start,
            });
            ev.push(QsoEvent::Started { call: p.from.clone() });
        }
        let first = p.to.clone();
        if !self.cfg.hold_tx_freq
            && ((looks_like_call(&first) && to_base != me && first != "DE") || p.cq)
        {
            self.tx_freq = rx.freq;
        }
        self.tx_parity = 1 - rx.parity();
        self.rx_freq = rx.freq;
        {
            let q = self.partner.as_mut().unwrap();
            q.freq = rx.freq;
            match &p.tail {
                Tail::Grid(g) | Tail::R(Some(g)) if is_grid4(g) => q.grid = Some(g.clone()),
                Tail::Report(n) | Tail::RReport(n) if to_me => q.rpt_rcvd = Some(fmt_rpt(*n)),
                _ => {}
            }
        }
        self.rpt = rx.snr.clamp(-50, 49);
        self.ntx = ntx;
        self.progress = progress;
        self.regen();
        if log_now {
            self.finish(rx.slot_start, ev);
        }
        true
    }

    /// Log the current QSO (if any) and reset to idle.
    fn finish(&mut self, end: f64, ev: &mut Vec<QsoEvent>) {
        if let Some(q) = self.partner.take() {
            ev.push(QsoEvent::Logged(QsoRecord {
                call: q.call,
                grid: q.grid,
                rpt_sent: q.rpt_sent,
                rpt_rcvd: q.rpt_rcvd,
                freq: q.freq,
                my_grid: self.cfg.my_grid.clone(),
                start: q.started,
                end,
            }));
        }
        self.progress = Progress::Calling;
        self.pounce = false;
        self.reset_repeat_counters();
        if self.cfg.continue_cq {
            self.ntx = 6;
        } else {
            self.ntx = 6;
            self.tx_enabled = false;
            ev.push(QsoEvent::TxStopped(StopReason::QsoComplete));
        }
        self.regen();
    }

    fn regen(&mut self) {
        self.msgs = gen_std_msgs(
            &self.cfg.my_call,
            &self.cfg.my_grid,
            self.dx_call(),
            self.rpt,
            self.cfg.send_rr73,
            self.cfg.cq_modifier.as_deref(),
        );
    }

    fn reset_repeat_counters(&mut self) {
        self.last_sent = None;
        self.same_count = 0;
        self.last_was_73 = false;
    }

    // ---- transmit ------------------------------------------------------------------------

    /// What to transmit in the slot starting at `slot_start` (UTC Unix seconds), or `None`.
    /// Call this shortly before each slot; returning a plan commits the engine to it having
    /// been sent (progress advances, a final 73 completes and logs the QSO). The second
    /// element carries events caused by this call.
    pub fn tx_for_slot(&mut self, slot_start: f64) -> (Option<TxPlan>, Vec<QsoEvent>) {
        let mut ev = Vec::new();
        if !self.tx_enabled {
            return (None, ev);
        }
        let idx = (slot_start / 15.0).floor() as i64;
        if (idx & 1) as usize != self.tx_parity {
            return (None, ev);
        }
        let msg = self.msgs[(self.ntx - 1) as usize].clone();
        if msg.is_empty() {
            return (None, ev);
        }
        // Repeat accounting and limits.
        if self.last_sent.as_deref() == Some(msg.as_str()) {
            self.same_count += 1;
        } else {
            self.same_count = 1;
        }
        let watchdog_slots = self.cfg.watchdog_minutes.max(1) * 2; // one TX every 30 s
        if self.same_count > watchdog_slots {
            self.tx_enabled = false;
            ev.push(QsoEvent::TxStopped(StopReason::Watchdog));
            return (None, ev);
        }
        if self.ntx != 6 {
            if let Some(max) = self.cfg.max_repeats {
                if self.same_count > max {
                    self.abort();
                    ev.push(QsoEvent::TxStopped(StopReason::TooManyRepeats));
                    return (None, ev);
                }
            }
        }
        if self.pounce && self.ntx == 1 && self.same_count > self.cfg.pounce_max_tx {
            self.abort();
            ev.push(QsoEvent::TxStopped(StopReason::NoReply));
            return (None, ev);
        }

        let plan = TxPlan { message: msg.clone(), freq: self.tx_freq, slot_start, tx_number: self.ntx };
        self.last_sent = Some(msg.clone());

        // Progress follows what we send.
        self.progress = match self.ntx {
            1 => Progress::Replying,
            2 => Progress::Report,
            3 => Progress::RogerReport,
            4 => Progress::Rogers,
            5 => Progress::Signoff,
            _ => Progress::Calling,
        };
        if let Some(q) = self.partner.as_mut() {
            if matches!(self.ntx, 2 | 3) {
                q.rpt_sent = Some(fmt_rpt(self.rpt));
            }
        }
        // A 73-type message (73 or RR73) ends the QSO: log it and stop (or resume CQ).
        let is73 = parse(&msg).map(|p| is_73ish(&p.tail)).unwrap_or(false);
        let first73 = is73 && !self.last_was_73;
        if first73 {
            self.finish(slot_start, &mut ev);
            self.last_was_73 = false;
        } else {
            self.last_was_73 = is73;
        }
        (Some(plan), ev)
    }
}
