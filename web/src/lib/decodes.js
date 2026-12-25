// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// The two WSJT-X decode panes: Band Activity (everything) and Rx Frequency (decodes within
// 10 Hz of the RX frequency when they arrived, and any addressed to us), plus what we transmit
// in Rx Frequency. Each is a list of slot separators and entries.

import { markRaw, shallowReactive, watch } from "vue";

export const RX_WINDOW_HZ = 10;   // as WSJT-X
const MAX_ENTRIES = 400;
const SLOT_SECS = 15;              // FT8; transmissions are filed under the slot they start in

export function createDecodeStore(conn) {
  const band = shallowReactive([]);
  const rx = shallowReactive([]);
  const seen = new Set();          // "slot|freq|msg": the server replays history after reconnects
  const lastSep = new Map();
  let nextId = 1;

  function append(list, msg, decodes, live) {
    if (!decodes.length) return;
    const add = [];
    if (lastSep.get(list) !== msg.slot) {
      add.push(markRaw({ id: nextId++, sep: true, slot: msg.slot, mode: msg.mode }));
      lastSep.set(list, msg.slot);
    }
    for (const d of decodes) {
      add.push(markRaw({ id: nextId++, ...d, slot: msg.slot, cq: /^CQ /.test(d.msg), fresh: live }));
    }
    list.push(...add);
    if (list.length > MAX_ENTRIES) list.splice(0, list.length - MAX_ENTRIES);
  }

  conn.onDecodes((msg) => {
    const fresh = [];
    for (const d of msg.decodes) {
      const key = msg.slot + "|" + d.freq + "|" + d.msg;
      if (seen.has(key)) continue;
      seen.add(key);
      fresh.push(d);
    }
    if (!fresh.length) return;
    fresh.sort((a, b) => a.freq - b.freq);
    // History replayed on connect is not "fresh" (no highlight animation).
    const live = msg.slot >= Date.now() / 1000 - 30;
    append(band, msg, fresh, live);
    const f = conn.state.freqs;
    // As WSJT-X: near RX, or addressed to us wherever it is (a reply to our CQ, say).
    const me = conn.state.station?.qso?.my_call;
    const toMe = (d) => !!me && d.msg.split(" ")[0].replace(/[<>]/g, "") === me;
    if (f) append(rx, msg, fresh.filter((d) => Math.abs(d.freq - f.rx) <= RX_WINDOW_HZ || toMe(d)), live);
    if (seen.size > 20000) for (const k of seen) if (parseFloat(k) < msg.slot - 3600) seen.delete(k);
  });

  // What we transmit goes in the Rx Frequency pane too, in its slot, as WSJT-X shows it. The
  // server has no transmit event (it is just `state`), so a line is added when `state` says
  // a message started going out. A drive-level tone (no message) adds nothing.
  watch(() => [conn.state.station?.transmitting, conn.state.station?.tx_msg], ([on, text]) => {
    if (!on || !text) return;
    const st = conn.state.station;
    const now = Date.now() / 1000;
    const slot = Math.floor(now / SLOT_SECS) * SLOT_SECS;
    const key = slot + "|tx|" + text;   // starts with the slot, so the pruning below sees its age
    if (seen.has(key)) return;
    seen.add(key);
    const add = [];
    if (lastSep.get(rx) !== slot) {
      add.push(markRaw({ id: nextId++, sep: true, slot, mode: "FT8" }));
      lastSep.set(rx, slot);
    }
    add.push(markRaw({ id: nextId++, tx: true, slot, freq: st.tx, msg: text, fresh: true }));
    rx.push(...add);
    if (rx.length > MAX_ENTRIES) rx.splice(0, rx.length - MAX_ENTRIES);
  });

  return { band, rx };
}
