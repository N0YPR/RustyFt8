<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# RustyFT8

An FT8 and FT4 encoder and decoder in Rust, built to behave **identically to WSJT-X 3.0.2**.

It is a close port of the reference algorithms, verified against the real WSJT-X Fortran code.
It is not a re-interpretation of the protocol description: where WSJT-X has quirks, they are
reproduced on purpose.

FT8 meets that bar today: identical decodes, message for message and dB for dB, on every real
recording tested. FT4 does not yet - its encoder is byte-identical, but its decoder still
misses a few decodes per hundred.

## What this is for

A QRP radio, a Raspberry Pi, and a phone. Nothing else.

The goal is to work FT8 from a summit or a park without carrying a laptop. The Pi rides with the
radio, headless, running the decoder and the auto-sequencer; the operator makes contacts from a
web UI on a smartphone over the Pi's own hotspot. No display, no keyboard, no desk - just the
radio, a battery, and whatever is in your pocket.

That goal is why the project looks the way it does:

* **Identical to WSJT-X, not merely compatible.** A missed decode in the field is a missed
  contact, and there is no second laptop to check against. The only way to know the decoder is
  right is to prove it matches the reference, so every layer is diffed against binaries built
  from the WSJT-X source.
* **Headless from the start.** No decoding logic lives in a GUI. The library takes audio and
  returns decodes; the server decides what to do about them. Anything the operator touches is on
  the far side of a network interface.
* **It has to run on a Pi.** Rust with no runtime, no GC and no Qt. The decoder keeps up with
  real time on modest hardware, and the whole thing is one static binary to deploy.
* **Audio from whatever is there.** The rig's USB codec in the field; a network receiver when
  testing from a desk with no antenna.
* **No trustworthy clock.** FT8 needs UTC to a fraction of a second, and a Pi in a park has no
  NTP and often no GPS fix yet. So the clock can be recovered from a GPS dongle, from the decodes
  themselves, or from the raw audio - and the system clock is only the default, not an
  assumption.
* **The radio sequences itself.** Tapping a callsign on a phone should finish the QSO; a
  touchscreen is a poor place to pick each message by hand.

Status: the protocol library and the back end exist and are verified. The websocket interface is
under way: a barebones browser UI built into the server already shows a live waterfall and the
decodes on a phone or tablet (see [In a browser](#in-a-browser)).

## Crates

| Crate | What it is |
|---|---|
| [`rustyft8`](crates/rustyft8) | the protocol: messages, FEC, modulation, DSP, the FT8 and FT4 decoders, slot timing and clock recovery |
| [`rustyft8-cli`](crates/rustyft8-cli) | command-line encoder, decoder and test-signal generator |
| [`rustyft8-server`](crates/rustyft8-server) | the back end: live audio input, QSO automation, and the websocket interface a UI talks to (experimental) |

The split is deliberate: everything in `rustyft8` is verified against WSJT-X and must stay that
way, and it carries no async runtime, wire format or application policy. `rustyft8-server` holds
what cannot be verified that way (WSJT-X's sequencing lives in GUI code) and what a user
interface needs. The browser UI lives in [`web/`](web) and is built into the server binary.

```sh
cargo build --release     # binary at target/release/rustyft8
cargo test                # includes the WSJT-X comparison fixtures
```

## Listening to a live signal

You do not need a radio to see this work. `listen` decodes continuously from a live source and
prints each decode as it is found:

```sh
# A public OpenWebRX+ receiver, over the internet
rustyft8 listen --source openwebrx --host some-receiver.example.org --freq 7074

# Your own rig over USB, where it appears as a sound card
rustyft8 devices
rustyft8 listen --source soundcard --device "USB Audio CODEC"

# A KiwiSDR
rustyft8 listen --source kiwisdr --host example.proxy.kiwisdr.com --freq 7074
```

```
  -1   0.3  1324 ~  CQ LZ3HG KN22
   7   2.0  1111 ~  M5MD A61BG -15
 -16   0.3  2336 ~  BD3PLU YU7YZ RR73
```

`SNR  DT  Hz ~ message`, with a trailing `a` for an a-priori decode or `r` for one from the
optional rescue pass. Decodes go to stdout and status to stderr, so redirecting stdout keeps just
the decodes. It runs until interrupted, or `--seconds N` stops on its own — give it at least 30
seconds, since FT8 transmits in 15-second slots and a short window can miss one entirely.
Add `--ft4` for FT4.

| Source | What it is |
|---|---|
| `soundcard` | a rig's USB codec, an outboard interface, or a virtual cable fed by SDR software — the path WSJT-X uses in the usual case |
| `openwebrx` | an [OpenWebRX+](https://github.com/luarvique/openwebrx) network receiver. The best fit of the three: its native output is already mono 12 kHz PCM, so nothing is resampled |
| `kiwisdr` | a [KiwiSDR](http://kiwisdr.com) network receiver |

Public receivers are listed at [ReceiverBook](https://www.receiverbook.de/). Check a receiver's
band coverage before tuning — many are band-limited — and be a considerate guest: they are
volunteer-run with a handful of user slots. Note that corporate networks often block the
dynamic-DNS names most of them use; the client says so plainly when that happens rather than
reporting a bare HTTP error.

PA3FWM's WebSDR is **not** supported and will not be: its client licence forbids reverse
engineering without the author's permission. Route that browser's audio to a virtual input device
and use `--source soundcard` instead.

Protocol details, the Rust API for each source, and the current verification status are in
[`crates/rustyft8-server/README.md`](crates/rustyft8-server/README.md).

### In a browser

`rustyft8 server` runs the whole station and serves it on port 8080. It is set up in its
settings file, `~/.rustyft8/server.toml`, which the first run writes with the defaults and a
comment on each setting. Open the printed address on a phone on the same network:

```sh
rustyft8 server
```

On a tablet it shows everything on one screen: a spectrum and waterfall across the top, then
WSJT-X's two decode panes (Band Activity and Rx Frequency), a space for the QSO, and the RX/TX
controls. On a phone you switch between the decodes and the waterfall. Tap the waterfall to move
TX there, drag the green RX or red TX flag to move either, or tap a decode to move RX to it. Double-tap a decode to answer it, or press Call CQ, and the
QSO runs to the log by itself. Every feature, and the browser test that covers it, is listed in
[`web/FEATURES.md`](web/FEATURES.md).
The UI is in [`web/`](web) (Vue and Bootstrap, built with Vite); `cargo build` builds it with npm
when Node is installed and embeds it in the binary.

## Layout

```
crates/
  rustyft8/src/
    message/  the 77-bit messages        shared by FT8 and FT4
    fec/      crc, ldpc, tables          shared by FT8 and FT4
    ft8/      modulate, dsp, decode, ap
    ft4/      modulate, dsp, decode
    stream.rs slot timing: audio chunks in, decodes per 15 s slot out
    clock/    keeping UTC without a trustworthy system clock
    audio/    WAV I/O and test-signal synthesis
  rustyft8-cli/src/      the command-line front end
  rustyft8-server/src/   back end: audio/ (live input), qso/ (automation),
                         waterfall.rs, web.rs (websocket server, experimental)
web/                     the browser UI (Vue, Bootstrap, Vite), embedded in the server binary
reference/               unmodified WSJT-X 3.0.2 source, used to build the comparison binaries
tools/                   fixture generators and comparison harnesses
```

Everything under `rustyft8` is verified against WSJT-X and must stay that way;
`rustyft8-server` is policy with its own standards.

Names are idiomatic Rust rather than transliterated Fortran, with the WSJT-X original cited in
the doc comment of each ported routine (`/// WSJT-X: \`sync8\`.`) so a divergence can still be
traced against the reference source line by line.

## Verification at a glance

Every layer is checked against binaries built from the WSJT-X source in `reference/`:

| What | Against | Size |
|---|---|---|
| Message packing, CRC, LDPC, tones | `ft8code` / `ft4code` | 869 messages each |
| Message unpacking | WSJT-X `unpack77` | 12,400 words |
| FT8 decoder | WSJT-X `ft8_decode` | simulated + 13 real off-air slots |
| FT4 decoder | WSJT-X `ft4_decode` | 31 real off-air slots |

Details, including how to regenerate the fixtures and diagnose a divergence, are in
[`crates/rustyft8/README.md`](crates/rustyft8/README.md).

## License

GPL-3.0-or-later. The algorithms are derived from WSJT-X ((c) Joe Taylor K1JT and the WSJT
Development Group, GPLv3). The WSJT-X source under `reference/` is unmodified and carries its
own copyright.
