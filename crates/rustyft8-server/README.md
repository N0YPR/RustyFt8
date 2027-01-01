<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# rustyft8-server

The RustyFT8 back end: everything a user interface needs that is not the protocol itself.

The [`rustyft8`](../rustyft8) crate decodes and encodes; this crate decides what to *do* about
it. Keeping them apart means the WSJT-X-verified code stays free of application concerns, async
runtimes and wire formats.

Today it contains audio input and output, the QSO automation, an experimental transmit
scheduler, and an experimental websocket interface for a browser UI. Station configuration
and logging will live here too.

## `audio` - getting audio from the radio

Everything the decoders need is mono 12 kHz `f32` scaled like 16-bit samples, timestamped with
the system time of the first sample. An `AudioSource` produces exactly that, whatever it reads
from:

| Source | Status |
|---|---|
| `FileSource` | a WAV file replayed in chunks - how the rest of the server is tested without a radio |
| `SoundCardSource` | live capture via [`cpal`] (feature `soundcard`, on by default): a rig's USB codec, an outboard interface, or a virtual cable fed by SDR software. This is the path WSJT-X uses in the usual case |
| `KiwiSource` | a [KiwiSDR](http://kiwisdr.com) network receiver (feature `kiwisdr`, on by default): a live signal with no radio and no sound card |
| `OpenWebRxSource` | an [OpenWebRX+](https://github.com/luarvique/openwebrx) network receiver (feature `openwebrx`, on by default) |
| `WebSdrSource` | a public [WebSDR](http://websdr.org) (PA3FWM's software; feature `websdr`, on by default) |
| network (IC-705 over WLAN, TCI) | not yet implemented |

### OpenWebRX+

The best-fitting network source: OpenWebRX's default audio output is **mono 16-bit PCM at
12 kHz**, exactly what the decoders want, so no resampling is needed. The server is AGPL-3.0 and
the reference client [`openwebrx-js`](https://github.com/boybook/openwebrx-js) is MIT, so
reimplementing the protocol is unproblematic.

```rust
use rustyft8_server::audio::{AudioSource, OpenWebRxConfig, OpenWebRxSource};
let mut src = OpenWebRxSource::connect(OpenWebRxConfig {
    host: "some-receiver.example.org".into(),
    freq_khz: 7074.0,        // absolute; the client converts to the profile's offset
    ..Default::default()
})?;
while let Some(chunk) = src.next_chunk()? { /* feed StreamDecoder::push */ }
# Ok::<(), rustyft8_server::audio::AudioError>(())
```

Tuning is an **offset from the running profile's centre frequency**, so the receiver must be on
a profile that covers the frequency you ask for; the client reads the centre from the server and
does the arithmetic. Audio is IMA ADPCM (a published standard) or raw PCM, both handled.

Verified live: 32 FT8 decodes in 27 s from a receiver in France. [ReceiverBook](https://www.receiverbook.de/)
lists public receivers.

### WebSDR

The most common public web receiver; there are dozens around the world (websdr.org lists
them). Give its address, or paste the URL of its page, and the dial:

```sh
rustyft8 listen --source websdr --host "http://websdr2.sdrutah.org:8902/index1a.html" --freq 14074
```

or in `server.toml`, `[radio] source = "websdr"`, `host` and `freq` (the settings menu takes the
same). The client reads the server's band list (`/tmp/bandinfo.js`), picks the band holding
the dial and the FT8 passband (or says which bands the server has), opens the audio websocket
(`/~~stream?v=11`) and tunes it once: USB, 100-3500 Hz. No name is sent. The audio comes
compressed - A-law blocks, or blocks coded with a 20-tap adaptive predictor - and is decoded
by `websdr::codec`, resampled from the server's 8 kHz to 12 kHz, and timestamped by when it
arrives, corrected for a server whose true sample rate is a little off its nominal one (the
arrival clock the Icom source uses too).

Verified against a real server: 40 s recorded from websdr2.sdrutah.org on 14074 kHz
(`tests/data/websdr_20m_ft8.bin`) decodes to 120 FT8 messages (`tests/websdr_decode.rs`), and
`rustyft8 listen` live decoded 118 in 45 s with DT around 0.1 s. `tests/websdr_client.rs` runs
the whole client against a stand-in server. A WebSDR is a receiver only: transmit through your
own radio in `[transmit]`.

### KiwiSDR

```rust
use rustyft8_server::audio::{AudioSource, KiwiConfig, KiwiSource};
let mut src = KiwiSource::connect(KiwiConfig {
    host: "example.proxy.kiwisdr.com".into(),
    freq_khz: 7074.0,            // 40 m FT8; 14074.0 for 20 m
    user: "yourcall".into(),     // shown on the receiver's user list
    ..Default::default()
})?;
while let Some(chunk) = src.next_chunk()? { /* feed StreamDecoder::push */ }
# Ok::<(), rustyft8_server::audio::AudioError>(())
```

Written against the reference client [`kiwiclient`](https://github.com/jks-prv/kiwiclient)
(GPL-2.0-or-later), which documents the wire format. It speaks just enough WebSocket itself, so
there is no extra dependency, and it asks for *uncompressed* audio so that no codec is needed.

Check the receiver's coverage before tuning: many are band-limited (a 40 m receiver will not
hear 14074 kHz). `http://host:8073/status` reports `bands=` and how many user slots are free.

**Please be a considerate guest.** Public KiwiSDRs are volunteer-run, with a handful of user
slots and often a time limit. Use one connection at a time, set a recognisable `user`, and
disconnect when you are done.

**A note on WebSDR:** the other common network receiver software (PA3FWM's WebSDR) is *not*
supported and will not be. Its client licence forbids reverse engineering without the author's
permission, and its audio codec is his work. If you want that, ask him (pa3fwm@websdr.org), or
route the browser's audio to a virtual input device and use `SoundCardSource`.

The device is opened at whatever rate and format it offers and converted to 12 kHz by a
streaming resampler that carries state across chunks, so there is no discontinuity at a chunk
boundary (verified bit-exact against resampling the whole stream at once). Chunk timestamps are
derived from a sample count rather than read from the clock each callback, so scheduling jitter
on the audio thread does not leak into slot timing.

```rust
use rustyft8_server::audio::{AudioSource, soundcard::{SoundCardSource, Channel, input_devices}};
for d in input_devices()? { println!("{}{}", d.name, if d.is_default { " (default)" } else { "" }); }
let mut src = SoundCardSource::open(None, Channel::Left, 100)?;   // None = default device
while let Some(chunk) = src.next_chunk()? {
    // feed chunk.samples / chunk.time to StreamDecoder::push
}
# Ok::<(), rustyft8_server::audio::AudioError>(())
```

Building with `--no-default-features` drops `cpal` entirely, for anything that only replays
files.

**Caveat:** the sound-card path is written against `cpal` 0.18 and device enumeration is
confirmed working, but live capture from a radio has not been tested here - that needs your
hardware.

## `waterfall` and `web` - the browser UI (experimental)

`Waterfall` turns 12 kHz audio into spectrum rows: a 3840-point Hann FFT (3.125 Hz bins, two
per FT8 tone) every 1920 samples (one FT8 symbol, 6.25 rows/s), 0-3500 Hz. Each bin is one byte,
`round(2 * dB)`, on an absolute scale, so contrast and brightness are left to the client.

`WebServer` (feature `web`, on by default) serves the browser UI and a websocket at `/ws`. It
runs axum on its own small Tokio runtime thread so the audio path stays plain threads. The UI
lives in [`web/`](../../web) at the repository root (Vue 3, Bootstrap 5, built with Vite);
`build.rs` runs `npm run build` when its sources change and embeds the output in the binary, so
the radio end serves it with no Node and no internet. Without npm the server still builds, and
serves a page saying the UI was not built.

Server to client:

| Message | Frame | Content |
|---|---|---|
| `hello` | text | `{"type":"hello","protocol":1}`, sent first |
| `state` | text | everything about the station in one message: `rx`, `tx` (Hz), `tx_enable`, `hold_tx`, `transmitting`, `tx_msg` (the message going out), `tone`, `atu_tuning`, `dial` (the radio's frequency in Hz, or null) and `rig_control` (whether `set_dial` and `atu_tune` work), `can_transmit`, and `qso` (own call/grid, `progress`, `partner`, `calling_cq`, `messages` Tx1..Tx6, `tx_number`, `parity`, `raw`; null when the server cannot transmit). On connect, on any change, and in reply to `get_state` |
| `logged` | text | a completed QSO: `call`, `grid`, `rpt_sent`, `rpt_rcvd`, `freq`, `my_grid`, `start`, `end` |
| `heardby` | text | who heard us, from PSKReporter, after each query (every 5 minutes) and on connect: `call`, `generated`, `minutes` (the window), `spots` (`call`, `grid`, `snr`, `freq` in RF Hz, `mode`, `time`, `lat`, `lon`) and `error` (why the last query failed; the spots are then the last good ones) |
| `error` | text | to the client whose request failed: `{"type":"error","request":"transmit","message":"..."}`; and to every client when a transmission fails (PTT refused, audio gone), with `"request":"tx"` |
| waterfall row | binary, type byte 1 | 20-byte header (time, start Hz, bin Hz) then one byte per bin; layout in `WaterfallRow::encode` |
| `decodes` | text | one per decoder pass that found something: `{"type":"decodes","mode":"FT8","slot":…,"stage":"early","decodes":[{"snr":-12,"dt":0.3,"freq":1234.0,"msg":"CQ K1ABC FN42","ap":0}]}`. Each decode may carry `info` about its sender: `call`, `grid`, `grid_in_msg`, `km`, `bearing`, `country` (`name`, `prefix`, `continent`, `cq_zone`, `itu_zone`, `lat`, `lon`), `regions` (e.g. `["US-CO"]`), `lat`/`lon`/`pos` for a map, and `new` (worked-before flags, null until a QSO log is kept); see `enrich` below |

Client to server:

| Message | Does |
|---|---|
| `{"type":"set_freq","rx":1234}` (or `tx`, or both) | moves RX/TX for everyone (answered by `state`); RX steers the decoder as in WSJT-X |
| `{"type":"set_identity","call":"N0YPR","grid":"DN70"}` | own callsign and grid (grid optional, 4 or 6 characters), from the UI; kept in the settings file for next time. Refused mid-QSO. Until a callsign is set, nothing transmits and the transmit commands answer `error` |
| `{"type":"enable_tx","on":true}` | the Enable TX switch; off lets a transmission in progress finish |
| `{"type":"halt"}` | stop now: cut the audio, unkey, Enable TX off, drop any queued raw message |
| `{"type":"transmit","msg":"CQ N0YPR DN70","freq":1500,"slot":"even","repeat":false}` | a raw message; `freq` defaults to TX, `slot` (`even`/`odd`/`next`) to `next`. Goes out once Enable TX is on; stops the QSO engine transmitting. Refused with `error` if it would not go out as written |
| `{"type":"answer","slot":…,"snr":-12,"dt":0.3,"freq":1234,"msg":"CQ K1ABC FN42"}` | answer a decode: the QSO engine takes over, Enable TX on |
| `{"type":"call_cq","slot":"next"}` | call CQ, Enable TX on |
| `{"type":"set_tx_msg","n":3}` | queue Tx1..Tx6 next |
| `{"type":"tone","on":true}` | a steady tone at the TX frequency for setting drive level (WSJT-X's Tune): keys now, until `"on":false`, `halt` or 60 s. Independent of Enable TX |
| `{"type":"atu_tune"}` | the radio's own antenna-tuner cycle, through rigctld (`G TUNE`): the radio keys and stops by itself; `atu_tuning` meanwhile, and no transmissions start |
| `{"type":"set_dial","hz":14074000}` | tune the radio through rig control; the value read back arrives in `state`. With rigctld the dial is also polled every second, so turning the knob shows up |
| `{"type":"set_hold_tx","on":true}` | Hold TX frequency (WSJT-X's "Hold Tx Freq"): answering a station moves RX onto it but TX stays put |
| `{"type":"abort"}` | forget the current QSO, Enable TX off |
| `{"type":"get_state"}` | answered with `state`, to this client only |

There is always a station, so a UI can set the callsign and grid even when the server only
listens; `can_transmit` in `state` is true once a transmitter is attached (`[transmit]` device
or wav, or an Icom) and a callsign is set.

The raw command and the QSO engine never drive the radio together: queuing a raw message stops
the engine transmitting, and `answer`/`call_cq` drop a queued raw message. Nothing transmits
unless Enable TX is on, and nothing at all without a callsign.
The station logic is `station::Station`, which knows nothing of the network.

Everything is broadcast, and a slow client (a phone on a poor link) skips waterfall rows rather
than holding anyone up. Decodes are not lost that way: the server keeps the last five minutes of
them and replays them to every client that connects, and again to one that fell behind, so
clients drop a decode they already have (same slot, frequency and text).

### Settings

`rustyft8 server` takes no options but `--config PATH`: everything is in its settings file,
`~/.rustyft8/server.toml`, in sections (`[station]`, `[radio]`, `[transmit]`, `[clock]`,
`[decode]`, `[pskreporter]`, `[web]`). The first run writes it with every setting at its default
and a comment on each ([the template](server.toml)); edit it while the server is stopped. The
callsign and grid set in the web UI are saved there too. `settings::SettingsFile` reads it,
checks it (a typo or a missing setting is an error naming it), and writes changes back without
disturbing your comments or layout, readable by you alone, since it holds the radio's password.
A flat file of option names from before sections, and a callsign in `station.json`, are taken
over on first run (the old file is kept as `server.toml.bak`).

Try it without a radio: set the source to a recording and transmissions to WAV files,

```toml
[station]
call = "N0YPR"

[radio]
source = "file"
file = "some_slot.wav"

[transmit]
wav = "/tmp/tx"
```

run `rustyft8 server`, and open the printed address on a phone on the same network. The file is
looped in real time from the next slot boundary, so decodes and the slot lines on the waterfall
line up. For a radio on a sound card, set `[radio] source = "soundcard"` and `device`, and
`[transmit] device` and `rigctld` (or leave rigctld empty for VOX).

Nothing the radio does stops the server. `run::Server` keeps the web server, the station,
decoding (and its clock correction) and PSKReporter for as long as it runs; the parts that
connect to the radio - the audio source, the transmitter, rig control and an Icom connection
behind them - are rebuilt by a supervisor thread when their settings change
(`Server::apply`), and a radio that cannot be reached or drops off is shown as such and tried
again every 10 s, while the web UI stays up. A transmitter that fails is retried on its own,
and reception carries on meanwhile. Before the radio stack is taken down the transmitter is
detached, so the radio is unkeyed (and an Icom logged out) before anything is reopened.

Ctrl-C halts any transmission and unkeys the radio before exiting (a second Ctrl-C forces it).

### Logging in

The web UI asks for the station's password; without a session the server refuses the
websocket, so nobody on the network can watch or key the radio without it. On a new server the
first browser to open the page chooses the password (the server's log says so), or set it in a
terminal while the server is stopped:

```sh
rustyft8 password        # asks twice; keeps only its Argon2 hash in server.toml
```

A logged-in browser stays logged in for 30 days (a signed cookie, so restarts don't matter).
Changing the password, from the web UI or with `rustyft8 password`, logs every other browser
out. Five wrong passwords from one address within a minute and it waits 30 s. The websocket
also refuses pages from other sites, and the cookie is `HttpOnly` and `SameSite=Strict`.

This is plain HTTP, so on a network you don't trust the password could be overheard; HTTPS is
not supported yet. `auth` has the hashing and tokens; the routes are described at the top of
`web.rs`.

## `tx` - transmitting (experimental)

Turns "send this message in that slot" into keyed audio at the right moment:

* `ft8_waveform` encodes a message (the WSJT-X-identical modulator in `rustyft8`) and refuses one
  that would not go out as written: an over-long message would otherwise become truncated free text.
* `TxScheduler` asks a `TxSource` what to send shortly before each slot. It keys PTT 0.2 s
  before the audio, starts the audio 0.5 s into the slot as WSJT-X does (DT = 0), and unkeys
  after it ends. A reply that is decided late still goes out, up to 1.5 s late, with the front
  of the waveform cut so the rest stays aligned to the slot. It is a state machine advanced with
  the current time, so it is tested with simulated time; `TxRunner` drives it from a real clock.
* `Ptt` keys the radio: `Vox` (no control: the radio keys on audio) or `rig::Rigctld` (below).
  Direct Icom CI-V and serial RTS/DTR come next.
* `AudioSink` is where the audio goes: `SoundCardSink` (the rig's USB codec), or `WavSink`, which
  writes each transmission to a `YYMMDD_HHMMSS.wav` file that `rustyft8 decode` reads.

Halting cuts the audio and unkeys at once, and dropping the scheduler or runner does the same,
so an error or shutdown cannot leave the transmitter keyed.

```sh
rustyft8 send "CQ N0YPR DN70"                       # writes ./YYMMDD_HHMMSS.wav at the next slot
rustyft8 decode 261223_141245.wav                   # ... and it decodes: 1234 Hz, DT 0.0
rustyft8 send "CQ N0YPR DN70" --device "USB Audio CODEC" --rigctld localhost --level 0.3   # real RF
```

The scheduler is tested end to end: what it plays is put back into a slot of noisy audio and
decoded by the real decoder, on time and with a late start.

`examples/acoustic_qso.rs` runs a complete QSO through real audio hardware: two stations (N0YPR
calls CQ, K1ABC answers) share one computer's speakers and microphone, each driven by the QSO
engine, and both log the contact. It has completed CQ to 73 over a laptop's speakers and mic:

```sh
cargo run --release -p rustyft8-server --example acoustic_qso -- "MacBook Pro Microphone" "MacBook Pro Speakers" 0.3
``` The QSO engine is not yet connected
to it, and nothing has been transmitted through a radio yet.

## `rig` - radio control through Hamlib's rigctld

(For an Icom radio on the network, [`icom`](#icom---icom-radios-over-the-network) needs no Hamlib.)

Many operators already run [Hamlib](https://hamlib.github.io/)'s `rigctld` for their radio,
sometimes shared with a logger. `rig::Rigctld` connects to it over TCP (port 4532 by default)
for PTT, dial frequency and mode, so every radio Hamlib supports works without radio-specific
code here.

```sh
rigctld -m 3085 -r /dev/ttyACM0 &               # e.g. an IC-705 on USB; `rigctl -l` lists models
rustyft8 rig                                    # frequency, mode and PTT as rigctld reports them
rustyft8 rig --freq 14074 --mode PKTUSB         # set them
```

* It uses Hamlib's extended response format, in which every reply ends in `RPRT <code>`, and
  turns error codes into words ("command rejected by the radio", "radio is powered off", ...).
* `PttMode::Data` sends `T 3` (data PTT) rather than `T 1`, for radios that take audio from the
  rear or USB input only in data mode; WSJT-X offers the same choice.
* A dropped connection is reopened and the command retried once, and a client that keyed the
  radio unkeys it when dropped.

Tested against a stand-in rigctld that speaks the protocol (`tests/rigctld_client.rs`); not yet
against a real rigctld and radio.

## `icom` - Icom radios over the network

Icom's network-capable radios (IC-705, IC-9700, IC-7610, IC-905, ...) carry receive audio,
transmit audio and CI-V control over Wi-Fi or Ethernet. `icom::Icom` speaks that protocol
directly: no USB cable, sound card, Hamlib or helper program between the radio and the station.

```sh
rustyft8 listen --source icom --host 192.168.1.50 --icom-user n0ypr --icom-password secret
```

```toml
# ~/.rustyft8/server.toml, for `rustyft8 server`
[radio]
source = "icom"
host = "192.168.1.50"
user = "n0ypr"
password = "secret"
```

With `server`, the radio is also the transmitter (its audio link), the PTT and the dial (both by
CI-V), unless `[transmit]` names a sound card, WAV files or rigctld.

On the radio, three things: network control on, a network user (the name and password given
above), and the data-mode audio input set to the network so what we send is what goes out. Then
use a data mode (USB-D) for FT8. The menus, as best I know them (check your radio's manual):

| Radio | Network control and user | Transmit audio from the network |
|---|---|---|
| IC-705 | Set > WLAN Set > Remote Settings: Network Control ON, Network User1 | Set > Connectors > MOD Input > DATA MOD: **WLAN** |
| IC-9700 | Set > Network: Network Control ON, Network User1 | Set > Connectors > MOD Input > DATA MOD: **LAN** |
| IC-7610 | Set > Network: Network Control ON, Network User1 | Set > Connectors > MOD Input > DATA1 MOD: **LAN** (FT8 in USB-D1) |
| IC-905 | Set > Network: Network Control ON, Network User1 | Set > Connectors > MOD Input > DATA MOD: **LAN** |

The IC-705 can also be the access point the Pi joins, which suits the field. The IC-R8600 is a
receiver: `listen`, or `server` without a callsign. Radios with no network port (IC-7300,
IC-7100, IC-9100) can still be reached through a PC running Icom's RS-BA1 Remote Utility or
wfview's server, which speak the same protocol; when such a server lists more than one radio,
the first is used.

Which radio it is, and its CI-V address, come from the radio itself when we log in, so nothing
model-specific needs setting here. Frequencies are set in the form the radio itself uses: five
bytes, or six on the IC-905, whose bands go past 10 GHz.

How it works:

* The radio listens on three UDP ports: control (50001), CI-V (50002) and audio (50003). On the
  control port we log in, the radio says what it is (model, CI-V address), and we ask it to open
  the other two; the login token is renewed every minute, as the radio expects.
* Each port is its own link (`icom/link.rs`): a handshake, pings both ways, and numbered packets
  either end can ask for again. Received packets are put back in order; one that never arrives is
  given up on after 100 ms so audio keeps flowing.
* Audio is 48 kHz 16-bit mono both ways, four times the decoder's 12 kHz. Received audio is timed
  by counting samples, like a sound card, and re-anchored every few seconds against the
  least-delayed packet, so a lost packet cannot leave the slots misplaced.
* The radio holds 300 ms of transmit audio before sending it, to ride out Wi-Fi hiccups, so the
  transmitter starts that much earlier and the signal still leaves at the usual 0.5 s into the
  slot.
* CI-V: dial frequency (read and set), PTT, and a tuner cycle. The radio's own announcements of a
  new frequency (someone turned the knob) are followed too.
* Meters: on connecting, each CI-V meter (S, output power, SWR, ALC, COMP, supply voltage, drain
  current) is asked for once, and those the radio answers are read four times a second and sent
  to the browser. S, power, SWR, ALC and COMP are converted with Icom's published scales; voltage
  and current, whose scales differ by model, are shown as bars.

Tested against a fake radio that speaks the protocol (`src/icom/tests.rs`): logging in, a wrong
password, audio both ways, CI-V commands, a packet asked for again, a clean logout, a server
listing two radios, and six-byte frequencies. Not yet against a real radio.

Not yet checked on the dual-receiver radios (IC-9700, IC-7610): dial commands go to the selected
receiver, and the mono audio asked for should be the main one.

## `drive` - transmit level, by hand or from the radio's meters

The level the radio gets can be changed at any time (`set_tx_level` on the websocket), at once
even while the Tone is going out, so the WSJT-X routine works from the phone: hold the tone,
raise the level until the radio's ALC shows, back off. The level is remembered per band in
`~/.rustyft8/drive.json`, and set again when the band changes.

With a radio that reports its meters (an Icom on the network), `auto_drive` does that routine
itself: a tone from -30 dB, raised 2 dB at a time, waiting for the radio's buffered audio and
meters after each step, until ALC rises from rest or output power stops rising; then 2 dB less is
set and remembered. `halt` stops it, leaving the level alone. Any other radio gets no meters and
no automatic setting; the browser shows neither.

The sweep itself (`drive::Sweep`) is pure and tested against model radios that limit at known
levels, with power only, ALC only, both, or neither; `tests/drive.rs` runs it through the station
with the real transmit runner.

## `enrich` - who sent a decode, and where they are

The decoder reports exactly what WSJT-X would. The server adds, per decode, what it knows about
the station that sent it (`info` on each websocket decode):

* **call and grid**: the grid from the message when it carries one (CQs, first calls), else the
  one last heard from that call (`grid_in_msg` says which);
* **distance and bearing** from your grid (between 4-character square centres, so good to
  roughly +-50-100 km);
* **country, continent, CQ and ITU zones** from `cty.dat`, handling portable calls
  (`W1AW/KH6`) and WSJT-X's KG4 rule (only KG4 + two letters is Guantanamo);
* **state or province** (US, Canada, Australia) from the grid square: approximate, since a
  callsign does not say, and a square on a border lists every region it touches.
* **a map position**: the grid square's centre, or the country's reference point from
  `cty.dat` when no grid has been heard (`pos` says which);
* **`new`**, the worked-before flags (call, call on this band, country, country on this band,
  state, grid): the field is there now but null until the QSO log exists.

`cty.dat` is the Amateur Radio Country Files' table (country-files.com, by AD1C, MIT licence;
`data/cty.dat.LICENSE`). A copy is built in, so this works offline; `rustyft8 update-cty`
saves a newer one to `~/.rustyft8/cty.dat`, and the server uses whichever is newer (or
`[station] cty`). The grid-to-region table `data/grid_regions.tsv` is generated by
`tools/gen_grid_regions.py` from Natural Earth's public-domain boundaries.


## `pskreporter` - who heard us, and reporting who we hear

* **Who heard us** (on by default once a callsign is set): every five minutes - PSKReporter's
  requested limit - the server asks `retrieve.pskreporter.info` which stations reported hearing
  your callsign in the last `[pskreporter] minutes` (default 10), and sends the result to the UI as
  `heardby`, each with grid, SNR, RF frequency, mode and map position. `query = false` turns it off.
  HTTPS trusts the operating system's certificates, so networks that intercept HTTPS still work.
* **Reporting who we hear** (off; `[pskreporter] send = true` turns it on): the stations we decode are sent to
  `report.pskreporter.info:4739` as WSJT-X sends them - IPFIX over UDP, batched every two
  minutes, each callsign at most every five minutes - at their RF frequency, so only when the
  dial is known (rig control) and a callsign and grid are set. The packet format is a byte-
  for-byte port of WSJT-X's `PSKReporterIPFIX.cpp`.

## `qso` - QSO automation

`QsoEngine` turns decodes into the next transmission, following WSJT-X's auto-sequencer for
standard FT8 QSOs (Tx1-Tx6, RR73 or RRR closing, hashed forms for nonstandard calls). It is
pure logic with no audio, clock or radio; see the module docs for the call pattern.

* **Click to start** - `start_qso(rx)` on any decode (a CQ, a call to you, or a message to
  someone else).
* **Start anywhere in the cycle** - `start_at(tx_number, dx_call, parity, rpt)` is the
  equivalent of WSJT-X's Tx1-Tx6 buttons: begin at any message (6 = CQ) with any station, and
  auto-sequencing continues from the next decode. `set_tx_number(n)` switches the queued
  message mid-QSO without losing the partner.
* **Calling CQ** - `call_cq(parity)`; replies are answered automatically by a policy
  (`First`, `MaxDistance`, `MaxSnr`, `MinSnr`) or only on a click (`reply_to_my_cq: None`).
* **Auto-answering CQs** - set `answer_cqs: Some(policy)`; while idle, the best CQ in each batch
  of decodes is answered, and an unanswered call is abandoned after `pounce_max_tx` tries.
* Reports sent are the SNR measured on the partner's last decode, the TX frequency follows the
  partner (unless `hold_tx_freq`), and transmissions use the slot opposite the partner's.
* Safety stops: watchdog (same message for `watchdog_minutes`), `max_repeats`, and stop when
  the partner answers someone else on top of your frequency. `continue_cq` resumes CQing after a
  logged QSO. `apply_to_decoder` feeds own/DX call, QSO progress and frequencies to the decoder
  so AP decoding works on the partner's replies.

This layer is checked by scenario tests (response table, CQ policies, watchdog, two engines
working each other, and a full QSO over simulated noisy audio), **not** against WSJT-X itself:
WSJT-X's sequencing lives in its GUI code and cannot be run headlessly. Contest exchanges,
Fox/Hound and compound-call (type 2) legacy messages are not handled.

## A caution about verification

Unlike the decoder, this crate is **not** verified against WSJT-X. WSJT-X's auto-sequencer lives
inside its GUI code (`mainwindow.cpp`) and cannot be run headlessly, so there is nothing to diff
against. The behaviour was ported by reading that source, and is covered by scenario tests: the
full response table, each CQ-selection policy, the watchdog and retry limits, two engines working
each other, and a complete QSO over simulated noisy audio (encode, noise, decode).

## License

GPL-3.0-or-later. The sequencing behaviour is derived from WSJT-X ((c) Joe Taylor K1JT and the
WSJT Development Group, GPLv3).
