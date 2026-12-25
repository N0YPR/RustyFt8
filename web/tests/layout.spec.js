// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// Responsive layout: phone (one view at a time), tablet (all on one screen), wide (QSO beside).
import { test, expect } from "./fixtures.js";
import { rowBins } from "../mock/sample.js";

const visible = (page, sel) => page.locator(sel).first().isVisible();

// Each waterfall row is 0.75 CSS px whatever the screen, so a 15 s slot (93.75 rows at 6.25
// rows/s) is ~70 px; the pane shows as much of the 1600-row history as fits.
async function expectSlotHeight(page, station) {
  station.row(rowBins());
  const water = page.locator(".wf-water");
  await expect(water).toBeVisible();
  await expect.poll(() => water.evaluate((c) => c.height)).toBe(1600);
  const { css, rows } = await water.evaluate((c) => ({ css: c.getBoundingClientRect().height, rows: c.height }));
  expect(css / rows).toBeCloseTo(0.75, 3);
  expect(15 * 6.25 * (css / rows)).toBeCloseTo(70.3, 0);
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

  test("a waterfall slot is the same height as on a big screen; more of them fit", async ({ page, station }) => {
    await page.locator(".phone-tabs").getByRole("tab", { name: "Waterfall" }).tap();
    await expectSlotHeight(page, station);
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
  test("a waterfall slot is ~70 px tall", async ({ page, station }) => {
    await expectSlotHeight(page, station);
  });

  test("the QSO sits beside the decode panes", async ({ page, station }) => {
    const panes = await page.locator(".decode-panes").boundingBox();
    const qso = await page.locator(".qso").boundingBox();
    expect(qso.x).toBeGreaterThanOrEqual(panes.x + panes.width - 1);
    expect(await visible(page, ".pane-switch")).toBe(true);
  });
});
