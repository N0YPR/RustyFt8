// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// The QSO bar: status, step chips, free text and the transmit controls.
import { test, expect, expectSent } from "./fixtures.js";

const qso = (page) => page.locator(".qso");
const status = (page) => page.locator(".qso .status");
const btn = (page, name) => qso(page).getByRole("button", { name, exact: true });
const answerK1ABC = (station) =>
  station.handle({ type: "answer", slot: 1766448030, snr: -12, dt: 0.1, freq: 1234, msg: "CQ K1ABC FN42" }, () => {});

test("idle, calling CQ, working a station and free text each have a status line", async ({ page, station }) => {
  await expect(status(page)).toHaveText("Idle: reply to a decode, or Call CQ");
  await btn(page, "Call CQ").click();
  await expectSent(station, "call_cq", { slot: "next" });
  await expect(status(page)).toHaveText(`Calling CQ (${station.qso.parity} slots)`);
  await expect(qso(page).locator(".next")).toHaveText("next: CQ N0YPR DN70");

  answerK1ABC(station);
  await expect(status(page)).toHaveText("Working K1ABC · my grid goes out next");
  station.set({ tx_enable: false });
  await expect(status(page)).toHaveText("Working K1ABC · my grid is next (Enable TX is off)");
  station.set({ tx_enable: true, qso: { raw: "TNX 73" } });
  await expect(status(page)).toHaveText("Free text queued: TNX 73");
});

test("the status says what is being sent, then what was sent, until the reply comes", async ({ page, station }) => {
  answerK1ABC(station);
  await expect(status(page)).toHaveText("Working K1ABC · my grid goes out next");
  station.set({ transmitting: true, tx_msg: "K1ABC N0YPR DN70" });
  await expect(status(page)).toHaveText("Working K1ABC · sending my grid");
  station.set({ transmitting: false, tx_msg: null });
  await expect(status(page)).toHaveText("Working K1ABC · sent my grid, waiting for a reply");
  await expect(qso(page).locator(".next")).toHaveText("next: K1ABC N0YPR DN70"); // sent again unless they reply
  station.set({ qso: { tx_number: 3, progress: "roger_report" } }); // their report arrived
  await expect(status(page)).toHaveText("Working K1ABC · R + report goes out next");
  await expect(qso(page).locator(".next")).toHaveText("next: K1ABC N0YPR R-12");
});

test("TX frequency and slot parity are shown", async ({ page, station }) => {
  await expect(qso(page).locator(".meta")).toHaveText("1500 Hz · even");
  station.set({ tx: 1800, qso: { parity: "odd" } });
  await expect(qso(page).locator(".meta")).toHaveText("1800 Hz · odd");
});

test("step chips show Tx1..Tx6 and jump the QSO to that step", async ({ page, station }) => {
  answerK1ABC(station);
  const chips = page.getByRole("group", { name: "Jump to a QSO step" }).getByRole("button");
  await expect(chips).toHaveText(["GRID", "RPT", "R+RPT", "RR73", "73", "CQ"]);
  await expect(chips.nth(0)).toHaveAttribute("aria-pressed", "true");
  await expect(chips.nth(1)).toHaveAttribute("title", "Tx2: K1ABC N0YPR -12");
  await chips.nth(3).click();
  await expectSent(station, "set_tx_msg", { n: 4 });
  await expect(chips.nth(3)).toHaveAttribute("aria-pressed", "true");
  await expect(chips.nth(0)).toHaveAttribute("aria-pressed", "false");
  await expect(qso(page).locator(".next")).toHaveText("next: K1ABC N0YPR RR73");
});

test("without a partner only the CQ chip is available", async ({ page, station }) => {
  const chips = page.getByRole("group", { name: "Jump to a QSO step" }).getByRole("button");
  for (let i = 0; i < 5; i++) await expect(chips.nth(i)).toBeDisabled();
  await expect(chips.nth(5)).toBeEnabled();
});

test("free text queues a raw message and turns on Enable TX", async ({ page, station }) => {
  const input = page.getByRole("textbox", { name: "free text, 13 characters" });
  await expect(btn(page, "Send")).toBeDisabled();
  await input.fill("tnx 73 gl");
  await btn(page, "Send").click();
  await expectSent(station, "transmit", { msg: "tnx 73 gl", slot: "next" });
  await expectSent(station, "enable_tx", { on: true });
  await expect(status(page)).toHaveText("Free text queued: TNX 73 GL");
  await expect(input).toHaveValue("");
  await expect(input).toHaveAttribute("maxlength", "13");
});

test("Enable TX toggles and shows the server's state", async ({ page, station }) => {
  await expect(btn(page, "Enable")).toHaveAttribute("aria-pressed", "false");
  await btn(page, "Enable").click();
  await expectSent(station, "enable_tx", { on: true });
  await expect(btn(page, "Enable")).toHaveAttribute("aria-pressed", "true");
  await btn(page, "Enable").click();
  await expectSent(station, "enable_tx", { on: false });
  await expect(btn(page, "Enable")).toHaveAttribute("aria-pressed", "false");
});

test("Halt stops everything", async ({ page, station }) => {
  station.set({ tx_enable: true, transmitting: true, tx_msg: "CQ N0YPR DN70" });
  await expect(page.locator(".tx-pill")).toBeVisible();
  await btn(page, "Halt").click();
  await expectSent(station, "halt");
  await expect(page.locator(".tx-pill")).toBeHidden();
  await expect(btn(page, "Enable")).toHaveAttribute("aria-pressed", "false");
});

test("Stop QSO forgets the partner", async ({ page, station }) => {
  answerK1ABC(station);
  await expect(status(page)).toContainText("K1ABC");
  await btn(page, "Stop QSO").click();
  await expectSent(station, "abort");
  await expect(status(page)).toHaveText("Idle: reply to a decode, or Call CQ");
});

test("Hold TX frequency toggles", async ({ page, station }) => {
  await btn(page, "Hold").click();
  await expectSent(station, "set_hold_tx", { on: true });
  await expect(btn(page, "Hold")).toHaveAttribute("aria-pressed", "true");
  await btn(page, "Hold").click();
  await expectSent(station, "set_hold_tx", { on: false });
});

test("Tone keys a steady tone and shows it", async ({ page, station }) => {
  await btn(page, "Tone").click();
  await expectSent(station, "tone", { on: true });
  await expect(btn(page, "Tone")).toHaveAttribute("aria-pressed", "true");
  await expect(qso(page).locator(".tx-now")).toHaveText("TX tone");
  await btn(page, "Tone").click();
  await expectSent(station, "tone", { on: false });
  await expect(qso(page).locator(".tx-now")).toBeHidden();
});

test("ATU starts the radio's tuner, and is only offered with rig control", async ({ page, station }) => {
  await btn(page, "ATU").click();
  await expectSent(station, "atu_tune");
  await expect(qso(page).locator(".tx-now")).toHaveText("ATU tuning…");
  await expect(btn(page, "ATU")).toBeDisabled();
  station.set({ atu_tuning: false, rig_control: false });
  await expect(btn(page, "ATU")).toHaveCount(0);
});

test("the message going out is shown while transmitting", async ({ page, station }) => {
  station.set({ transmitting: true, tx_msg: "K1ABC N0YPR DN70" });
  await expect(qso(page).locator(".tx-now")).toHaveText("TX K1ABC N0YPR DN70");
  await expect(page.locator(".app-head .tx-pill")).toHaveText("TX");
});

test.describe("without a callsign", () => {
  test.use({ stationOpts: { call: "", grid: "" } });

  test("transmit controls are disabled and say why", async ({ page, station }) => {
    for (const name of ["Call CQ", "Enable", "Tone", "ATU"]) await expect(btn(page, name)).toBeDisabled();
    await expect(page.getByRole("textbox", { name: "free text, 13 characters" })).toBeDisabled();
    await expect(btn(page, "Halt")).toBeEnabled();
    await expect(qso(page).locator(".why")).toContainText("Set your callsign to transmit.");
    await qso(page).getByRole("button", { name: "Set it" }).click();
    await expect(page.getByRole("heading", { name: "My station" })).toBeVisible();
  });
});

test.describe("without a transmitter", () => {
  test.use({ stationOpts: { transmitter: false } });

  test("says how to attach one", async ({ page, station }) => {
    await expect(qso(page).locator(".why")).toHaveText("No transmitter: start the server with --tx-device (or --tx-wav).");
    await expect(btn(page, "Call CQ")).toBeDisabled();
  });
});

test("server errors and logged QSOs appear as notices", async ({ page, station }) => {
  station.broadcast({ type: "error", request: "tx", message: "PTT refused by the radio" });
  await expect(page.locator(".notice.error")).toHaveText("PTT refused by the radio");
  station.logged({ call: "K1ABC", grid: "FN42", rpt_sent: "-12", rpt_rcvd: "-08" });
  await expect(page.locator(".notice.logged")).toHaveText("Logged K1ABC FN42: sent -12, rcvd -08");
  await expect(page.locator(".notice.error")).toBeHidden({ timeout: 8000 });
});
