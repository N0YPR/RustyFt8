// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// A stand-in for the RustyFT8 server's websocket: the `state` it keeps and the commands it
// accepts, as documented in crates/rustyft8-server/src/web.rs. No radio, no decoder, no
// timing: whoever holds a FakeStation decides when decodes, waterfall rows and PSKReporter
// reports arrive. Used by the browser tests (tests/) and by `npm run mock`.
//
// It follows the server's rules where the UI depends on them (nothing transmits without a
// callsign; identity is refused mid-QSO; frequencies are clamped), and keeps the QSO engine
// to the minimum the UI shows: answering a decode makes that station the partner, the step
// chips choose the queued message, and Stop QSO forgets it.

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
   * @param {boolean} [opts.transmitter] a transmitter is attached (--tx-device)
   */
  constructor(opts = {}) {
    this.clients = new Set();
    /** Every command received, in order, as parsed JSON. */
    this.received = [];
    this.s = {
      rx: 1500, tx: 1500, tx_enable: false, hold_tx: false, transmitting: false, tx_msg: null,
      tone: false, atu_tuning: false, dial: opts.dial === undefined ? 14_074_000 : opts.dial,
      rig_control: opts.rigControl ?? true,
    };
    this.transmitter = opts.transmitter ?? true;
    this.qso = {
      my_call: opts.call ?? "N0YPR", my_grid: opts.grid ?? "DN70", progress: "calling", partner: "",
      calling_cq: false, messages: ["", "", "", "", "", ""], tx_number: 6, parity: "even", raw: null,
    };
    this.partnerSnr = null;
    this.history = [];   // decodes messages, replayed to new clients as the server does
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
      qso: { ...this.qso, messages: [...this.qso.messages] },
    };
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

  logged(fields) {
    this.broadcast({ type: "logged", ...fields });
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
      case "halt":
        return this.set({ tx_enable: false, transmitting: false, tx_msg: null, tone: false, qso: { raw: null } });
      case "transmit": {
        if (!needTx()) return;
        const msg = String(m.msg ?? "").trim().toUpperCase();
        if (!msg) return err("empty message");
        return this.set({ qso: { raw: msg } });
      }
      case "answer": {
        if (!needTx()) return;
        const words = m.msg.split(" ");
        const call = words[0] === "CQ" ? words[words.length - 2] : words[1];
        this.partnerSnr = m.snr;
        const freqs = this.s.hold_tx ? { rx: clamp(Math.round(m.freq)) } : { rx: clamp(Math.round(m.freq)), tx: clamp(Math.round(m.freq)) };
        return this.set({
          ...freqs, tx_enable: true,
          qso: { partner: call, progress: "replying", calling_cq: false, tx_number: 1, raw: null, parity: opposite(m.slot) },
        });
      }
      case "call_cq":
        if (!needTx()) return;
        return this.set({ tx_enable: true, qso: { partner: "", calling_cq: true, progress: "calling", tx_number: 6, raw: null } });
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
        return this.set({ tx_enable: false, qso: { partner: "", progress: "calling", calling_cq: false, tx_number: 6, raw: null } });
      default:
        return; // ignored, as the server ignores what it does not know
    }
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

const clamp = (f) => Math.min(MAX_FREQ, Math.max(0, f));
const opposite = (slot) => (Number.isFinite(slot) && Math.round(slot / 15) % 2 === 0 ? "odd" : "even");
const fmtReport = (snr) => {
  const v = Math.max(-30, Math.min(29, Math.round(snr)));
  return (v < 0 ? "-" : "+") + String(Math.abs(v)).padStart(2, "0");
};
