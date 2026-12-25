#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// `npm run mock`: the UI with instant reload against a fake server, no radio needed.
// The fake (mock/station.js) streams a waterfall, decodes the same band every slot, reports
// a few PSKReporter spots, and keys "transmissions" in the right slots when Enable TX is on.
//
//   npm run mock                 # http://localhost:5173
//   MOCK_CALL= npm run mock      # start without a callsign, as a fresh server does
//   MOCK_PORT=8099               # where the fake websocket listens (vite proxies /ws to it)

import { WebSocketServer } from "ws";
import { createServer } from "vite";
import { FakeStation } from "./station.js";
import { BAND, rowBins, spots, txRowBins } from "./sample.js";

const port = Number(process.env.MOCK_PORT || 8099);
const station = new FakeStation({ call: process.env.MOCK_CALL ?? "N0YPR", grid: process.env.MOCK_GRID ?? "DN70" });

const wss = new WebSocketServer({ host: "127.0.0.1", port, path: "/ws" });
wss.on("connection", (ws) => {
  const send = (m) => ws.readyState === ws.OPEN && ws.send(m instanceof Uint8Array ? m : JSON.stringify(m));
  const client = station.connect(send);
  ws.on("message", (data, binary) => { if (!binary) client.message(data.toString()); });
  ws.on("close", client.close);
});

// Six waterfall rows a second, as the server sends them. While we transmit the receiver is
// muted: nothing from the band, only our own signal (FT8's tone changes every 0.16 s, about
// once a row; a Tune tone is steady). The ATU cycle keys the radio's own carrier, not our
// audio, so it leaves the waterfall empty.
let symbol = 0;
setInterval(() => {
  const s = station.s;
  if (s.tone) station.row(txRowBins(s.tx, null));
  else if (s.transmitting) station.row(txRowBins(s.tx, (symbol = (symbol * 5 + 3) % 8)));
  else if (s.atu_tuning) station.row(txRowBins(-1000, null));
  else station.row(rowBins());
}, 1000 / 6);

// Every slot: decodes at ~12 s, and transmissions when enabled. A slot we transmitted in
// (or tuned in) decodes nothing: the receiver was muted.
let lastDecoded = 0;
let deafSlot = null;
setInterval(() => {
  const now = Date.now() / 1000;
  const slot = Math.floor(now / 15) * 15;
  const into = now - slot;
  const parity = Math.round(slot / 15) % 2 === 0 ? "even" : "odd";
  if (into >= 12 && lastDecoded !== slot) {
    lastDecoded = slot;
    const jitter = (d) => ({ ...d, snr: d.snr + Math.round(Math.random() * 4 - 2), freq: d.freq + Math.round(Math.random() * 6 - 3) });
    if (deafSlot !== slot) station.decodes(BAND.filter(() => Math.random() < 0.8).map(jitter), { slot });
  }
  const s = station.s, q = station.qso;
  const due = s.tx_enable && q.parity === parity && into >= 0.5 && into < 13.1;
  if (due && !s.transmitting) {
    const msg = q.raw || q.messages[q.tx_number - 1];
    if (msg) station.set({ transmitting: true, tx_msg: msg });
  } else if (!due && s.transmitting && !s.tone) {
    station.set({ transmitting: false, tx_msg: null });
  }
  if (s.transmitting || s.atu_tuning) deafSlot = slot;
  if (s.atu_tuning && Math.random() < 0.2) station.set({ atu_tuning: false });
}, 250);

const report = () => station.qso.my_call && station.heard(spots());
report();
setInterval(report, 5 * 60 * 1000);

process.env.RUSTYFT8_SERVER = `127.0.0.1:${port}`;
const vite = await createServer({ configFile: new URL("../vite.config.js", import.meta.url).pathname });
await vite.listen();
vite.printUrls();
console.log(`  fake RustyFT8 server on ws://127.0.0.1:${port}/ws (callsign ${station.qso.my_call || "unset"})`);
