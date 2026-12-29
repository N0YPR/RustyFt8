// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// The header: own station (callsign and grid), the radio's dial, and the clock.
import { test, expect, expectSent } from "./fixtures.js";
import { rowBins } from "../mock/sample.js";

const ident = (page) => page.locator(".app-head .ident");
const dial = (page) => page.locator(".app-head .dial");

test("shows own callsign and grid", async ({ page, station }) => {
  await expect(ident(page)).toHaveText("N0YPR DN70");
});

test("the identity dialog sets callsign and grid on the server", async ({ page, station }) => {
  await ident(page).click();
  await expect(page.getByLabel("Callsign")).toHaveValue("N0YPR");
  await expect(page.getByLabel("Grid square")).toHaveValue("DN70");
  await page.getByLabel("Callsign").fill("w1aw");
  await page.getByLabel("Grid square").fill("fn31pr");
  await page.getByRole("button", { name: "Save" }).click();
  await expectSent(station, "set_identity", { call: "w1aw", grid: "fn31pr" });
  await expect(page.getByRole("heading", { name: "My station" })).toBeHidden();
  await expect(ident(page)).toHaveText("W1AW FN31pr");
});

test("Cancel and tapping outside leave the identity unchanged", async ({ page, station }) => {
  await ident(page).click();
  await page.getByLabel("Callsign").fill("K9XXX");
  await page.getByRole("button", { name: "Cancel" }).click();
  await ident(page).click();
  await page.locator(".backdrop").click({ position: { x: 5, y: 5 } });
  await expect(page.getByRole("heading", { name: "My station" })).toBeHidden();
  expect(station.commands("set_identity")).toEqual([]);
  await expect(ident(page)).toHaveText("N0YPR DN70");
});

test("the server refuses an identity change mid-QSO, with a notice", async ({ page, station }) => {
  station.set({ tx_enable: true });
  await ident(page).click();
  await page.getByLabel("Callsign").fill("W1AW");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.locator(".notice.error")).toHaveText("not while a QSO is in progress");
  await expect(ident(page)).toHaveText("N0YPR DN70");
});

test.describe("a fresh server", () => {
  test.use({ stationOpts: { call: "", grid: "" } });
  test("asks for a callsign", async ({ page, station }) => {
    await expect(ident(page)).toHaveText("set call");
  });
});

test("shows the dial frequency and band", async ({ page, station }) => {
  await expect(dial(page)).toHaveText("14.074 20m");
  station.set({ dial: 3_573_000 });
  await expect(dial(page)).toHaveText("3.573 80m");
  station.set({ dial: 4_100_000 });
  await expect(dial(page)).toHaveText("4.100");
  station.set({ dial: null });
  await expect(dial(page)).toHaveCount(0);
});

test("tapping the dial tunes the radio", async ({ page, station }) => {
  page.once("dialog", (d) => d.accept("7074"));
  await dial(page).click();
  await expectSent(station, "set_dial", { hz: 7_074_000 });
  await expect(dial(page)).toHaveText("7.074 40m");
});

test("the dial is read-only without rig control", async ({ page, station }) => {
  station.set({ rig_control: false });
  await expect(dial(page)).toBeDisabled();
  await expect(dial(page)).toHaveAttribute("title", "Dial (read-only: no rig control)");
});

test("the clock follows the waterfall's UTC time", async ({ page, station }) => {
  await expect(page.locator(".app-head .clock")).toHaveText("--:--:--");
  station.row(rowBins(), { time: Date.UTC(2026, 11, 25, 15, 52, 53) / 1000 });
  await expect(page.locator(".app-head .clock")).toHaveText("15:52:53");
});
