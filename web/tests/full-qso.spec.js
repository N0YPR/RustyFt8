// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// Whole QSOs through the UI: the fake server's engine and simulated stations (mock/band.js)
// on the other end, with the test stepping through the slots so nothing depends on the clock.
import { test, expect } from "./fixtures.js";
import { Band } from "../mock/band.js";
import { lastSlot, parityOf } from "../mock/station.js";

const band = (page) => page.getByRole("log", { name: "Band Activity" });
const rxPane = (page) => page.getByRole("log", { name: "Rx Frequency" });
const status = (page) => page.locator(".qso .status");
const chip = (page, label) => page.getByRole("group", { name: "Jump to a QSO step" }).getByRole("button", { name: label, exact: true });

/** A band whose stations always hear us (or, with `deaf`, miss the next N of our messages). */
function sim(station, { deaf = 0 } = {}) {
  const b = new Band({ me: () => station.qso.my_call, myGrid: () => station.qso.my_grid, txHz: () => station.s.tx, random: () => 0 });
  b.random = () => (deaf-- > 0 ? 0.99 : 0);
  return b;
}

/** One slot: transmit if the engine has something due, else decode what the band sends. */
function slotTick(station, b, slot) {
  const text = station.startTx(slot);
  if (text) {
    b.sent(slot, text);
    station.endTx();
    return { sent: text };
  }
  station.decodes(b.decodesFor(slot, { jitter: false }), { slot });
  return { heard: true };
}

test("answering a CQ: double-tap it, then the QSO runs to the log by itself", async ({ page, station }) => {
  const b = sim(station);
  let slot = lastSlot();
  station.decodes(b.decodesFor(slot, { jitter: false }), { slot });
  await band(page).locator(".dl-row", { hasText: "CQ AB9QT EN55" }).dblclick();
  await expect(status(page)).toHaveText("Working AB9QT · my grid goes out next");
  expect(station.qso.parity).toBe(parityOf(slot + 15));

  // Our slot: sending, then sent and waiting.
  expect(station.startTx((slot += 15))).toBe("AB9QT N0YPR DN70");
  b.sent(slot, "AB9QT N0YPR DN70");
  await expect(status(page)).toHaveText("Working AB9QT · sending my grid");
  station.endTx();
  await expect(status(page)).toHaveText("Working AB9QT · sent my grid, waiting for a reply");
  await expect(rxPane(page).locator(".dl-row.tx", { hasText: "AB9QT N0YPR DN70" })).toBeVisible();

  slotTick(station, b, (slot += 15)); // AB9QT sends us a report
  await expect(rxPane(page).locator(".dl-row.me", { hasText: "N0YPR AB9QT -20" })).toBeVisible();
  await expect(chip(page, "R+RPT")).toHaveAttribute("aria-pressed", "true");

  expect(slotTick(station, b, (slot += 15))).toEqual({ sent: "AB9QT N0YPR R-07" });
  await expect(status(page)).toHaveText("Working AB9QT · sent R + report, waiting for a reply");

  slotTick(station, b, (slot += 15)); // RR73
  await expect(rxPane(page).locator(".dl-row.me", { hasText: "N0YPR AB9QT RR73" })).toBeVisible();
  await expect(chip(page, "73")).toHaveAttribute("aria-pressed", "true");

  expect(slotTick(station, b, (slot += 15))).toEqual({ sent: "AB9QT N0YPR 73" });
  await expect(page.locator(".notice.logged")).toHaveText("Logged AB9QT EN55: sent -07, rcvd -20");
  await expect(status(page)).toHaveText("Idle: reply to a decode, or Call CQ");
  await expect(page.locator(".qso").getByRole("button", { name: "Enable", exact: true })).toHaveAttribute("aria-pressed", "false");
  expect(slotTick(station, b, (slot += 15))).toEqual({ heard: true }); // nothing more goes out
});

test("calling CQ: a station answers and the QSO runs to the log", async ({ page, station }) => {
  const b = sim(station);
  await page.locator(".qso").getByRole("button", { name: "Call CQ" }).click();
  await expect(status(page)).toHaveText(/^Calling CQ/);
  let slot = lastSlot();
  while (parityOf(slot) !== station.qso.parity) slot += 15;

  expect(slotTick(station, b, slot)).toEqual({ sent: "CQ N0YPR DN70" });
  slotTick(station, b, (slot += 15)); // K1SIM answers
  await expect(status(page)).toHaveText("Working K1SIM · a report goes out next");
  await expect(rxPane(page).locator(".dl-row.me", { hasText: "N0YPR K1SIM FN42" })).toBeVisible();

  expect(slotTick(station, b, (slot += 15))).toEqual({ sent: "K1SIM N0YPR -20" });
  slotTick(station, b, (slot += 15)); // R-20
  await expect(chip(page, "RR73")).toHaveAttribute("aria-pressed", "true");

  expect(slotTick(station, b, (slot += 15))).toEqual({ sent: "K1SIM N0YPR RR73" });
  await expect(page.locator(".notice.logged")).toHaveText("Logged K1SIM FN42: sent -20, rcvd -20");
  slotTick(station, b, (slot += 15)); // their 73 changes nothing
  await expect(rxPane(page).locator(".dl-row.me", { hasText: "N0YPR K1SIM 73" })).toBeVisible();
  await expect(status(page)).toHaveText("Idle: reply to a decode, or Call CQ");
});

test("a message that goes unanswered is sent again", async ({ page, station }) => {
  const b = sim(station, { deaf: 1 });
  let slot = lastSlot();
  station.decodes(b.decodesFor(slot, { jitter: false }), { slot });
  await page.getByRole("button", { name: "Reply to CQ VE3KP FN03" }).first().click();
  expect(slotTick(station, b, (slot += 15))).toEqual({ sent: "VE3KP N0YPR DN70" }); // not heard
  slotTick(station, b, (slot += 15));
  await expect(status(page)).toHaveText("Working VE3KP · sent my grid, waiting for a reply");
  expect(slotTick(station, b, (slot += 15))).toEqual({ sent: "VE3KP N0YPR DN70" }); // again; heard now
  slotTick(station, b, (slot += 15));
  await expect(rxPane(page).locator(".dl-row.me", { hasText: "N0YPR VE3KP" })).toBeVisible();
  await expect(chip(page, "R+RPT")).toHaveAttribute("aria-pressed", "true");
});

test("the station we are working stops calling CQ meanwhile", async ({ page, station }) => {
  const b = sim(station);
  let slot = lastSlot();
  station.decodes(b.decodesFor(slot, { jitter: false }), { slot });
  await page.getByRole("button", { name: "Reply to CQ JA1XYZ PM95" }).first().click();
  slotTick(station, b, (slot += 15));
  slotTick(station, b, (slot += 15));
  const cqs = band(page).locator(".dl-row", { hasText: "CQ JA1XYZ" });
  await expect(band(page).locator(".dl-row", { hasText: "N0YPR JA1XYZ" })).toBeVisible();
  await expect(cqs).toHaveCount(1); // only the CQ we answered
});
