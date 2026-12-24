// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// The websocket to the RustyFT8 server. Protocol: crates/rustyft8-server/src/web.rs.
//
// Small, slow-changing state (connected, the RX/TX frequencies) is reactive so components can
// bind to it. Waterfall rows (six a second, ~1 KB each) and decode batches are handed to
// listeners instead, so they never pass through Vue's reactivity.

import { reactive } from "vue";

export function createConnection(url = defaultUrl()) {
  const state = reactive({
    connected: false,
    protocol: null,
    /** {rx, tx} in Hz, from the server's last `state`; null until the first one. */
    freqs: null,
    /** Waterfall rows received per second, for the status line. */
    rowRate: 0,
  });
  const rowListeners = new Set();
  const decodeListeners = new Set();
  let ws = null;
  let backoff = 1000;
  let rows = 0;
  let rowsAt = performance.now();

  function connect() {
    ws = new WebSocket(url);
    ws.binaryType = "arraybuffer";
    ws.onopen = () => {
      backoff = 1000;
      state.connected = true;
    };
    ws.onclose = () => {
      state.connected = false;
      setTimeout(connect, backoff);
      backoff = Math.min(backoff * 2, 10000);
    };
    ws.onmessage = (ev) => {
      if (typeof ev.data === "string") {
        const msg = JSON.parse(ev.data);
        if (msg.type === "hello") state.protocol = msg.protocol;
        // The server's whole state arrives as one message; the frequencies are what this UI
        // uses so far.
        else if (msg.type === "state") state.freqs = { rx: msg.rx, tx: msg.tx };
        else if (msg.type === "decodes") for (const f of decodeListeners) f(msg);
        return;
      }
      const dv = new DataView(ev.data);
      if (dv.getUint8(0) !== 1 || dv.getUint8(1) !== 1) return; // waterfall frame, layout 1
      const n = dv.getUint16(2, true);
      const row = {
        time: dv.getFloat64(4, true),
        startHz: dv.getFloat32(12, true),
        binHz: dv.getFloat32(16, true),
        bins: new Uint8Array(ev.data, 20, n),
      };
      rows++;
      for (const f of rowListeners) f(row);
    };
  }

  setInterval(() => {
    const now = performance.now();
    state.rowRate = (rows * 1000) / (now - rowsAt);
    rows = 0;
    rowsAt = now;
  }, 2000);

  /** Ask the server to move RX or TX. The change shows when the server broadcasts it back. */
  function setFreq(which, hz) {
    if (!ws || ws.readyState !== WebSocket.OPEN || !Number.isFinite(hz)) return;
    ws.send(JSON.stringify({ type: "set_freq", [which]: Math.round(hz) }));
  }

  connect();
  return {
    state,
    setFreq,
    onRow(f) { rowListeners.add(f); return () => rowListeners.delete(f); },
    onDecodes(f) { decodeListeners.add(f); return () => decodeListeners.delete(f); },
  };
}

function defaultUrl() {
  return (location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/ws";
}
