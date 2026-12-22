<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# rustyft8-server

The RustyFT8 back end: everything a user interface needs that is not the protocol itself.

The [`rustyft8`](../rustyft8) crate decodes and encodes; this crate decides what to *do* about
it. Keeping them apart means the WSJT-X-verified code stays free of application concerns, async
runtimes and wire formats.

Today it contains audio input and the QSO automation. The websocket interface, station
configuration and logging will live here too.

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
