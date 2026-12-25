// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// The two decode panes: Band Activity and Rx Frequency.
import { test, expect, expectSent } from "./fixtures.js";
import { BAND, info } from "../mock/sample.js";

const band = (page) => page.getByRole("log", { name: "Band Activity" });
const rxPane = (page) => page.getByRole("log", { name: "Rx Frequency" });
const utc = (t) => new Date(t * 1000).toISOString().substring(11, 19);

test("Band Activity lists every decode under a slot separator, in frequency order", async ({ page, station }) => {
  await expect(band(page)).toContainText("Every decode, at the end of each slot.");
  const msg = station.decodes(BAND);
  await expect(band(page).locator(".dl-sep")).toHaveText(`${utc(msg.slot)} · FT8`);
  const freqs = await band(page).locator(".dl-row .n:nth-child(3)").allTextContents();
  expect(freqs.map(Number)).toEqual(BAND.map((d) => d.freq).sort((a, b) => a - b));
  const row = band(page).locator(".dl-row", { hasText: "CQ AB9QT EN55" });
  await expect(row.locator(".n").first()).toHaveText("-7");
  await expect(row.locator(".dt")).toHaveText("0.2");
});

test("a new slot gets its own separator; later passes for the same slot do not", async ({ page, station }) => {
  const first = station.decodes(BAND.slice(0, 2));
  station.decodes(BAND.slice(2, 3), { slot: first.slot, stage: "final" });
  station.decodes(BAND.slice(3, 4), { slot: first.slot + 15 });
  await expect(band(page).locator(".dl-sep")).toHaveCount(2);
  await expect(band(page).locator(".dl-row")).toHaveCount(4);
});

test("decodes already shown are not repeated when the server replays them", async ({ page, station }) => {
  const msg = station.decodes(BAND.slice(0, 2));
  station.decodes(BAND.slice(0, 2), { slot: msg.slot });
  await expect(band(page).locator(".dl-row")).toHaveCount(2);
});

test("CQs, messages to me, a-priori and rescue decodes are marked", async ({ page, station }) => {
  station.decodes([
    { snr: -5, dt: 0.1, freq: 900, msg: "CQ K1ABC FN42" },
    { snr: -9, dt: 0.1, freq: 1000, msg: "N0YPR K1ABC -09" },
    { snr: -20, dt: 0.3, freq: 1100, msg: "W1AW K2DEF R-12", ap: 2 },
    { snr: -24, dt: 0.5, freq: 1300, msg: "W1AW K3GHI RR73", ap: 9 },
  ]);
  await expect(band(page).locator(".dl-row", { hasText: "CQ K1ABC" })).toHaveClass(/\bcq\b/);
  await expect(band(page).locator(".dl-row", { hasText: "N0YPR K1ABC" })).toHaveClass(/\bme\b/);
  await expect(band(page).locator(".dl-row", { hasText: "K2DEF" })).toHaveClass(/\bap\b/);
  await expect(band(page).locator(".dl-row", { hasText: "K3GHI" })).toHaveClass(/\brescue\b/);
});

test("shows distance and country prefix from the server's info", async ({ page, station }) => {
  station.decodes([BAND[0], { snr: -1, dt: 0, freq: 700, msg: "CQ TEST" }]);
  const row = band(page).locator(".dl-row", { hasText: "CQ AB9QT" });
  await expect(row.locator(".info")).toHaveText("1520 km K");
  await expect(row.locator(".info")).toHaveAttribute("title", "United States");
  await expect(band(page).locator(".dl-row", { hasText: "CQ TEST" }).locator(".info")).toHaveText("");
});

test("Rx Frequency shows only decodes within 10 Hz of RX", async ({ page, station }) => {
  await expect(page.locator(".rx-head")).toHaveText("1500 Hz");
  station.decodes(BAND);
  await expect(rxPane(page).locator(".dl-row")).toHaveText([/AA2H KF0SPZ -04/]);
  station.set({ rx: 1200 });
  await expect(page.locator(".rx-head")).toHaveText("1200 Hz");
  station.decodes(BAND, { slot: station.history.at(-1).slot + 15 });
  await expect(rxPane(page).locator(".dl-row")).toHaveCount(2);
  await expect(rxPane(page).locator(".dl-row").last()).toContainText("CQ VE3KP FN03");
});

test("messages to me are in Rx Frequency wherever they are", async ({ page, station }) => {
  station.decodes([{ snr: -9, dt: 0.1, freq: 2400, msg: "N0YPR K1ABC FN42" }, { snr: -9, dt: 0.1, freq: 2500, msg: "W1AW K1ABC FN42" }]);
  await expect(rxPane(page).locator(".dl-row")).toHaveText([/N0YPR K1ABC FN42/]);
});

test("tapping a decode moves RX to it", async ({ page, station }) => {
  station.decodes(BAND);
  await band(page).locator(".dl-row", { hasText: "CQ JA1XYZ" }).click();
  await expectSent(station, "set_freq", { rx: 812 });
  await expect(page.locator(".rx-head")).toHaveText("812 Hz");
});

test("the reply button answers the decode as received", async ({ page, station }) => {
  const msg = station.decodes(BAND);
  await page.getByRole("button", { name: "Reply to CQ AB9QT EN55" }).first().click();
  const sent = await expectSent(station, "answer", { msg: "CQ AB9QT EN55" });
  expect(sent).toEqual({ type: "answer", slot: msg.slot, snr: -7, dt: 0.2, freq: 1554, msg: "CQ AB9QT EN55" });
  await expect(page.locator(".qso .status")).toHaveText("Working AB9QT · my grid goes out next");
  expect(station.commands("set_freq")).toEqual([]); // the reply button does not also tap the row
});

test("the info column is hidden on narrower screens", async ({ page, station }) => {
  station.decodes([{ ...BAND[0], info: info("AB9QT", "EN55", "K", { km: 1520 }) }]);
  const cell = band(page).locator(".dl-row .info").first();
  await expect(cell).toBeVisible();
  await page.setViewportSize({ width: 900, height: 800 });
  await expect(cell).toBeHidden();
});

test("what we transmit is shown in Rx Frequency, in yellow, once per transmission", async ({ page, station }) => {
  station.set({ tx: 1520, transmitting: true, tx_msg: "CQ N0YPR DN70" });
  const tx = rxPane(page).locator(".dl-row.tx");
  await expect(tx).toHaveCount(1);
  await expect(tx).toContainText("Tx");
  await expect(tx).toContainText("1520");
  await expect(tx).toContainText("CQ N0YPR DN70");
  await expect(tx).toHaveAttribute("title", "Transmitted at 1520 Hz");
  await expect(rxPane(page).locator(".dl-sep")).toHaveCount(1);
  await expect(band(page).locator(".dl-row")).toHaveCount(0);  // not in Band Activity
  station.set({ rx: 1300 });                                    // more state, same transmission
  station.set({ transmitting: false, tx_msg: null });
  await expect(page.locator(".tx-pill")).toBeHidden();
  await expect(tx).toHaveCount(1);
  await tx.click();
  expect(station.commands("set_freq")).toEqual([]);            // tapping our own line does nothing
});

test("a drive-level tone is not listed", async ({ page, station }) => {
  station.set({ tone: true, transmitting: true, tx_msg: null });
  await expect(page.locator(".tx-pill")).toBeVisible();
  await expect(rxPane(page).locator(".dl-row")).toHaveCount(0);
});

test("double-clicking a decode answers it", async ({ page, station }) => {
  const msg = station.decodes(BAND);
  await band(page).locator(".dl-row", { hasText: "CQ VK3QQ QF22" }).dblclick();
  const sent = await expectSent(station, "answer", { msg: "CQ VK3QQ QF22" });
  expect(sent.slot).toBe(msg.slot);
  await expect(page.locator(".qso .status")).toHaveText("Working VK3QQ · my grid goes out next");
});

test("two taps on different decodes are not a double-tap", async ({ page, station }) => {
  station.decodes(BAND);
  await band(page).locator(".dl-row", { hasText: "CQ VK3QQ" }).click();
  await band(page).locator(".dl-row", { hasText: "CQ JA1XYZ" }).click();
  await expectSent(station, "set_freq", { rx: 812 });
  expect(station.commands("answer")).toEqual([]);
});
