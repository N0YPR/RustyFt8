// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
import { defineConfig } from "vite";
import vue from "@vitejs/plugin-vue";

// `npm run dev` serves the UI with instant reload and passes the websocket through to a
// running `rustyft8 server` (RUSTYFT8_SERVER, default 127.0.0.1:8080).
// `npm run build` writes dist/, which the server crate's build.rs embeds in the binary.
const server = process.env.RUSTYFT8_SERVER || "127.0.0.1:8080";

export default defineConfig({
  plugins: [vue()],
  server: {
    host: true, // reachable from a phone on the LAN while developing
    proxy: { "/ws": { target: `ws://${server}`, ws: true }, "/auth": { target: `http://${server}` } },
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    // The phone loads everything from the radio's own hotspot: no CDNs, and assets small
    // enough not to bother splitting.
    chunkSizeWarningLimit: 1000,
  },
});
