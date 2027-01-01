// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// A stand-in for the RustyFT8 server's websocket: the `state` it keeps and the commands it
// accepts, as documented in crates/rustyft8-server/src/web.rs. No radio, no decoder, no
// timing: whoever holds a FakeStation decides when decodes, waterfall rows and PSKReporter
// reports arrive. Used by the browser tests (tests/) and by `npm run mock`.
//
// It follows the server's rules where the UI depends on them (nothing transmits without a
// callsign; identity is refused mid-QSO; frequencies are clamped), and sequences QSOs as the
// server's engine does with its defaults (crates/rustyft8-server/src/qso/engine.rs):
// auto-sequencing from the decodes, the first reply to our CQ is answered, and sending RR73
// or 73 logs the QSO and turns Enable TX off. Time is up to the caller: `startTx(slot)` is
// "this slot has begun" and `endTx()` "the transmission is over"; mock/band.js plays the
// other stations.

export const PROTOCOL = 1;
const MAX_FREQ = 5000;

export class FakeStation {
  /**
   * @param {object} opts
   * @param {(msg: object | Uint8Array) => void} [opts.broadcast] sends to every client; JSON
   *   objects for text frames, bytes for binary ones. Set later with `attach`.
   * @param {string} [opts.call] own callsign ("" for none, as a fresh server)
   * @param {string} [opts.grid]
   * @param {number|null} [opts.dial] dial frequency, Hz
   * @param {boolean} [opts.rigControl]
   * @param {boolean} [opts.transmitter] a transmitter is attached ([transmit] settings)
   * @param {string[]} [opts.meters] meters the radio reports ("s", "power", "swr", "alc",
   *   "comp", "voltage", "current"); none by default, as with any radio but an Icom
   * @param {number} [opts.txLevel] transmit level, fraction of full scale
   */
  constructor(opts = {}) {
    this.clients = new Set();
    /** Every command received, in order, as parsed JSON. */
    this.received = [];
    this.s = {
      rx: 1500, tx: 1500, tx_enable: false, hold_tx: false, transmitting: false, tx_msg: null,
      tone: false, atu_tuning: false, dial: opts.dial === undefined ? 14_074_000 : opts.dial,
      rig_control: opts.rigControl ?? true,
      tx_level: opts.txLevel ?? 0.5, meters: opts.meters ?? [], auto_drive: { running: false, result: null },
    };
    this.transmitter = opts.transmitter ?? true;
    this.qso = {
      my_call: opts.call ?? "N0YPR", my_grid: opts.grid ?? "DN70", progress: "calling", partner: "",
      calling_cq: false, messages: ["", "", "", "", "", ""], tx_number: 6, parity: "even", raw: null,
    };
    this.partnerSnr = null;
    this.partner = null; // {call, grid, rptSent, rptRcvd, freq, started} while working someone
    this.history = [];   // decodes messages, replayed to new clients as the server does
    this.loggedHistory = []; // logged QSOs, likewise
    this.heardby = null;
    this.regenerate();
  }

  // --- clients -------------------------------------------------------------------------

  /** A client connected: `send` reaches only it. Returns the handler for its messages. */
  connect(send) {
    this.clients.add(send);
    send({ type: "hello", protocol: PROTOCOL });
    send(this.stateMsg());
    for (const m of this.history) send(m);
    if (this.heardby) send(this.heardby);
    for (const m of this.loggedHistory) send({ ...m, replay: true });
    return {
      message: (text) => this.handle(JSON.parse(text), send),
      close: () => this.clients.delete(send),
    };
  }

  broadcast(msg) {
    for (const send of this.clients) send(msg);
  }

  /** Commands of one type received so far. */
  commands(type) {
    return this.received.filter((m) => m.type === type);
  }

  // --- what the server sends ------------------------------------------------------------

  stateMsg() {
    return {
      type: "state", ...this.s, can_transmit: this.transmitter && !!this.qso.my_call,
      can_auto_drive: this.transmitter && this.s.meters.some((k) => k === "power" || k === "alc"),
      auto_drive: { ...this.s.auto_drive },
      qso: { ...this.qso, messages: [...this.qso.messages] },
    };
  }

  /** The radio's meters, as the server sends them: [{kind, level, value}]. */
  sendMeters(meters) {
    this.broadcast({ type: "meters", meters });
  }

  /** End an automatic drive run as the server would: the level found, and why. */
  finishAutoDrive(level, result = `Drive set to ${Math.round(20 * Math.log10(level))} dB: ALC rose`) {
    this.set({ tone: false, transmitting: false, tx_level: level, auto_drive: { running: false, result } });
  }

  pushState() {
    this.broadcast(this.stateMsg());
  }

  /** Change state fields (top level, or `qso` fields under `qso`) and broadcast them. */
  set(fields) {
    const { qso, ...rest } = fields;
    Object.assign(this.s, rest);
    if (qso) Object.assign(this.qso, qso);
    this.regenerate();
    this.pushState();
  }

  /**
   * One decoder pass. `decodes` are {snr, dt, freq, msg, ap?, info?}; slot is Unix seconds
   * (defaults to the slot that just ended).
   */
  decodes(decodes, { slot = lastSlot(), stage = "early", mode = "FT8" } = {}) {
    const msg = { type: "decodes", mode, slot, stage, decodes: decodes.map((d) => ({ ap: 0, ...d })) };
    this.history.push(msg);
    this.broadcast(msg);
    this.hear(msg);
    return msg;
  }

  /** A waterfall row: `bins` are 0..255 levels from `startHz`, `binHz` apart. */
  row(bins, { time = Date.now() / 1000, startHz = 0, binHz = 3.125 } = {}) {
    const bytes = encodeRow(bins, time, startHz, binHz);
    this.broadcast(bytes);
    return bytes;
  }

  /** A PSKReporter "heard by" report; spots are {call, grid, snr, freq, mode, time, lat, lon}. */
  heard(spots, { minutes = 10, error = null, generated = Date.now() / 1000 } = {}) {
    this.heardby = { type: "heardby", call: this.qso.my_call, generated, minutes, spots, error };
    this.broadcast(this.heardby);
  }

  /** A completed QSO: sent to everyone, and replayed (marked `replay`) to clients that connect. */
  logged(fields) {
    const msg = { type: "logged", ...fields };
    this.loggedHistory.push(msg);
    this.broadcast(msg);
  }

  // --- what the server accepts ----------------------------------------------------------

  handle(m, reply) {
    this.received.push(m);
    const err = (message) => reply({ type: "error", request: m.type, message });
    const needTx = () => {
      if (!this.qso.my_call) return err("set your callsign first"), false;
      if (!this.transmitter) return err("no transmitter attached"), false;
      return true;
    };
    switch (m.type) {
      case "get_state":
        return reply(this.stateMsg());
      case "set_freq":
        for (const k of ["rx", "tx"]) if (Number.isFinite(m[k])) this.s[k] = clamp(Math.round(m[k]));
        return this.pushState();
      case "enable_tx":
        if (m.on && !needTx()) return;
        return this.set({ tx_enable: !!m.on });
      case "halt": {
        const auto = this.s.auto_drive.running ? { auto_drive: { running: false, result: "Drive not changed: stopped" } } : {};
        return this.set({ tx_enable: false, transmitting: false, tx_msg: null, tone: false, qso: { raw: null }, ...auto });
      }
      case "set_tx_level":
        if (!(m.level >= 0 && m.level <= 1)) return err(`level ${m.level} is outside 0..1`);
        return this.set({ tx_level: m.level });
      case "auto_drive":
        if (!needTx()) return;
        if (!this.stateMsg().can_auto_drive) return err("automatic drive needs a radio that reports its output power or ALC");
        if (this.s.auto_drive.running) return err("already setting the drive");
        if (this.s.transmitting) return err("transmitting: halt first, then set the drive");
        return this.set({ tone: true, transmitting: true, tx_msg: null, auto_drive: { running: true, result: null } });
      case "transmit": {
        if (!needTx()) return;
        const msg = String(m.msg ?? "").trim().toUpperCase();
        if (!msg) return err("empty message");
        return this.set({ qso: { raw: msg } });
      }
      case "answer": {
        if (!needTx()) return;
        const p = parseMsg(m.msg);
        if (p && this.process(p, m, m.slot, true)) this.set({ tx_enable: true });
        return;
      }
      case "call_cq":
        if (!needTx()) return;
        this.partner = null;
        return this.set({
          tx_enable: true,
          qso: { partner: "", calling_cq: true, progress: "calling", tx_number: 6, raw: null, parity: parityOf(lastSlot() + 30) },
        });
      case "set_tx_msg":
        if (!(m.n >= 1 && m.n <= 6)) return err("n must be 1 to 6");
        return this.set({ qso: { tx_number: m.n, raw: null } });
      case "set_hold_tx":
        return this.set({ hold_tx: !!m.on });
      case "tone":
        if (m.on && !needTx()) return;
        return this.set({ tone: !!m.on, transmitting: !!m.on, tx_msg: null });
      case "atu_tune":
        if (!this.s.rig_control) return err("no rig control");
        if (this.s.transmitting) return err("transmitting");
        return this.set({ atu_tuning: true });
      case "set_identity": {
        if (this.s.transmitting || this.s.tx_enable || this.qso.partner) return err("not while a QSO is in progress");
        const call = String(m.call ?? "").trim().toUpperCase();
        const grid = String(m.grid ?? "").trim();
        if (!/^[A-Z0-9/]{3,}$/.test(call)) return err(`"${m.call}" is not a callsign`);
        if (grid && !/^[A-R]{2}[0-9]{2}([A-X]{2})?$/i.test(grid)) return err(`"${m.grid}" is not a grid square`);
        return this.set({ qso: { my_call: call, my_grid: grid.length === 6 ? grid.slice(0, 4).toUpperCase() + grid.slice(4).toLowerCase() : grid.toUpperCase() } });
      }
      case "set_dial":
        if (!this.s.rig_control) return err("no rig control");
        return this.set({ dial: Math.round(m.hz) });
      case "abort":
        this.partner = null;
        return this.set({ tx_enable: false, qso: { partner: "", progress: "calling", calling_cq: false, tx_number: 6, raw: null } });
      default:
        return; // ignored, as the server ignores what it does not know
    }
  }

  // --- the QSO engine --------------------------------------------------------------------

  /** Decodes arrived: advance the QSO from any message to us (auto-sequencing). */
  hear(msg) {
    if (!this.s.tx_enable || this.qso.raw) return;
    for (const d of msg.decodes) {
      const p = parseMsg(d.msg);
      if (p && p.to === this.qso.my_call && this.process(p, d, msg.slot, false)) {
        this.pushState();
        return;
      }
    }
  }

  /**
   * React to one message, as the engine's `process`: `dbl` when the user picked it (answer),
   * otherwise it arrived while transmitting. Returns true if the QSO moved.
   */
  process(p, d, slot, dbl) {
    const me = this.qso.my_call;
    if (!me || p.from === me) return false;
    const toMe = p.to === me;
    const fromPartner = this.partner?.call === p.from;
    let ntx;
    if (toMe) {
      if (!dbl && !fromPartner && !(this.partner === null && this.qso.calling_cq)) return false;
      if (!dbl && !fromPartner && ["RRR", "RR73", "73"].includes(p.tail.kind)) return false;
      ntx = { grid: 2, none: 2, report: 3, rreport: 4, RRR: 5, RR73: 5 }[p.tail.kind];
      if (!ntx) return false; // a 73: the QSO was logged when we sent RR73
    } else {
      if (!dbl) return false;
      ntx = 1; // a CQ, or someone else's QSO: call them
    }
    if (!fromPartner) {
      this.partner = { call: p.from, grid: null, rptSent: null, rptRcvd: null, freq: d.freq, started: slot };
    }
    const q = this.partner;
    q.freq = d.freq;
    if (p.tail.kind === "grid") q.grid = p.tail.value;
    if (toMe && (p.tail.kind === "report" || p.tail.kind === "rreport")) q.rptRcvd = p.tail.value;
    this.partnerSnr = d.snr;
    this.s.rx = clamp(Math.round(d.freq));
    // TX moves onto a station we call (unless Hold); a reply to us leaves it where it is.
    if (!toMe && !this.s.hold_tx) this.s.tx = clamp(Math.round(d.freq));
    Object.assign(this.qso, {
      partner: q.call, tx_number: ntx, progress: PROGRESS[ntx], calling_cq: false, raw: null, parity: oppositeOf(slot),
    });
    this.regenerate();
    return true;
  }

  /**
   * A slot has begun: key up if something is due in it. Returns the message sent, or null.
   * Sending RR73 or 73 logs the QSO and turns Enable TX off (the message still goes out).
   */
  startTx(slot) {
    const s = this.s, q = this.qso;
    if (!s.tx_enable || s.transmitting || parityOf(slot) !== q.parity) return null;
    let text, ends = false;
    if (q.raw) {
      text = q.raw;
      q.raw = null; // sent once
    } else {
      text = q.messages[q.tx_number - 1];
      if (!text) return null;
      q.progress = PROGRESS[q.tx_number];
      if (this.partner && (q.tx_number === 2 || q.tx_number === 3)) this.partner.rptSent = fmtReport(this.partnerSnr ?? -10);
      ends = q.tx_number === 4 || q.tx_number === 5;
    }
    s.transmitting = true;
    s.tx_msg = text;
    if (ends) this.finish(slot);
    this.regenerate();
    this.pushState();
    return text;
  }

  /** The transmission is over (a tone stays on until it is turned off). */
  endTx() {
    if (this.s.transmitting && !this.s.tone) this.set({ transmitting: false, tx_msg: null });
  }

  /** Log the QSO and go idle, Enable TX off (the server's default: no "continue CQ"). */
  finish(slot) {
    const q = this.partner;
    if (q) {
      this.logged({
        call: q.call, grid: q.grid, rpt_sent: q.rptSent, rpt_rcvd: q.rptRcvd, freq: q.freq,
        my_grid: this.qso.my_grid, start: q.started, end: slot,
      });
    }
    this.partner = null;
    this.partnerSnr = null;
    this.s.tx_enable = false;
    Object.assign(this.qso, { partner: "", progress: "calling", calling_cq: false, tx_number: 6, raw: null });
  }

  /** Tx1..Tx6 as WSJT-X generates them. */
  regenerate() {
    const q = this.qso, me = q.my_call, grid = q.my_grid.slice(0, 4);
    if (!me) { q.messages = ["", "", "", "", "", ""]; return; }
    const cq = grid ? `CQ ${me} ${grid}` : `CQ ${me}`;
    if (!q.partner) { q.messages = ["", "", "", "", "", cq]; return; }
    const r = fmtReport(this.partnerSnr ?? -10), p = q.partner;
    q.messages = [grid ? `${p} ${me} ${grid}` : `${p} ${me}`, `${p} ${me} ${r}`, `${p} ${me} R${r}`, `${p} ${me} RR73`, `${p} ${me} 73`, cq];
  }
}

/** A waterfall row in the server's binary layout (type 1, layout 1; WaterfallRow::encode). */
export function encodeRow(bins, time, startHz, binHz) {
  const buf = new ArrayBuffer(20 + bins.length);
  const dv = new DataView(buf);
  dv.setUint8(0, 1);
  dv.setUint8(1, 1);
  dv.setUint16(2, bins.length, true);
  dv.setFloat64(4, time, true);
  dv.setFloat32(12, startHz, true);
  dv.setFloat32(16, binHz, true);
  new Uint8Array(buf, 20).set(bins);
  return new Uint8Array(buf);
}

/** The start of the 15 s slot before the current one. */
export function lastSlot(now = Date.now() / 1000) {
  return Math.floor(now / 15) * 15 - 15;
}

/**
 * A standard message, as the engine reads it: `CQ [modifier] CALL [GRID]` or
 * `TO FROM [tail]`. The tail's kind is grid, report (-12), rreport (R-12), RRR, RR73, 73,
 * none or other. Null for anything else (free text).
 */
export function parseMsg(text) {
  const w = String(text).trim().toUpperCase().split(/\s+/);
  const strip = (c) => (c ?? "").replace(/[<>]/g, "");
  if (w[0] === "CQ") {
    const i = w.length >= 3 && /^([A-Z]{1,4}|\d{3})$/.test(w[1]) && w[2].length > 2 && !isGrid(w[2]) ? 2 : 1;
    return w[i] ? { cq: true, to: "CQ", from: strip(w[i]), tail: tailOf(w[i + 1]) } : null;
  }
  if (w.length < 2 || !/\d/.test(w[1]) || !/[A-Z]/.test(w[1])) return null;
  return { cq: false, to: strip(w[0]), from: strip(w[1]), tail: tailOf(w[2]) };
}

function tailOf(t) {
  if (t === undefined) return { kind: "none" };
  if (t === "RRR" || t === "RR73" || t === "73") return { kind: t }; // before grids: RR73 looks like one
  if (isGrid(t)) return { kind: "grid", value: t };
  if (/^[+-]\d\d$/.test(t)) return { kind: "report", value: t };
  if (/^R[+-]\d\d$/.test(t)) return { kind: "rreport", value: t.slice(1) };
  return { kind: "other", value: t };
}

const isGrid = (t) => /^[A-R]{2}\d{2}$/.test(t);
const PROGRESS = { 1: "replying", 2: "report", 3: "roger_report", 4: "rogers", 5: "signoff", 6: "calling" };
const clamp = (f) => Math.min(MAX_FREQ, Math.max(0, f));
/** A slot's parity: "even" for :00 and :30, "odd" for :15 and :45. */
export const parityOf = (slot) => (Math.round(slot / 15) % 2 === 0 ? "even" : "odd");
const oppositeOf = (slot) => (Number.isFinite(slot) && parityOf(slot) === "even" ? "odd" : "even");
const fmtReport = (snr) => {
  const v = Math.max(-30, Math.min(29, Math.round(snr)));
  return (v < 0 ? "-" : "+") + String(Math.abs(v)).padStart(2, "0");
};
