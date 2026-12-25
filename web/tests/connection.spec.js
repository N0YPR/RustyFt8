// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// The connection to the server: status, reconnecting, and history replayed on reconnect.
import { test, expect } from "./fixtures.js";
import { BAND, rowBins } from "../mock/sample.js";

test("shows connecting, then connected and waiting for audio", async ({ page, station }) => {
  await expect(page.getByTitle("connected", { exact: true })).toBeVisible();
  await expect(page.locator(".app-head .status")).toHaveText("connected, waiting for audio");
});

test("shows the waterfall row rate once rows arrive", async ({ page, station }) => {
  const timer = setInterval(() => station.row(rowBins()), 1000 / 6);
  try {
    await expect(page.locator(".app-head .status")).toHaveText(/\d+\.\d rows\/s/, { timeout: 6000 });
  } finally {
    clearInterval(timer);
  }
});

test("reconnects after the server goes away, without duplicating decodes", async ({ page, station }) => {
  station.decodes(BAND.slice(0, 3));
  const rows = page.getByRole("log", { name: "Band Activity" }).locator(".dl-row");
  await expect(rows).toHaveCount(3);

  await station.routes.at(-1).close();
  await expect(page.getByTitle("disconnected")).toBeVisible();
  await expect(page.locator(".app-head .status")).toHaveText("connecting…");

  // The client retries after a second; the server replays its history on connect.
  await expect(page.getByTitle("connected", { exact: true })).toBeVisible({ timeout: 5000 });
  expect(station.connections).toBe(2);
  await expect(rows).toHaveCount(3);
});

test("a command sent while disconnected says so", async ({ page, station }) => {
  await station.routes.at(-1).close();
  await expect(page.getByTitle("disconnected")).toBeVisible();
  await page.getByRole("button", { name: "Halt" }).click();
  await expect(page.locator(".notice.error")).toHaveText("not connected to the server");
});
