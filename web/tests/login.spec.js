// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// The password screen: choosing the password on a new server, logging in, being held off after
// wrong guesses, logging out, and coming back to it when the session ends.
import { test, expect } from "./fixtures.js";

const connected = (page) => page.getByTitle("connected", { exact: true });
const password = (page) => page.getByLabel("Password", { exact: true });

test.describe("a new server", () => {
  test.use({ auth: { setup: true } });

  test("asks the first browser to choose a password, twice, and then connects", async ({ page, station }) => {
    await expect(page.getByText("Choose a password for this station")).toBeVisible();
    await expect(connected(page)).toHaveCount(0);
    expect(station.connections).toBe(0);
    const pw = page.getByLabel("New password");
    const again = page.getByLabel("The same again");
    await pw.fill("short");
    await again.fill("short");
    await page.getByRole("button", { name: "Set password" }).click();
    await expect(page.getByRole("alert")).toHaveText("At least 8 characters.");
    await pw.fill("correct horse");
    await again.fill("correct horsf");
    await page.getByRole("button", { name: "Set password" }).click();
    await expect(page.getByRole("alert")).toHaveText("The two passwords differ.");
    await again.fill("correct horse");
    await page.getByRole("button", { name: "Set password" }).click();
    await expect(connected(page)).toBeVisible();
    expect(station.auth.password).toBe("correct horse");
  });
});

test.describe("a server with a password", () => {
  test.use({ auth: { password: "correct horse" } });

  test("asks for it, says when it is wrong, and connects with the right one", async ({ page, station }) => {
    await expect(page.getByText("This station needs its password.")).toBeVisible();
    expect(station.connections).toBe(0);
    await password(page).fill("wrong horse");
    await page.getByRole("button", { name: "Log in" }).click();
    await expect(page.getByRole("alert")).toHaveText("Wrong password.");
    await expect(password(page)).toHaveValue("");
    await password(page).fill("correct horse");
    await password(page).press("Enter");
    await expect(connected(page)).toBeVisible();
  });

  test("after too many wrong passwords it says to wait", async ({ page, station }) => {
    for (let i = 0; i < 5; i++) {
      await password(page).fill(`guess ${i}`);
      await page.getByRole("button", { name: "Log in" }).click();
      await expect(page.getByRole("alert")).toHaveText("Wrong password.");
    }
    await password(page).fill("correct horse");
    await page.getByRole("button", { name: "Log in" }).click();
    await expect(page.getByRole("alert")).toHaveText("Too many wrong passwords: try again in 30 s.");
    await expect(connected(page)).toHaveCount(0);
    expect(station.auth.loggedIn).toBe(false);
  });

  test("Log out, in the settings menu, goes back to the password screen", async ({ page, station }) => {
    await password(page).fill("correct horse");
    await password(page).press("Enter");
    await expect(connected(page)).toBeVisible();
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    await page.getByRole("button", { name: "Log out" }).click();
    await expect(page.getByText("This station needs its password.")).toBeVisible();
    expect(station.auth.loggedIn).toBe(false);
  });

  test("when the session ends elsewhere, the page asks for the password again", async ({ page, station }) => {
    await password(page).fill("correct horse");
    await password(page).press("Enter");
    await expect(connected(page)).toBeVisible();
    // The password is changed from another browser: this session ends and the connection drops.
    station.auth.expire();
    station.routes.at(-1).close();
    await expect(page.getByText("This station needs its password.")).toBeVisible();
    const before = station.connections;
    await page.waitForTimeout(1500);
    expect(station.connections).toBe(before, "no reconnecting without a session");
  });
});

test("a server without a login opens straight away, with no Log out", async ({ page, station }) => {
  await expect(connected(page)).toBeVisible();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Settings" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Log out" })).toHaveCount(0);
  expect(station.auth.requests.map((r) => r.path)).toEqual(["/auth"]);
});
