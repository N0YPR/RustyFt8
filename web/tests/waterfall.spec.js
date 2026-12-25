// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// The waterfall: drawing rows, the RX/TX flags, tap to move TX, and its display settings.
import { test, expect, litPixels } from "./fixtures.js";
import { rowBins } from "../mock/sample.js";

const SPAN = 1600 * 3.125; // the sample rows: 0..5000 Hz

/** Stream rows until the test ends. */
function stream(station) {
  const t = setInterval(() => station.row(rowBins()), 1000 / 6);
  station.row(rowBins());
  return () => clearInterval(t);
}

test.afterEach(({ station }) => station.stop?.());

test("rows are drawn into the waterfall and spectrum", async ({ page, station }) => {
  station.stop = stream(station);
  await expect.poll(() => litPixels(page, ".wf-water"), { timeout: 5000 }).toBeGreaterThan(1000);
  await expect.poll(() => litPixels(page, ".wf-spectrum"), { timeout: 5000 }).toBeGreaterThan(100);
  await expect.poll(() => litPixels(page, ".wf-scale")).toBeGreaterThan(50); // frequency labels
});

test("RX and TX flags appear once the first row gives the frequency span", async ({ page, station }) => {
  await expect(page.locator(".flag")).toHaveCount(0);
  station.row(rowBins());
  await expect(page.getByRole("button", { name: "RX 1500 Hz; drag to move" })).toBeVisible();
  await expect(page.getByRole("button", { name: "TX 1500 Hz; drag to move" })).toBeVisible();
  await expect(page.locator(".wf-hint")).toHaveText("Tap to move TX · drag a flag");
  station.set({ rx: 1000, tx: 2000 });
  await expect(page.getByRole("button", { name: "RX 1000 Hz; drag to move" })).toBeVisible();
  // The lower flag's tab points left, the higher one's right, so they never overlap.
  await expect(page.locator(".flag.rx")).toHaveClass(/\bleft\b/);
  await expect(page.locator(".flag.tx")).not.toHaveClass(/\bleft\b/);
});

test("tapping the waterfall moves TX, centring the signal on the tap", async ({ page, station }) => {
  station.row(rowBins());
  const wf = await page.locator(".wf").boundingBox();
  await page.mouse.click(wf.x + wf.width * 0.5, wf.y + wf.height * 0.7);
  await expect.poll(() => station.commands("set_freq").at(-1)?.tx).toBeCloseTo(SPAN / 2 - 25, -1);
  expect(station.commands("set_freq").at(-1).rx).toBeUndefined();
});

test("dragging a flag moves it, following along while dragging", async ({ page, station }) => {
  station.row(rowBins());
  const tab = page.getByRole("button", { name: "RX 1500 Hz; drag to move" });
  const b = await tab.boundingBox();
  const wf = await page.locator(".wf").boundingBox();
  const dx = (500 / SPAN) * wf.width; // 500 Hz to the right
  await page.mouse.move(b.x + b.width / 2, b.y + b.height / 2);
  await page.mouse.down();
  for (let i = 1; i <= 10; i++) {
    await page.mouse.move(b.x + b.width / 2 + (dx * i) / 10, b.y + b.height / 2);
    await page.waitForTimeout(30);
  }
  await expect(page.locator(".flag.rx .flag-tab")).toHaveText(/^\d{4}$/); // shows Hz while dragging
  await page.mouse.up();
  await expect.poll(() => station.commands("set_freq").at(-1)?.rx).toBeCloseTo(2000, -1);
  expect(station.commands("set_freq").length).toBeGreaterThan(1);
  expect(station.commands("set_freq").every((m) => m.tx === undefined)).toBe(true);
  await expect(page.locator(".rx-head")).toHaveText(/^(199\d|200\d) Hz$/);
});

test("the settings panel opens and closes", async ({ page, station }) => {
  const gear = page.getByRole("button", { name: "waterfall settings" });
  await expect(page.getByLabel("Range")).toHaveCount(0);
  await gear.click();
  await expect(gear).toHaveAttribute("aria-expanded", "true");
  await expect(page.getByLabel("Range")).toBeVisible();
  await gear.click();
  await expect(page.getByLabel("Range")).toHaveCount(0);
});

test("display settings apply and are remembered on this device", async ({ page, station }) => {
  await page.getByRole("button", { name: "waterfall settings" }).click();
  await page.getByLabel("Range").fill("45");
  await expect(page.locator(".sp output").first()).toHaveText("45 dB");
  await page.getByLabel("Zero").fill("-3");
  await expect(page.locator(".sp output").nth(1)).toHaveText("-3 dB");
  await page.getByLabel("palette").selectOption("fire");
  await page.getByLabel("callsign labels on the waterfall").selectOption("cq");
  await page.getByLabel("slot length for the waterfall").selectOption("FT4");
  await page.reload();
  await page.getByRole("button", { name: "waterfall settings" }).click();
  await expect(page.getByLabel("Range")).toHaveValue("45");
  await expect(page.getByLabel("palette")).toHaveValue("fire");
  await expect(page.getByLabel("callsign labels on the waterfall")).toHaveValue("cq");
  await expect(page.getByLabel("slot length for the waterfall")).toHaveValue("FT4");
});

test("callsign labels are on by default", async ({ page, station }) => {
  await page.getByRole("button", { name: "waterfall settings" }).click();
  await expect(page.getByLabel("callsign labels on the waterfall")).toHaveValue("all");
});

test.describe("an older saved setting", () => {
  test.use({ open: false });
  test("labels saved as off before version 2 are turned back on", async ({ page, station }) => {
    await page.addInitScript(() => localStorage.setItem("rustyft8.settings", JSON.stringify({ labels: "none", palette: "gray" })));
    await page.goto("/");
    await page.getByRole("button", { name: "waterfall settings" }).click();
    await expect(page.getByLabel("callsign labels on the waterfall")).toHaveValue("all");
    await expect(page.getByLabel("palette")).toHaveValue("gray");
  });
});
