// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// How brightly a station is drawn as it ages (no browser needed).
import { test, expect } from "@playwright/test";
import { intensity } from "../src/lib/globe.js";

test("stations hold full brightness for a minute, fade, then vanish at the window", () => {
  expect(intensity(0, 10)).toBe(1);
  expect(intensity(1, 10)).toBe(1);
  expect(intensity(2, 10)).toBeCloseTo(0.81, 2);
  expect(intensity(5, 10)).toBeCloseTo(0.38, 2);
  expect(intensity(9.99, 10)).toBeGreaterThanOrEqual(0.1);
  expect(intensity(10, 10)).toBe(0);
  // A longer window stretches the fade.
  expect(intensity(15, 30)).toBeGreaterThan(intensity(15, 20));
  const ages = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 9.9];
  const levels = ages.map((a) => intensity(a, 10));
  for (let i = 1; i < levels.length; i++) expect(levels[i]).toBeLessThanOrEqual(levels[i - 1]);
});
