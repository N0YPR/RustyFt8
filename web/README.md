<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# RustyFT8 web UI

The browser UI: Vue 3 and Bootstrap 5, built with Vite. It is served by the RustyFT8 server
itself (`rustyft8 listen --web ...`), which also carries the websocket it talks to; the protocol
is documented in [`crates/rustyft8-server/src/web.rs`](../crates/rustyft8-server/src/web.rs).

Nothing here runs on the radio end: `npm run build` produces static files in `dist/`, and the
server crate's `build.rs` runs that build during `cargo build` and embeds the result in the
binary. Everything is served from the binary, with no CDN, because in the field the phone's
only network is the hotspot the radio end provides.

## Developing

```sh
# terminal 1: a server with live decodes (any listen source works)
cargo run --release -p rustyft8-cli -- listen --source openwebrx --host <receiver> --freq 7074 --web 127.0.0.1:8080

# terminal 2: the UI with instant reload; /ws is passed through to the server above
cd web
npm ci            # once
npm run dev       # open the printed address (also reachable from a phone on the LAN)
```

`RUSTYFT8_SERVER=host:port npm run dev` points the dev server at a different backend.

### Without a radio: the fake server

```sh
npm run mock      # the UI with instant reload, against a fake server
```

`mock/station.js` stands in for the RustyFT8 server. It keeps the same `state`, accepts the same
commands, and follows the server's rules where the UI depends on them: nothing transmits
without a callsign, identity changes are refused mid-QSO, and frequencies are clamped.
It also sequences QSOs as the server's engine does with its defaults. `npm run mock` wraps it in
a websocket on port 8099 (`MOCK_PORT`). The fake streams a waterfall, decodes a canned band
(`mock/sample.js`) every slot, reports a few PSKReporter spots, and keys "transmissions" in the
right slots once Enable TX is on.

The stations on the band (`mock/band.js`) work you. Double-tap a CQ and that station sends you
a report in the next slot, then RR73. Call CQ and now and then someone answers (K1SIM, W7QRP
and others). About one message in seven isn't heard, so you see the engine repeat itself as it
would on the air. While it transmits, the
waterfall goes quiet except for our own signal at the TX frequency (the receiver is muted), and
that slot decodes nothing. `MOCK_CALL= npm run mock`
starts it with no callsign, as a fresh server starts.

The fake follows the protocol as documented in `web.rs`; it isn't generated from the server.
When the protocol changes, change `mock/station.js` with it.

## Tests

```sh
npm test               # build, then run every browser test in headless Chromium
npm run test:ui        # Playwright's UI mode: pick tests, watch them run, time-travel the DOM
npx playwright test qso --headed   # one file, in a visible browser
npm run features       # check FEATURES.md links every test (-- --fix updates line numbers)
```

The tests in `tests/` drive the built UI (`dist/`, as the server embeds it) through Playwright.
Each test gets its own `FakeStation`, wired to the page's `/ws` by Playwright's websocket
routing, so nothing touches the network and tests run in parallel. A test pushes decodes,
waterfall rows and PSKReporter reports through the fake, acts as a user would (clicking,
typing, dragging), and checks both the page and the commands the UI sent
(`station.commands(type)`, `expectSent`). See `tests/fixtures.js`.

[FEATURES.md](FEATURES.md) lists every UI feature with links to the tests that cover it, and
says what isn't covered yet. A new feature should come with tests and an entry there;
`npm run features` (run in CI) fails if a test isn't listed.

First time on a machine: `npx playwright install chromium-headless-shell`. CI runs all of this
in the `web-ui` job.

## Layout

* **Tablet and up** (768 px wide or more): everything on one screen. The waterfall runs across the
  top, and the two decode panes and the QSO panel sit below it. From 1200 px the QSO panel moves
  beside the panes.
* **Phone:** a switch between *Decodes* (both panes and the QSO panel), *Waterfall* and *Globe*.
* **The RX/TX bar** stays at the bottom in every layout.

| Path | What it is |
|---|---|
| `src/lib/connection.js` | the websocket, reconnects, and the reactive connection state |
| `src/lib/decodes.js` | Band Activity and Rx Frequency lists, kept as WSJT-X does |
| `src/lib/settings.js` | per-device display settings (localStorage) |
| `src/lib/waterfall.js` | the scale, spectrum and waterfall canvases: framework-free drawing code |
| `src/components/` | the Vue components |

## Globe

`src/lib/globe.js` draws who we hear (our decodes that carry a grid) and who hears us
(PSKReporter's `heardby` from the server) as great-circle arcs on a globe, ported from the
pskreporter-visualization-play page. The map outlines in `public/geo/` are
[Natural Earth](https://www.naturalearthdata.com/) data (public domain), from the GeoJSON in
[nvkelso/natural-earth-vector](https://github.com/nvkelso/natural-earth-vector), simplified in
that project and converted here to plain JSON:

| File | Natural Earth source |
|---|---|
| `coastline.json` | `ne_110m_coastline` |
| `coastline-50m.json` | `ne_50m_coastline` |
| `countries-50m.json` | `ne_50m_admin_0_boundary_lines_land` |
| `states-50m.json` | `ne_50m_admin_1_states_provinces_lines` |

Only the coarse coastline loads at first; the detailed layers load when you zoom in.

## Without Node

A Rust-only build still works. Without npm, `build.rs` embeds whatever `dist/` holds, or nothing,
and the server then serves a page saying the UI was not built. `RUSTYFT8_SKIP_UI_BUILD=1` skips
npm even when it is installed.
