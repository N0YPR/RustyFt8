// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// RX and TX audio frequencies: the bar at the bottom.
import { test, expect, expectSent } from "./fixtures.js";

const field = (page, k) => page.getByRole("textbox", { name: `${k} frequency, Hz` });

test("shows RX and TX from the server", async ({ page, station }) => {
  await expect(field(page, "Rx")).toHaveValue("1500");
  station.set({ rx: 1234, tx: 2100 });
  await expect(field(page, "Rx")).toHaveValue("1234");
  await expect(field(page, "Tx")).toHaveValue("2100");
});

test("− and + step by 10 Hz", async ({ page, station }) => {
  await page.getByRole("button", { name: "Rx up 10 Hz" }).click();
  await expectSent(station, "set_freq", { rx: 1510 });
  await expect(field(page, "Rx")).toHaveValue("1510");
  await page.getByRole("button", { name: "Tx down 10 Hz" }).click();
  await expectSent(station, "set_freq", { tx: 1490 });
  await expect(field(page, "Tx")).toHaveValue("1490");
});

test("typing a frequency sets it; the server clamps it", async ({ page, station }) => {
  await field(page, "Tx").fill("1777");
  await field(page, "Tx").press("Enter");
  await expectSent(station, "set_freq", { tx: 1777 });
  await expect(field(page, "Tx")).toHaveValue("1777");
  await field(page, "Rx").fill("9999");
  await field(page, "Rx").press("Enter");
  await expect(field(page, "Rx")).toHaveValue("5000");
});

test("rubbish typed in is put back", async ({ page, station }) => {
  await field(page, "Rx").fill("abc");
  await field(page, "Rx").press("Enter");
  await expect(field(page, "Rx")).toHaveValue("1500");
  expect(station.commands("set_freq")).toEqual([]);
});

test("←Tx and ←Rx copy one to the other", async ({ page, station }) => {
  station.set({ rx: 1100, tx: 1900 });
  await page.getByRole("button", { name: "set Rx to the Tx frequency" }).click();
  await expectSent(station, "set_freq", { rx: 1900 });
  station.set({ rx: 1300 });
  await page.getByRole("button", { name: "set Tx to the Rx frequency" }).click();
  await expectSent(station, "set_freq", { tx: 1300 });
  await expect(field(page, "Tx")).toHaveValue("1300");
});
