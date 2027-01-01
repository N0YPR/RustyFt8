// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// Logging in to the server (crates/rustyft8-server/src/web.rs, "Logging in"). The session is
// an HttpOnly cookie the server sets; this page never sees it.

async function call(method, path, body) {
  const r = await fetch(path, {
    method,
    headers: body ? { "Content-Type": "application/json" } : {},
    body: body ? JSON.stringify(body) : undefined,
    credentials: "same-origin",
  });
  let data = {};
  try { data = await r.json(); } catch { /* not JSON: an older server, or none */ }
  return { ok: r.ok, status: r.status, data };
}

/**
 * Where this browser stands: "ok" (logged in), "login", "setup" (no password chosen yet), or
 * "open" (no login on this server, or a server from before there was one).
 */
export async function authState() {
  try {
    const r = await call("GET", "/auth");
    return r.ok && ["ok", "login", "setup", "open"].includes(r.data.state) ? r.data.state : "open";
  } catch {
    return "open";
  }
}

/** Log in, or choose the password when `setup`. Resolves to null, or the reason it failed. */
export async function logIn(password, setup = false) {
  try {
    const r = await call("POST", setup ? "/auth/setup" : "/auth/login", { password });
    return r.ok ? null : r.data.error || `the server said ${r.status}`;
  } catch {
    return "cannot reach the server";
  }
}

export async function logOut() {
  try { await call("POST", "/auth/logout"); } catch { /* the cookie goes anyway when the server is back */ }
}

/** Change the password; this browser stays logged in, every other one must log in again. */
export async function changePassword(current, password) {
  try {
    const r = await call("POST", "/auth/password", { current, password });
    return r.ok ? null : r.data.error || `the server said ${r.status}`;
  } catch {
    return "cannot reach the server";
  }
}
