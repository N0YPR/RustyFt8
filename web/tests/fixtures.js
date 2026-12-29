// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// The `station` fixture: a FakeStation (mock/station.js) behind the page's websocket. The
// page's /ws never reaches the network; Playwright hands each connection to the fake, which
// answers as the server would. Tests push decodes, rows and reports through it and check the
// commands the UI sent with `station.commands(type)` or `expectSent`.
//
//   test.use({ stationOpts: { call: "" } });   // a fresh server: no callsign yet
//   test.use({ open: false });                  // don't load the page (to set things up first)

import { test as base, expect } from "@playwright/test";
import { FakeStation } from "../mock/station.js";

export const test = base.extend({
  stationOpts: [{}, { option: true }],
  open: [true, { option: true }],
  station: async ({ page, stationOpts, open }, use) => {
    const station = new FakeStation(stationOpts);
    station.connections = 0;
    station.routes = [];
    await page.routeWebSocket("**/ws", (ws) => {
      station.connections++;
      station.routes.push(ws);
      const client = station.connect((m) => ws.send(m instanceof Uint8Array ? Buffer.from(m) : JSON.stringify(m)));
      ws.onMessage((m) => { if (typeof m === "string") client.message(m); });
      ws.onClose(() => client.close());
    });
    if (open) {
      await page.goto("/");
      await expect(page.getByTitle("connected", { exact: true })).toBeVisible();
    }
    await use(station);
  },
});

/** Wait until the UI has sent a command of `type` matching `fields`; returns it. */
export async function expectSent(station, type, fields = {}) {
  await expect.poll(() => station.commands(type).some((m) => matches(m, fields)), {
    message: `expected a ${type} command with ${JSON.stringify(fields)}; got ${JSON.stringify(station.commands(type))}`,
  }).toBe(true);
  return station.commands(type).findLast((m) => matches(m, fields));
}

const matches = (m, fields) => Object.entries(fields).every(([k, v]) => JSON.stringify(m[k]) === JSON.stringify(v));

/** How many pixels of a canvas are not (near) black. */
export function litPixels(page, selector) {
  return page.locator(selector).evaluate((c) => {
    const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
    let n = 0;
    for (let i = 0; i < d.length; i += 4) if (d[i] + d[i + 1] + d[i + 2] > 60) n++;
    return n;
  });
}

export { expect };

