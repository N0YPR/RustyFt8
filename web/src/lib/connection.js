// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// The websocket to the RustyFT8 server. Protocol: crates/rustyft8-server/src/web.rs.
//
// Small, slow-changing state (connected, the RX/TX frequencies) is reactive so components can
// bind to it. Waterfall rows (six a second, ~1 KB each) and decode batches are handed to
// listeners instead, so they never pass through Vue's reactivity.

import { reactive } from "vue";
import { authState } from "./auth.js";

export function createConnection(url = defaultUrl()) {
  const state = reactive({
    connected: false,
    protocol: null,
    /** {rx, tx} in Hz, from the server's last `state`; null until the first one. */
    freqs: null,
    /** The server's last `state` message, whole (tx_enable, qso, dial, ...); null until one. */
    station: null,
    /** Who heard us, from PSKReporter (the server's last `heardby`); null until one. */
    heardby: null,
    /** This session's QSOs, oldest first: the server's `logged` messages (replayed on connect). */
    logged: [],
    /** Notices to show briefly: {id, kind: "error"|"logged", text}. */
    notices: [],
    /** The radio's meters as last read, by kind ({level, value}); empty for a radio without. */
    meters: {},
    /** Waterfall rows received per second, for the status line. */
    rowRate: 0,
    /** The server's settings, shaped as server.toml (no secrets); null until sent. */
    settings: null,
    /** How the radio and transmitter are doing: {radio, transmit}, each {state, detail}. */
    status: null,
    /** The outcome of the last save_settings: {ok, notes} or {ok: false, errors}, with a seq. */
    saved: null,
    /** Sound cards there are, from list_devices: {inputs, outputs}; null until asked. */
    devices: null,
  });
  const rowListeners = new Set();
  const decodeListeners = new Set();
  let ws = null;
  let backoff = 1000;
  let closed = false;
  let savedSeq = 0;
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
      if (closed) return;
      // Refused for want of a session (logged out, or the password changed elsewhere): the
      // page goes back to the password screen instead of retrying.
      authState().then((s) => {
        if (closed) return;
        if (s === "login" || s === "setup") window.dispatchEvent(new Event("rustyft8-auth"));
        else setTimeout(connect, backoff);
      });
      backoff = Math.min(backoff * 2, 10000);
    };
    ws.onmessage = (ev) => {
      if (typeof ev.data === "string") {
        const msg = JSON.parse(ev.data);
        if (msg.type === "hello") state.protocol = msg.protocol;
        // The server's whole state arrives as one message; the frequencies are what this UI
        // uses so far.
        else if (msg.type === "state") {
          state.freqs = { rx: msg.rx, tx: msg.tx };
          state.station = msg;
        } else if (msg.type === "heardby") state.heardby = msg;
        else if (msg.type === "meters") state.meters = Object.fromEntries(msg.meters.map((m) => [m.kind, m]));
        else if (msg.type === "settings") {
          state.settings = msg.settings;
          state.status = msg.status;
        } else if (msg.type === "settings_saved") state.saved = { ok: true, notes: msg.notes, seq: ++savedSeq };
        else if (msg.type === "settings_error") state.saved = { ok: false, errors: msg.errors, seq: ++savedSeq };
        else if (msg.type === "devices") state.devices = { inputs: msg.inputs, outputs: msg.outputs };
        else if (msg.type === "error") notice("error", msg.message);
        else if (msg.type === "logged") {
          // The server replays the session's QSOs on every connect: keep each once, and only
          // announce the live ones.
          if (!state.logged.some((q) => q.call === msg.call && q.end === msg.end)) state.logged.push(msg);
          if (!msg.replay) notice("logged", `Logged ${msg.call}${msg.grid ? " " + msg.grid : ""}: sent ${msg.rpt_sent ?? "?"}, rcvd ${msg.rpt_rcvd ?? "?"}`);
        }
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
    if (!Number.isFinite(hz)) return;
    send("set_freq", { [which]: Math.round(hz) });
  }

  /** Send a command; its effect arrives as a new `state` (or an `error` notice). */
  function send(type, fields = {}) {
    if (!ws || ws.readyState !== WebSocket.OPEN) {
      notice("error", "not connected to the server");
      return;
    }
    ws.send(JSON.stringify({ type, ...fields }));
  }

  let noticeId = 1;
  function notice(kind, text) {
    const n = { id: noticeId++, kind, text };
    state.notices.push(n);
    setTimeout(() => {
      const i = state.notices.indexOf(n);
      if (i >= 0) state.notices.splice(i, 1);
    }, kind === "error" ? 6000 : 8000);
  }

  connect();
  return {
    state,
    setFreq,
    send,
    /** Close for good (the page is going to the password screen). */
    close() {
      closed = true;
      ws?.close();
    },
    onRow(f) { rowListeners.add(f); return () => rowListeners.delete(f); },
    onDecodes(f) { decodeListeners.add(f); return () => decodeListeners.delete(f); },
  };
}

function defaultUrl() {
  return (location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/ws";
}
