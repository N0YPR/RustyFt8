// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// The other stations on the band, for the fake server: the canned activity in sample.js,
// plus operators who work us. Answer one of the CQs and that station replies in the next
// slot with a report, then RR73; call CQ and now and then someone answers. Each reply can be
// missed, so the engine has to repeat itself as it does on the air.
//
//   const band = new Band({ me: () => station.qso.my_call, myGrid: () => station.qso.my_grid });
//   band.sent(slot, "K1ABC N0YPR DN70");   // after each of our transmissions
//   band.decodesFor(slot);                  // what we hear in a slot

import { BAND, COUNTRIES, gridCentre, info } from "./sample.js";
import { parseMsg } from "./station.js";

/** Stations that answer our CQs: call, grid, country. */
export const CALLERS = [
  ["K1SIM", "FN42", "K"], ["W7QRP", "DM43", "K"], ["VE7SIM", "CN89", "VE"], ["JA2SIM", "PM84", "JA"], ["EA3SIM", "JN11", "EA"],
];

export class Band {
  /**
   * @param {object} o
   * @param {() => string} o.me our callsign, as it is now
   * @param {() => string} [o.myGrid]
   * @param {() => number} [o.txHz] our TX audio frequency, where callers answer a CQ
   * @param {() => number} [o.random] 0..1, for tests to make it deterministic
   * @param {number} [o.replyChance] how often a station hears and answers us
   * @param {number} [o.cqAnswerChance] how often someone answers our CQ
   */
  constructor({ me, myGrid = () => "", txHz = () => 1500, random = Math.random, replyChance = 0.85, cqAnswerChance = 0.6 }) {
    Object.assign(this, { me, myGrid, txHz, random, replyChance, cqAnswerChance });
    this.replies = new Map(); // slot -> decodes we will hear in it
    this.busy = new Map();    // call -> until (Unix s): working us, so not calling CQ meanwhile
    this.stations = new Map();
    for (const d of BAND) {
      const from = parseMsg(d.msg)?.from;
      if (from) this.stations.set(from, { call: from, freq: d.freq, snr: d.snr, info: d.info });
    }
  }

  /**
   * We transmitted `text` in `slot`: whoever it was for may answer in the next slot.
   * Returns the reply that will be heard, or null.
   */
  sent(slot, text) {
    const me = this.me(), p = parseMsg(text);
    if (!me || !p || p.from !== me) return null;
    let st, reply;
    if (p.cq) {
      if (this.random() >= this.cqAnswerChance) return null;
      const free = CALLERS.filter(([c]) => !this.isBusy(c, slot));
      if (!free.length) return null;
      st = this.caller(free[Math.floor(this.random() * free.length)]);
      reply = `${me} ${st.call} ${st.info.grid}`;
    } else {
      st = this.stations.get(p.to);
      if (!st) return null;
      if (!["grid", "none", "report", "rreport", "RR73", "RRR"].includes(p.tail.kind)) {
        this.busy.delete(st.call); // our 73 (or something odd): they are done with us
        delete st.report;
        return null;
      }
      this.busy.set(st.call, slot + 60);
      if (this.random() >= this.replyChance) return null; // not heard this time
      const r = (st.report ??= report(this.random));     // what they make of us, kept for the QSO
      reply = {
        grid: `${me} ${st.call} ${r}`, none: `${me} ${st.call} ${r}`, report: `${me} ${st.call} R${r}`,
        rreport: `${me} ${st.call} RR73`, RR73: `${me} ${st.call} 73`, RRR: `${me} ${st.call} 73`,
      }[p.tail.kind];
    }
    this.busy.set(st.call, slot + 60);
    const d = { snr: st.snr, dt: 0.1 + Math.round(this.random() * 4) / 10, freq: st.freq, msg: reply, info: st.info };
    const at = slot + 15;
    this.replies.set(at, [...(this.replies.get(at) ?? []), d]);
    return d;
  }

  /** What we hear in `slot`: the band, less anyone busy working us, plus replies to us. */
  decodesFor(slot, { jitter = true } = {}) {
    const j = (d) => (jitter
      ? { ...d, snr: d.snr + Math.round(this.random() * 4 - 2), freq: d.freq + Math.round(this.random() * 6 - 3) }
      : d);
    const band = BAND.filter((d) => !this.isBusy(parseMsg(d.msg)?.from, slot) && (!jitter || this.random() < 0.8)).map(j);
    const replies = this.replies.get(slot) ?? [];
    this.replies.delete(slot);
    for (const k of this.replies.keys()) if (k < slot) this.replies.delete(k);
    return [...band, ...replies];
  }

  isBusy(call, slot) {
    return (this.busy.get(call) ?? 0) > slot;
  }

  /** A CQ answerer, made up on first use: near our TX frequency, with `info` for the globe. */
  caller([call, grid, country]) {
    let st = this.stations.get(call);
    if (!st) {
      const freq = Math.max(200, Math.min(2900, this.txHz() + Math.round(this.random() * 300 - 150)));
      const home = this.myGrid() && gridCentre(this.myGrid());
      const there = gridCentre(grid);
      const km = home ? Math.round(distKm(home, there)) : undefined;
      st = { call, freq, snr: Math.round(-20 + this.random() * 22), info: info(call, grid, country, { km }) };
      if (!COUNTRIES[country]) throw new Error(`no country ${country}`);
      this.stations.set(call, st);
    }
    return st;
  }
}

const report = (random) => {
  const v = Math.round(-20 + random() * 22);
  return (v < 0 ? "-" : "+") + String(Math.abs(v)).padStart(2, "0");
};

function distKm([la1, lo1], [la2, lo2]) {
  const r = Math.PI / 180;
  const a = Math.sin(((la2 - la1) * r) / 2) ** 2 + Math.cos(la1 * r) * Math.cos(la2 * r) * Math.sin(((lo2 - lo1) * r) / 2) ** 2;
  return 2 * 6371 * Math.asin(Math.sqrt(a));
}
