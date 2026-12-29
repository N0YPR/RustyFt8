// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// Responsive layout: phone (one view at a time), tablet (all on one screen), wide (QSO beside).
import { test, expect } from "./fixtures.js";

const visible = (page, sel) => page.locator(sel).first().isVisible();

// Every receive period is 26 CSS px tall whatever the screen (a little more than a line of
// text), and the live spectrum above it one and a half periods. Measured from what is drawn:
// a minute of quiet rows, then the distance between the period lines.
async function expectPeriodHeights(page, station) {
  const now = Date.now() / 1000;
  for (let t = Math.floor(now / 15) * 15 - 60 + 0.08; t < now; t += 0.16) station.row(new Uint8Array(1120), { time: t });
  const water = page.locator(".wf-water");
  await expect(water).toBeVisible();
  const lines = () => water.evaluate((c) => {
    const d = c.getContext("2d").getImageData(Math.floor(c.width * 0.6), 0, 1, c.height).data;
    const at = [];
    for (let y = 0; y < c.height; y++) if (d[y * 4] > 100) at.push(y);
    return at;
  });
  await expect.poll(async () => (await lines()).length).toBeGreaterThanOrEqual(3);
  const at = await lines();
  for (let i = 1; i < at.length; i++) expect(Math.abs(at[i] - at[i - 1] - 26)).toBeLessThanOrEqual(1);
  const box = await water.boundingBox();
  expect(box.height).toBe(await water.evaluate((c) => c.height)); // one canvas pixel per CSS pixel
  expect((await page.locator(".wf-spectrum").boundingBox()).height).toBeCloseTo(39, 0);
}

test.describe("phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("tabs switch between Decodes, Waterfall and Globe", async ({ page, station }) => {
    const tabs = page.locator(".phone-tabs").getByRole("tab");
    await expect(tabs).toHaveText(["Decodes", "Waterfall", "Globe"]);
    await expect(tabs.nth(0)).toHaveAttribute("aria-selected", "true");
    await expect(page.getByRole("log", { name: "Band Activity" })).toBeVisible();
    await expect(page.locator(".wf-pane")).toBeHidden();

    await tabs.nth(1).tap();
    await expect(page.locator(".wf-water")).toBeVisible();
    await expect(page.getByRole("log", { name: "Band Activity" })).toBeHidden();

    await tabs.nth(2).tap();
    await expect(page.locator(".globe")).toBeVisible();
    await expect(page.locator(".wf-water")).toBeHidden();

    await tabs.nth(0).tap();
    await expect(page.locator(".qso")).toBeVisible();
  });

  test("double-tapping a decode answers it", async ({ page, station }) => {
    station.decodes([{ snr: -5, dt: 0.1, freq: 900, msg: "CQ K1ABC FN42" }]);
    const row = page.getByRole("log", { name: "Band Activity" }).locator(".dl-row");
    await row.tap();
    await row.tap();
    await expect.poll(() => station.commands("answer").length).toBe(1);
    expect(station.commands("answer")[0].msg).toBe("CQ K1ABC FN42");
  });

  test("receive periods and the spectrum are the same height as on a big screen", async ({ page, station }) => {
    await page.locator(".phone-tabs").getByRole("tab", { name: "Waterfall" }).tap();
    await expectPeriodHeights(page, station);
  });

  test("the desktop pane switch is not shown", async ({ page, station }) => {
    await expect(page.locator(".pane-switch")).toBeHidden();
  });

  test("the frequency bar stays on screen and nothing scrolls sideways", async ({ page, station }) => {
    await expect(page.getByRole("textbox", { name: "Rx frequency, Hz" })).toBeInViewport();
    await expect(page.getByRole("textbox", { name: "Tx frequency, Hz" })).toBeInViewport();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  });
});

test.describe("tablet", () => {
  test.use({ viewport: { width: 820, height: 1180 }, hasTouch: true });

  test("waterfall, both decode panes and the QSO are on one screen", async ({ page, station }) => {
    await expect(page.locator(".phone-tabs")).toBeHidden();
    for (const sel of [".wf-water", ".qso", ".fb"]) await expect(page.locator(sel)).toBeInViewport();
    await expect(page.getByRole("log", { name: "Band Activity" })).toBeInViewport();
    await expect(page.getByRole("log", { name: "Rx Frequency" })).toBeInViewport();
    // QSO under the decode panes.
    const panes = await page.locator(".decode-panes").boundingBox();
    const qso = await page.locator(".qso").boundingBox();
    expect(qso.y).toBeGreaterThanOrEqual(panes.y + panes.height - 1);
  });
});

test.describe("wide", () => {
  test("a receive period is 26 px tall and the spectrum one and a half periods", async ({ page, station }) => {
    await expectPeriodHeights(page, station);
  });

  test("the QSO sits beside the decode panes", async ({ page, station }) => {
    const panes = await page.locator(".decode-panes").boundingBox();
    const qso = await page.locator(".qso").boundingBox();
    expect(qso.x).toBeGreaterThanOrEqual(panes.x + panes.width - 1);
    expect(await visible(page, ".pane-switch")).toBe(true);
  });
});
