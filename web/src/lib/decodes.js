// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// The two WSJT-X decode panes: Band Activity (everything) and Rx Frequency (decodes within
// 10 Hz of the RX frequency when they arrived). Each is a list of slot separators and decodes.

import { markRaw, shallowReactive } from "vue";

export const RX_WINDOW_HZ = 10;   // as WSJT-X
const MAX_ENTRIES = 400;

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
    if (f) append(rx, msg, fresh.filter((d) => Math.abs(d.freq - f.rx) <= RX_WINDOW_HZ), live);
    if (seen.size > 20000) for (const k of seen) if (parseFloat(k) < msg.slot - 3600) seen.delete(k);
  });

  return { band, rx };
}
