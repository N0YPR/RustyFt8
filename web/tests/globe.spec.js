// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// The globe: who we hear (decodes with a grid) and who hears us (PSKReporter).
import { test, expect, litPixels } from "./fixtures.js";
import { BAND, spots, info, gridCentre } from "../mock/sample.js";

const globe = (page) => page.locator(".globe");
// The legend's buttons, in order: Heard (we decoded them), Heard me (PSKReporter), Both, QSO.
const KIND = { "Heard": 0, "Heard me": 1, "Both": 2, "QSO": 3 };
const legend = (page, label) => globe(page).locator(".legend button").nth(KIND[label]);
const count = (page, label) => legend(page, label).locator("b");

async function showGlobe(page) {
  await page.getByRole("tab", { name: "Globe" }).click();
  await expect(page.getByRole("tab", { name: "Globe" })).toHaveAttribute("aria-selected", "true");
}

test("the top pane switches between waterfall and globe", async ({ page, station }) => {
  const water = page.locator(".wf-water");
  await expect(water).toBeVisible();
  await expect(globe(page)).toBeHidden();
  await showGlobe(page);
  await expect(globe(page)).toBeVisible();
  await expect(water).toBeHidden();
  await page.getByRole("tab", { name: "Waterfall" }).click();
  await expect(water).toBeVisible();
});

test("the choice of pane is remembered", async ({ page, station }) => {
  await showGlobe(page);
  await page.reload();
  await expect(globe(page)).toBeVisible();
});

test("the HUD shows own station, the window and PSKReporter's status", async ({ page, station }) => {
  await showGlobe(page);
  const hud = globe(page).locator(".hud");
  await expect(hud).toContainText("N0YPR DN70 · last 10 min");
  await expect(hud).toContainText("PSKReporter: waiting for the first report…");
  station.heard(spots(), { minutes: 30 });
  await expect(hud).toContainText("last 30 min");
  await expect(hud).toContainText("PSKReporter: updated just now");
  station.heard(spots(), { error: "HTTP 503", generated: Date.now() / 1000 - 600 });
  await expect(hud).toContainText("PSKReporter: HTTP 503");
});

test.describe("without a grid", () => {
  test.use({ stationOpts: { grid: "" } });
  test("asks for one", async ({ page, station }) => {
    await showGlobe(page);
    await expect(globe(page).locator(".hud")).toContainText("Set your grid (tap your callsign above) to see the globe.");
  });
});

test.describe("without a callsign", () => {
  test.use({ stationOpts: { call: "", grid: "" } });
  test("PSKReporter needs one", async ({ page, station }) => {
    await showGlobe(page);
    await expect(globe(page).locator(".hud")).toContainText("PSKReporter: set your callsign");
  });
});

test("counts stations we hear, that hear us, and both", async ({ page, station }) => {
  await showGlobe(page);
  station.decodes(BAND); // five carry a grid: AB9QT, JA1XYZ, EA8ABC, VK3QQ, VE3KP
  await expect(count(page, "Heard")).toHaveText("5");
  const s = spots();
  const [lat, lon] = gridCentre("EN55");
  station.heard([...s, { call: "AB9QT", grid: "EN55", snr: -9, freq: 14_075_000, mode: "FT8", time: Date.now() / 1000 - 60, lat, lon }]);
  await expect(count(page, "Heard me")).toHaveText(String(s.length));
  await expect(count(page, "Both")).toHaveText("1");
  await expect(count(page, "Heard")).toHaveText("4");
});

test("stations older than the window are left out", async ({ page, station }) => {
  await showGlobe(page);
  const now = Date.now() / 1000;
  station.decodes(BAND.slice(0, 1), { slot: now - 11 * 60 });     // AB9QT, 11 minutes ago
  station.decodes(BAND.slice(3, 4), { slot: now - 2 * 60 });      // JA1XYZ, 2 minutes ago
  station.heard([{ call: "G4OLD", grid: "IO91", snr: -10, freq: 14_075_000, mode: "FT8", time: now - 900, lat: 51.5, lon: -1 }]);
  await expect(count(page, "Heard")).toHaveText("1");
  await expect(count(page, "Heard me")).toHaveText("0");
});

test("the legend hides and shows each kind", async ({ page, station }) => {
  await showGlobe(page);
  station.heard(spots());
  const btn = legend(page, "Heard me");
  await btn.click();
  await expect(btn).toHaveClass(/\boff\b/);
  await btn.click();
  await expect(btn).not.toHaveClass(/\boff\b/);
});

test("tapping a station shows what we know about it", async ({ page, station }) => {
  await showGlobe(page);
  // A station in our own grid square is drawn where the globe is centred: on home.
  station.decodes([{ snr: -4, dt: 0.1, freq: 1400, msg: "CQ K0NEAR DN70", info: info("K0NEAR", "DN70", "K", { km: 0 }) }]);
  await expect(count(page, "Heard")).toHaveText("1");
  const box = await globe(page).locator("canvas").boundingBox();
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  const card = globe(page).locator(".info");
  await expect(card).toContainText("K0NEAR");
  await expect(card).toContainText("We hear them: -4 dB");
  await expect(card).toContainText("14.075 MHz FT8"); // dial 14.074 MHz + 1400 Hz audio
});

test("the globe is drawn", async ({ page, station }) => {
  await showGlobe(page);
  station.heard(spots());
  await expect.poll(() => litPixels(page, ".globe canvas"), { timeout: 5000 }).toBeGreaterThan(1000);
});

const settingsGroup = (page) => page.getByRole("group", { name: "globe settings" });
const qso = (call, grid, extra = {}) => ({
  call, grid, rpt_sent: "-07", rpt_rcvd: "-12", freq: 1400, my_grid: "DN70",
  start: Date.now() / 1000 - 120, end: Date.now() / 1000 - 60, ...extra,
});

test("the gear opens the settings for whichever pane is showing", async ({ page, station }) => {
  await page.getByRole("button", { name: "waterfall settings" }).click();
  await expect(page.getByLabel("Range")).toBeVisible();
  await showGlobe(page);
  await expect(page.getByLabel("Range")).toHaveCount(0);
  await expect(settingsGroup(page)).toBeVisible();
  await expect(page.getByRole("button", { name: "globe settings" })).toHaveAttribute("aria-expanded", "true");
  await page.getByRole("button", { name: "globe settings" }).click();
  await expect(settingsGroup(page)).toHaveCount(0);
});

test("completed QSOs are counted and shown all session, past the window", async ({ page, station }) => {
  await showGlobe(page);
  station.logged(qso("K1ABC", "FN42", { end: Date.now() / 1000 - 3600 })); // an hour ago
  await expect(page.locator(".notice.logged")).toHaveText("Logged K1ABC FN42: sent -07, rcvd -12");
  await expect(count(page, "QSO")).toHaveText("1");
  await expect.poll(() => litPixels(page, ".globe canvas"), { timeout: 5000 }).toBeGreaterThan(1000);
});

test("a station worked is drawn as a QSO even while we still hear it", async ({ page, station }) => {
  await showGlobe(page);
  station.decodes([BAND[0]]); // AB9QT
  await expect(count(page, "Heard")).toHaveText("1");
  station.logged(qso("AB9QT", "EN55"));
  await expect(count(page, "QSO")).toHaveText("1");
  await expect(count(page, "Heard")).toHaveText("0");
});

test("tapping a QSO shows the reports exchanged", async ({ page, station }) => {
  await showGlobe(page);
  station.logged(qso("K0NEAR", "DN70")); // drawn on home, where the globe is centred
  await expect(count(page, "QSO")).toHaveText("1");
  const box = await globe(page).locator("canvas").boundingBox();
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await expect(globe(page).locator(".info")).toContainText("Worked: sent -07, rcvd -12 · 1 min ago");
});

test("a QSO without a grid is placed by a decode from that station", async ({ page, station }) => {
  await showGlobe(page);
  station.logged(qso("JA1XYZ", null));
  await expect(count(page, "QSO")).toHaveText("0"); // nowhere to put it yet
  station.decodes([BAND[3]]); // CQ JA1XYZ PM95
  await expect(count(page, "QSO")).toHaveText("1");
});

test.describe("QSOs logged before the page opened", () => {
  test.use({ open: false });
  test("are replayed by the server, shown, and not announced again", async ({ page, station }) => {
    station.logged(qso("K1ABC", "FN42"));
    station.logged(qso("W1AW", "FN31"));
    await page.goto("/");
    await showGlobe(page);
    await expect(count(page, "QSO")).toHaveText("2");
    await expect(page.locator(".notice.logged")).toHaveCount(0);
    await station.routes.at(-1).close(); // and a reconnect does not count them twice
    await expect(page.getByTitle("connected", { exact: true })).toBeVisible({ timeout: 5000 });
    await expect.poll(() => station.connections).toBe(2);
    await expect(count(page, "QSO")).toHaveText("2");
  });
});

test("the settings choose what is shown, and the legend switches the same settings", async ({ page, station }) => {
  await showGlobe(page);
  await page.getByRole("button", { name: "globe settings" }).click();
  const heardMe = settingsGroup(page).getByRole("checkbox", { name: /Heard me/ });
  await expect(heardMe).toBeChecked();
  await heardMe.uncheck();
  await expect(legend(page, "Heard me")).toHaveAttribute("aria-pressed", "false");
  await expect(legend(page, "Heard me")).toHaveClass(/\boff\b/);
  await legend(page, "QSO").click();
  await expect(settingsGroup(page).getByRole("checkbox", { name: /QSO/ })).not.toBeChecked();
  await page.reload();
  await showGlobe(page);
  await expect(legend(page, "Heard me")).toHaveAttribute("aria-pressed", "false");
  await expect(legend(page, "QSO")).toHaveAttribute("aria-pressed", "false");
  await expect(legend(page, "Heard")).toHaveAttribute("aria-pressed", "true");
});

test("Only CQs leaves out stations heard working someone else", async ({ page, station }) => {
  await showGlobe(page);
  station.decodes([...BAND, { snr: -3, dt: 0.1, freq: 2600, msg: "W1AW K1XYZ FN31", info: info("K1XYZ", "FN31", "K") }]);
  await expect(count(page, "Heard")).toHaveText("6");
  await page.getByRole("button", { name: "globe settings" }).click();
  await page.getByLabel("stations we hear").selectOption("cq");
  await expect(count(page, "Heard")).toHaveText("5");
});
