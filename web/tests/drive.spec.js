// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// Transmit drive and the radio's meters: the slider for everyone who can transmit; meters and
// Auto drive only from a radio that reports them (an Icom on the network).
import { test, expect, expectSent } from "./fixtures.js";

const slider = (page) => page.getByRole("slider", { name: "drive level, dB" });
const shown = (page) => page.getByTestId("drive-db");
const autoButton = (page) => page.getByRole("button", { name: "Set drive automatically" });
const meters = (page) => page.getByRole("group", { name: "radio meters" });
const ICOM = ["s", "power", "swr", "alc", "comp", "voltage", "current"];

test("a radio without meters: the drive slider, but no meters and no Auto drive", async ({ page, station }) => {
  await expect(slider(page)).toBeVisible();
  await expect(shown(page)).toHaveText("−6.0 dB"); // the fake's 0.5
  await expect(meters(page)).toHaveCount(0);
  await expect(autoButton(page)).toHaveCount(0);
  station.sendMeters([{ kind: "alc", level: 0.2, value: 40 }]); // even if some arrived
  await expect(meters(page)).toHaveCount(0);
});

test("moving the drive slider sends the level, and shows the server's", async ({ page, station }) => {
  await slider(page).fill("-10");
  const m = await expectSent(station, "set_tx_level");
  expect(m.level).toBeCloseTo(10 ** (-10 / 20), 4);
  station.set({ tx_level: 0.1 });
  await expect(shown(page)).toHaveText("−20.0 dB");
});

test.describe("an Icom that reports its meters", () => {
  test.use({ stationOpts: { meters: ICOM } });

  test("every meter it reports is shown with its reading", async ({ page, station }) => {
    station.sendMeters([
      { kind: "s", level: 0.47, value: 0 },
      { kind: "power", level: 0.56, value: 50 },
      { kind: "swr", level: 0.19, value: 1.5 },
      { kind: "alc", level: 0, value: 0 },
      { kind: "comp", level: 0, value: 0 },
      { kind: "voltage", level: 0.8, value: null },
      { kind: "current", level: 0.3, value: null },
    ]);
    const m = meters(page).getByRole("meter");
    await expect(m).toHaveCount(7);
    await expect(meters(page)).toContainText("S9");
    await expect(page.getByRole("meter", { name: "Output power" })).toHaveAttribute("aria-valuetext", "50%");
    await expect(page.getByRole("meter", { name: "SWR" })).toHaveAttribute("aria-valuetext", "1.5");
    await expect(page.getByRole("meter", { name: "Supply voltage" })).toHaveAttribute("aria-valuenow", "0.800");
    // ALC acting shows as a warning.
    station.sendMeters([{ kind: "alc", level: 0.3, value: 60 }]);
    await expect(meters(page).locator(".meter.warn")).toHaveCount(1);
  });

  test("Auto drive runs, shows that it is running, and reports the level it found", async ({ page, station }) => {
    await autoButton(page).click();
    await expectSent(station, "auto_drive");
    const stop = page.getByRole("button", { name: "Stop setting drive" });
    await expect(stop).toHaveText("Setting drive…");
    await expect(stop).toHaveAttribute("aria-busy", "true");
    station.finishAutoDrive(0.3, "Drive set to -10 dB: ALC rose at -8 dB");
    await expect(page.getByRole("status").filter({ hasText: "Drive set to" })).toHaveText("Drive set to -10 dB: ALC rose at -8 dB");
    await expect(shown(page)).toHaveText("−10.5 dB");
    await expect(autoButton(page)).toBeEnabled();
  });

  test("Auto drive can be stopped, which halts", async ({ page, station }) => {
    await autoButton(page).click();
    await page.getByRole("button", { name: "Stop setting drive" }).click();
    await expectSent(station, "halt");
    await expect(page.getByRole("status").filter({ hasText: "Drive" })).toHaveText("Drive not changed: stopped");
  });
});

test.describe("a radio with meters but neither power nor ALC (a receiver)", () => {
  test.use({ stationOpts: { meters: ["s"] } });

  test("its meters are shown, but Auto drive is not offered", async ({ page, station }) => {
    station.sendMeters([{ kind: "s", level: 0.6, value: 20 }]);
    await expect(meters(page).getByRole("meter")).toHaveCount(1);
    await expect(meters(page)).toContainText("S9+20");
    await expect(autoButton(page)).toHaveCount(0);
  });
});
