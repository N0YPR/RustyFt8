// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
// The settings menu: the server's settings shown and changed, the radio reconnecting with its
// status shown, the server's refusals next to the setting, the radio password never shown, and
// the web password and log out.
import { test, expect, expectSent } from "./fixtures.js";

const open = async (page) => {
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  return page.getByRole("dialog", { name: "Settings" });
};

test("the menu shows the server's settings and how the radio is doing", async ({ page, station }) => {
  const menu = await open(page);
  await expect(menu.getByLabel("Callsign", { exact: true })).toHaveValue("N0YPR");
  await expect(menu.getByLabel("Audio from")).toHaveValue("icom");
  await expect(menu.getByLabel("Radio's address")).toHaveValue("192.168.1.50");
  await expect(menu.getByTestId("radio-status")).toHaveText("Working: listening to IC-705 at 192.168.1.50");
  await expect(menu.getByLabel("Transmit audio to")).toHaveValue("none");
  await expect(menu.getByLabel("Transmit audio to").locator("option:checked")).toHaveText("The radio (Icom)");
  // This device's display settings are here too.
  await expect(menu.getByLabel("palette")).toBeVisible();
  await expect(menu.getByText("Unsaved changes")).toHaveCount(0);
  await menu.getByRole("button", { name: "Close settings" }).click();
  await expect(menu).toHaveCount(0);
});

test("a new radio is saved and connected without a restart, its status shown as it goes", async ({ page, station }) => {
  const menu = await open(page);
  await menu.getByLabel("Audio from").selectOption("soundcard");
  // Sound cards from the server, for the dropdowns.
  await expect(menu.getByLabel("Sound card").first().locator("option")).toHaveText(["The system default", "USB Audio CODEC", "MacBook Pro Microphone (default)"]);
  await menu.getByLabel("Sound card").first().selectOption("USB Audio CODEC");
  await menu.getByLabel("Transmit audio to").selectOption("soundcard");
  await menu.getByLabel("Sound card").nth(1).selectOption("USB Audio CODEC");
  await menu.getByLabel("Hamlib rigctld (PTT and dial)").fill("localhost");
  await menu.getByLabel("Data PTT (the radio takes USB audio)").check();
  await expect(menu.getByText("Unsaved changes")).toBeVisible();
  await menu.getByRole("button", { name: "Save" }).click();
  const m = await expectSent(station, "save_settings");
  expect(m.settings.radio).toMatchObject({ source: "soundcard", device: "USB Audio CODEC" });
  expect(m.settings.transmit).toMatchObject({ device: "USB Audio CODEC", wav: "", rigctld: "localhost", "data-ptt": true });
  expect(m.settings.radio).not.toHaveProperty("password");
  await expect(menu.getByTestId("radio-status")).toHaveText("Working: listening to soundcard");
  await expect(menu.getByTestId("transmit-status")).toHaveText("Working: sound card USB Audio CODEC");
  await expect(menu.getByText("Unsaved changes")).toHaveCount(0);
  expect(station.settings.radio.source).toBe("soundcard");
});

test("what the server refuses is shown next to the setting, and nothing changes", async ({ page, station }) => {
  const menu = await open(page);
  await menu.getByLabel("Radio's address").fill("");
  await menu.getByLabel("Grid square").fill("DN7");
  await menu.getByRole("button", { name: "Save" }).click();
  await expect(menu.getByText("icom needs the host name or address")).toBeVisible();
  await expect(menu.getByText(/"DN7" is not a grid square/)).toBeVisible();
  await expect(menu.getByLabel("Radio's address")).toHaveClass(/bad/);
  expect(station.settings.radio.host).toBe("192.168.1.50");
  await menu.getByRole("button", { name: "Discard" }).click();
  await expect(menu.getByLabel("Radio's address")).toHaveValue("192.168.1.50");
  await expect(menu.getByText("Unsaved changes")).toHaveCount(0);
});

test("a radio that cannot be reached shows why, and the server keeps trying", async ({ page, station }) => {
  const menu = await open(page);
  await menu.getByLabel("Radio's address").fill("10.0.0.99");
  await menu.getByRole("button", { name: "Save" }).click();
  await expect(menu.getByTestId("radio-status")).toHaveText("Problem: cannot reach 10.0.0.99: no answer; trying again in 10 s");
});

test("each source asks for what it needs", async ({ page, station }) => {
  const menu = await open(page);
  await expect(menu.getByLabel("Network user (set on the radio)")).toBeVisible();
  await menu.getByLabel("Audio from").selectOption("kiwisdr");
  await expect(menu.getByLabel("Receiver's address")).toBeVisible();
  await expect(menu.getByLabel("Dial, kHz")).toHaveValue("7074");
  await expect(menu.getByLabel("Network user (set on the radio)")).toHaveCount(0);
  await menu.getByLabel("Audio from").selectOption("file");
  await expect(menu.getByLabel("WAV file on the server")).toBeVisible();
  await expect(menu.getByLabel("Receiver's address")).toHaveCount(0);
  await expect(menu.getByLabel("Transmit audio to").locator("option").first()).toHaveText("Nowhere: receive only");
});

test("the radio's password is never shown, and is sent only when changed", async ({ page, station }) => {
  const menu = await open(page);
  await expect(menu.getByText("Set", { exact: true })).toBeVisible();
  await menu.getByLabel("Callsign", { exact: true }).fill("K1ABC");
  await menu.getByRole("button", { name: "Save" }).click();
  expect((await expectSent(station, "save_settings")).settings.radio).not.toHaveProperty("password");
  await menu.getByRole("button", { name: "Change" }).click();
  await menu.getByLabel("Network password").fill("new radio secret");
  await menu.getByRole("button", { name: "Save" }).click();
  await expect.poll(() => station.radioPassword).toBe("new radio secret");
  await expect(menu.getByLabel("Network password")).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText("new radio secret");
  // The callsign saved in the menu is the station's callsign.
  await expect(page.locator("button.ident")).toContainText("K1ABC");
});

test("a WebSDR is chosen by pasting its page's address", async ({ page, station }) => {
  const menu = await open(page);
  await menu.getByLabel("Audio from").selectOption("websdr");
  await menu.getByLabel("WebSDR address, or paste its page's URL").fill("http://websdr2.sdrutah.org:8902/index1a.html?tune=14290usb");
  await menu.getByLabel("Dial, kHz").fill("14074");
  await expect(menu.getByLabel("Port", { exact: true })).toHaveAttribute("placeholder", "0: 8901");
  await menu.getByRole("button", { name: "Save" }).click();
  await expect.poll(() => station.settings.radio).toMatchObject({ source: "websdr", host: "websdr2.sdrutah.org", port: 8902, freq: 14074 });
  await expect(menu.getByLabel("WebSDR address, or paste its page's URL")).toHaveValue("websdr2.sdrutah.org");
  await expect(menu.getByLabel("Port", { exact: true })).toHaveValue("8902");
  await expect(menu.getByTestId("radio-status")).toHaveText("Working: listening to websdr websdr2.sdrutah.org");
});

test("a change that needs a restart says so", async ({ page, station }) => {
  const menu = await open(page);
  await menu.getByLabel("Serve the web UI on").fill("0.0.0.0:9090");
  await menu.getByRole("button", { name: "Save" }).click();
  await expect(menu.getByRole("status").filter({ hasText: "restart" })).toHaveText("[web] listen takes effect when the server is restarted");
});

test.describe("with a login", () => {
  test.use({ auth: { password: "correct horse", loggedIn: true } });

  test("the password can be changed, and Log out is here", async ({ page, station }) => {
    const menu = await open(page);
    await menu.getByLabel("Current password").fill("wrong");
    await menu.getByLabel("New password", { exact: true }).fill("battery staple");
    await menu.getByLabel("New password again").fill("battery staple");
    await menu.getByRole("button", { name: "Change password" }).click();
    await expect(menu.getByText("The current password is wrong.")).toBeVisible();
    await menu.getByLabel("Current password").fill("correct horse");
    await menu.getByRole("button", { name: "Change password" }).click();
    await expect(menu.getByText("Password changed. Other browsers must log in again.")).toBeVisible();
    expect(station.auth.password).toBe("battery staple");
    await menu.getByRole("button", { name: "Log out" }).click();
    await expect(page.getByText("This station needs its password.")).toBeVisible();
  });
});
