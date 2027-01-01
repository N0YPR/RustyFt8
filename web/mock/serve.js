#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// `npm run mock`: the UI with instant reload against a fake server, no radio needed.
// The fake (mock/station.js) streams a waterfall, decodes the band every slot, reports a few
// PSKReporter spots, and keys "transmissions" in the right slots when Enable TX is on. The
// stations on the band (mock/band.js) work us: answer a CQ, or call CQ, for a whole QSO.
//
//   npm run mock                 # http://localhost:5173
//   MOCK_CALL= npm run mock      # start without a callsign, as a fresh server does
//   MOCK_PORT=8099               # where the fake websocket listens (vite proxies /ws to it)
//   MOCK_PASSWORD=secret123 npm run mock   # a login, with this password
//   MOCK_PASSWORD= npm run mock            # a new server: the first browser chooses one

import { WebSocketServer } from "ws";
import { createServer } from "vite";
import { FakeStation } from "./station.js";
import { rowBins, spots, txRowBins } from "./sample.js";
import { Band } from "./band.js";
import { FakeAuth, isAuthPath } from "./auth.js";

const port = Number(process.env.MOCK_PORT || 8099);
const station = new FakeStation({ call: process.env.MOCK_CALL ?? "N0YPR", grid: process.env.MOCK_GRID ?? "DN70" });

const pw = process.env.MOCK_PASSWORD;
const auth = new FakeAuth(pw === undefined ? null : pw === "" ? { setup: true } : { password: pw });

const wss = new WebSocketServer({ host: "127.0.0.1", port, path: "/ws" });
wss.on("connection", (ws) => {
  if (!auth.allows()) return ws.close(1008, "log in first");
  const send = (m) => ws.readyState === ws.OPEN && ws.send(m instanceof Uint8Array ? m : JSON.stringify(m));
  const client = station.connect(send);
  ws.on("message", (data, binary) => { if (!binary) client.message(data.toString()); });
  ws.on("close", client.close);
});

// Six waterfall rows a second, as the server sends them. While we transmit the receiver is
// muted: nothing from the band, only our own signal (FT8's tone changes every 0.16 s, about
// once a row; a Tune tone is steady). The ATU cycle keys the radio's own carrier, not our
// audio, so it leaves the waterfall empty. Transmissions end 12.8 s into each slot, so the
// band is quiet for the rest of it.
let symbol = 0;
setInterval(() => {
  const s = station.s;
  if (s.tone) station.row(txRowBins(s.tx, null));
  else if (s.transmitting) station.row(txRowBins(s.tx, (symbol = (symbol * 5 + 3) % 8)));
  else if (s.atu_tuning) station.row(txRowBins(-1000, null));
  else station.row(rowBins(undefined, undefined, undefined, { signals: (Date.now() / 1000) % 15 < 12.8 }));
}, 1000 / 6);

// Every slot: key up at the start if the engine has something to send in it (late starts are
// allowed for the first few seconds, as WSJT-X allows), unkey at ~12.6 s, and decode at ~12 s.
// A slot we transmitted (or tuned) in decodes nothing: the receiver was muted.
const band = new Band({ me: () => station.qso.my_call, myGrid: () => station.qso.my_grid, txHz: () => station.s.tx });
let lastDecoded = 0;
let deafSlot = null;
setInterval(() => {
  const now = Date.now() / 1000;
  const slot = Math.floor(now / 15) * 15;
  const into = now - slot;
  const s = station.s;
  if (into >= 0.5 && into < 4 && !s.transmitting) {
    const text = station.startTx(slot);
    if (text) band.sent(slot, text);
  }
  if (into >= 12.6 && s.transmitting) station.endTx();
  if (s.transmitting || s.atu_tuning) deafSlot = slot;
  if (into >= 12 && lastDecoded !== slot) {
    lastDecoded = slot;
    if (deafSlot !== slot) station.decodes(band.decodesFor(slot), { slot });
  }
  if (s.atu_tuning && Math.random() < 0.2) station.set({ atu_tuning: false });
}, 250);

const report = () => station.qso.my_call && station.heard(spots());
report();
setInterval(report, 5 * 60 * 1000);

process.env.RUSTYFT8_SERVER = `127.0.0.1:${port}`;
// The login, answered by the fake (one "browser": whoever logs in, everyone is).
const authRoutes = {
  name: "fake-auth",
  configureServer(server) {
    server.middlewares.use((req, res, next) => {
      const path = new URL(req.url, "http://x").pathname;
      if (!isAuthPath(path)) return next();
      let raw = "";
      req.on("data", (c) => (raw += c));
      req.on("end", () => {
        let body = null;
        try { body = raw ? JSON.parse(raw) : null; } catch { /* none */ }
        const a = auth.answer(req.method, path, body) ?? { status: 404, body: {} };
        res.writeHead(a.status, { "Content-Type": "application/json" });
        res.end(JSON.stringify(a.body));
      });
    });
  },
};
const vite = await createServer({ configFile: new URL("../vite.config.js", import.meta.url).pathname, plugins: [authRoutes] });
await vite.listen();
vite.printUrls();
console.log(`  fake RustyFT8 server on ws://127.0.0.1:${port}/ws (callsign ${station.qso.my_call || "unset"})`);
