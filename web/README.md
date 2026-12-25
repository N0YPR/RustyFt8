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

## Layout

* **Tablet and up** (768 px wide or more): everything on one screen. The waterfall runs across the
  top, and the two decode panes and the QSO panel sit below it. From 1200 px the QSO panel moves
  beside the panes.
* **Phone:** a switch between *Decodes* (both panes and the QSO panel) and *Waterfall*.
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
