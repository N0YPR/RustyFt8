// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// Responsive layout: phone (one view at a time), tablet (all on one screen), wide (QSO beside).
import { test, expect } from "./fixtures.js";

const visible = (page, sel) => page.locator(sel).first().isVisible();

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
  test("the QSO sits beside the decode panes", async ({ page, station }) => {
    const panes = await page.locator(".decode-panes").boundingBox();
    const qso = await page.locator(".qso").boundingBox();
    expect(qso.x).toBeGreaterThanOrEqual(panes.x + panes.width - 1);
    expect(await visible(page, ".pane-switch")).toBe(true);
  });
});
