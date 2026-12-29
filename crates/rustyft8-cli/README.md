<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# rustyft8-cli

Command-line front end to the [`rustyft8`](../rustyft8) library: encode and decode FT8 and FT4,
synthesize test recordings, and check a GPS time source.

```sh
cargo build --release          # binary at target/release/rustyft8
```

```sh
cargo test                       # ~30 s; replays everything recorded from WSJT-X
```

```sh
# Encode: prints bits/CRC/parity/tones (like WSJT-X ft8code) and optionally a 15 s WAV
rustyft8 encode "CQ K1ABC FN42" -o cq.wav --freq 1500

# Decode one or more 12 kHz WAV files (other rates/channel counts are converted)
rustyft8 decode cq.wav
#   -12   0.1  1500 ~  CQ K1ABC FN42

# Synthesize a noisy multi-signal test recording (SNR in a 2500 Hz bandwidth, like ft8sim)
rustyft8 simulate -o band.wav --seed 3 \
  --sig="CQ K1ABC FN42,1000,0.1,-12" --sig="K1ABC W9XYZ -15,1500,-0.2,-18"
```

Decode options: `--depth 1..3` (WSJT-X decoding depth, default 3), `--freq-min/--freq-max` (search range),
`--rx-freq` (RX frequency), `--contest N` (WSJT-X contest mode number), and the a-priori decoders:
`--ap --mycall CALL --hiscall CALL [--grid GRID --a8]`. When several files are given they are
treated as consecutive slots; the slot parity is read from a `..._HHMMSS.wav` name and hash tables
and a7 state carry over, exactly as in WSJT-X.

Output columns: `SNR  DT  freq ~ message [aN]` where `aN` marks an a-priori decode (`a7`, `a8`, ...).

## Commands

| Command | What it does |
|---|---|
| `encode "CQ K1ABC FN42"` | print bits, CRC, parity and tones; `-o file.wav` writes audio |
| `decode file.wav...` | decode FT8 slots (15 s, 12 kHz) |
| `ft4-decode file.wav...` | decode FT4 slots (7.5 s, 12 kHz) |
| `simulate --sig=...` | build a noisy test recording with known signals |
| `replay file.wav` | feed a recording through the streaming decoder, showing early and final results |
| `tones "MESSAGE"` | print the 79 channel tones |
| `clock-gps --gpsd ... \| --nmea ...` | show the offset a GPS receiver reports |
| `clock-audio file.wav` | estimate a recording's clock error from its audio alone |
| `devices` | list the sound-card inputs and outputs |
| `listen` | decode continuously from a live source, printing each decode as it is found |
| `server` | run the station: decode from a source and serve the web UI (waterfall, QSOs, transmitting) |

## Listening live

```sh
# A public OpenWebRX receiver: no radio needed
rustyft8 listen --source openwebrx --host some-receiver.example.org --freq 7074

# Your own radio over USB (it appears as a sound card)
rustyft8 devices
rustyft8 listen --source soundcard --device "USB Audio CODEC"

# A KiwiSDR
rustyft8 listen --source kiwisdr --host example.proxy.kiwisdr.com --freq 7074
```

Output is `SNR  DT  Hz ~ message`, with a trailing `a` for an a-priori decode or `r` for one
from the optional rescue pass. Decodes go to stdout and status to stderr, so redirecting stdout
keeps just the decodes. It runs until interrupted; `--seconds N` stops on its own.

`server` takes the same source options and runs the whole station behind a web UI, reading any
of its options from `~/.rustyft8/server.toml` ([example](server.example.toml)); see
[`rustyft8-server`](../rustyft8-server/README.md#waterfall-and-web---the-browser-ui-experimental).

Useful flags: `--ft4` for FT4, `-d 1..3` for decoding depth, `--channel right|mono` for a
stereo sound card, and `--clock decodes|audio` when the system clock cannot be trusted (see the
library's clock documentation).

Run `rustyft8 <command> --help` for the full options of each.

## License

GPL-3.0-or-later. The algorithms are derived from WSJT-X ((c) Joe Taylor K1JT and the WSJT
Development Group, GPLv3).
