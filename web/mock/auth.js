// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//
// A fake of the server's login (crates/rustyft8-server/src/web.rs, "Logging in"), for one
// browser: the browser tests and `npm run mock`.
//
//   new FakeAuth(null)                          // no login: the server is open
//   new FakeAuth({ setup: true })               // a new server: the first browser chooses it
//   new FakeAuth({ password: "correct horse" }) // a password, not logged in yet

export class FakeAuth {
  constructor(opts) {
    this.open = !opts;
    this.password = opts?.password ?? null;
    this.loggedIn = !!opts?.loggedIn;
    this.failures = 0;
    /** Every request, as {method, path, body}. */
    this.requests = [];
  }

  /** Whether the websocket is allowed now. */
  allows() {
    return this.open || this.loggedIn;
  }

  /** The session ends, as when the password is changed from another browser. */
  expire() {
    this.loggedIn = false;
  }

  state() {
    if (this.open) return "open";
    if (this.password === null) return "setup";
    return this.loggedIn ? "ok" : "login";
  }

  /** Answer one request: `{status, body}`, or null for a path that is not ours. */
  answer(method, path, body) {
    this.requests.push({ method, path, body });
    const no = (status, error) => ({ status, body: { error } });
    if (method === "GET" && path === "/auth") return { status: 200, body: { state: this.state() } };
    if (this.open && path.startsWith("/auth/")) return no(404, "this server has no login");
    switch (`${method} ${path}`) {
      case "POST /auth/setup":
        if (this.password !== null) return no(409, "a password has been chosen already: log in");
        if ((body?.password ?? "").length < 8) return no(400, "the password must be at least 8 characters");
        this.password = body.password;
        this.loggedIn = true;
        return { status: 200, body: { state: "ok" } };
      case "POST /auth/login":
        if (this.failures >= 5) return { status: 429, body: { error: "too many wrong passwords: try again in 30 s", wait: 30 } };
        if (body?.password !== this.password) {
          this.failures++;
          return no(401, "wrong password");
        }
        this.failures = 0;
        this.loggedIn = true;
        return { status: 200, body: { state: "ok" } };
      case "POST /auth/logout":
        this.loggedIn = false;
        return { status: 200, body: { state: "login" } };
      case "POST /auth/password":
        if (!this.loggedIn) return no(401, "log in first");
        if (body?.current !== this.password) return no(403, "the current password is wrong");
        this.password = body.password;
        return { status: 200, body: { state: "ok" } };
    }
    return null;
  }
}

/** Whether `pathname` is one of the login paths. */
export const isAuthPath = (pathname) => pathname === "/auth" || pathname.startsWith("/auth/");
