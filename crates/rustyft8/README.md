<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# rustyft8

The FT8 and FT4 protocol library: messages, forward error correction, modulation, DSP and the
decoders, plus slot timing and clock recovery for live audio.

Built to behave **identically to WSJT-X 3.0.2**. It is a close port of the reference
algorithms, verified against the real WSJT-X Fortran code; where WSJT-X has quirks, they are
reproduced on purpose. FT8 meets that bar today. FT4's encoder is byte-identical but its
decoder still misses a few decodes per hundred (see [FT4](#ft4)).

```rust
use rustyft8::{Decoder, Params};
# let audio: Vec<f32> = vec![];
for d in Decoder::new().decode(&audio, &Params::default()) {
    println!("{:>4} {:>5.1} {:>5.0}  {}", d.snr, d.dt, d.freq, d.message);
}
```

Audio is `f32` scaled like 16-bit samples (full scale +-32768), mono at 12 kHz.

## Using it as a library

```rust
use rustyft8::{Context, Decoder, Params, frame_with_signal, pack77, tones_from_bits};

// Encode
let mut ctx = Context::new();
let packed = pack77("CQ K1ABC FN42", &mut ctx);          // 77 bits + (i3, n3)
let tones = tones_from_bits(&packed.bits);                // 79 channel symbols
let audio = frame_with_signal(&tones, 1500.0, 0.5, 10000.0); // 15 s @ 12 kHz

// Decode (keep one Decoder across slots so callsign hashes persist)
let mut dec = Decoder::new();
for d in dec.decode(&audio, &Params::default()) {
    println!("{:>4} {:>5.1} {:>5.0}  {}", d.snr, d.dt, d.freq, d.message);
}
```

Audio passed to `Decoder::decode` is `f32` scaled like 16-bit samples (full scale ±32768).

## Streaming (for a live UI)

`rustyft8::stream::StreamDecoder` takes audio chunks with UTC timestamps, cuts them into 15 s
slots, and emits WSJT-X-style progressive results: an **early** event at about 11.8 s into the
slot and a **final** event at about 14.4 s containing only the decodes not already reported.
A slot joined more than 0.2 s late is skipped. Call `push` from a worker thread; it blocks for
the 0.5-1 s each decode takes. `rustyft8 replay file.wav` demonstrates it on a recording.

```rust
use rustyft8::{Params, StreamDecoder, Stage};
let mut sd = StreamDecoder::new(Params::default());
sd.decoder_mut().set_calls("K1ABC", "");              // optional: own/DX call
// for every audio chunk from the sound card (12 kHz mono f32, +-32768 scale):
for ev in sd.push(&chunk, unix_time_of_first_sample) {
    // ev.stage is Stage::Early or Stage::Final, ev.slot_start the slot's UTC start
    for d in ev.decodes { println!("{} {} {}", d.snr, d.freq, d.message); }
}
```

For a one-shot decode of a whole slot (or finer control), use `Decoder::decode`, or
`begin_slot` / `decode_early` / `decode_final` directly.

## Beyond WSJT-X: the optional rescue pass

By default the decoder reproduces WSJT-X exactly, including a weakness: it subtracts every
decode, repeats included, so a weak station sitting almost on top of a strong one can be
damaged by the repeated subtraction (on real audio, `CQ NP4TX FK68` was lost to a +2 dB signal
2 Hz away). `Params { rescue: true, .. }` (CLI: `--rescue`) adds a second look *after* the
normal WSJT-X-identical decode: it starts again from the original audio, subtracts each distinct
decoded message once, and retries candidates with a strong sync metric (`rescue_min_sync`,
default 3.0; lower finds more but with less certainty). The result is always a superset of the
WSJT-X decodes, unchanged, plus extra decodes marked `ap_type == 9` (printed as `r`). Through
`StreamDecoder` they arrive as a separate `Stage::Rescue` event a few seconds after `Final`, so
the normal results are never delayed. It costs roughly 1 s more on a busy slot.

What has been measured: on the seven real slots it adds 5 messages to 378; two are independently
confirmed (WSJT-X itself decodes the same stations - `CQ NP4TX FK68` and the identical
`CQ K3DCK EN70` - in neighbouring slots) and the rest are plausible but unconfirmable. On
synthetic data, where the truth is known, it produced no false decodes (see the numbers in
`tools/rescue_eval.py`). It cannot be checked against WSJT-X, since WSJT-X does not decode these.

## Working without a trustworthy system clock

FT8 needs slot boundaries right to about a second. **By default the system clock is trusted
as is** (`ClockMode::System`, offset 0). If it can't be trusted (say, in the field without NTP),
pick another source with `StreamDecoder::set_clock_mode`. Instead of disciplining the OS clock,
the decoder then keeps its own offset (`corrected_utc = system_time + offset`; pass *system*
timestamps to `push`, get corrected UTC in `slot_start`). Choosing `System` again removes any
correction.

| Mode | Source | Works from | Limits |
|---|---|---|---|
| `System` (default) | the operating-system clock | - | only as good as the system clock |
| `Decodes` | median DT of the stations decoded each slot | errors up to about +-1.5 s | needs decodes; damped, with a dead band |
| `Audio` | Costas sync peaks of *all* signals (decoded or not), folded modulo 15 s | any error | accurate to the stations' own clock scatter (~0.1-0.2 s); needs 30 s+ of audio and a few signals; cannot tell even slots from odd (15 s ambiguity) |
| `Gps` | `gpsd` (PPS if available) or raw NMEA from a device | absolute | PPS: milliseconds. NMEA/TPV only: limited by the receiver's output delay (set `receiver_delay`) |

```rust
use rustyft8::clock::{ClockMode, GpsConfig, GpsMonitor, GpsSource};
sd.set_clock_mode(ClockMode::Audio);          // or Decodes
sd.attach_gps(GpsMonitor::spawn(GpsSource::Gpsd("127.0.0.1:2947".into()), GpsConfig::default()));
for adj in sd.take_adjustments() { /* show "clock corrected by ..." in the UI */ }
let system_time_to_transmit = sd.clock().utc_to_system(slot_start); // schedule TX in system time
```

Changes take effect at slot boundaries (after the final decode), so a slot is never cut in the
middle. The helper commands `rustyft8 clock-gps --gpsd 127.0.0.1:2947` (or `--nmea /dev/ttyACM0
--baud 9600`) show what the receiver reports, `rustyft8 clock-audio file.wav --start T` estimates
the error of a recording, and `rustyft8 replay file.wav --clock system|audio|decodes` shows the live
tracking. These estimators are tested on simulated recordings with known clock errors (from
-7.4 s to +6.8 s), a fake `gpsd` and a fake NMEA receiver; they have not been tried on a real
dongle or real off-air audio.

## FT4

FT4 (7.5 s slots, 4-GFSK) shares the message layer and the LDPC(174,91) code with FT8; only the
modulation and DSP front end differ. The encoder is verified byte-for-byte against WSJT-X
`ft4code` on the same 869-message corpus (bits, the FT4 scramble, CRC, parity and all 105
tones), and the waveform against `gen_ft4wave`.

```sh
rustyft8 ft4-decode slot.wav          # 12 kHz WAV, one 7.5 s slot
```

The decoder is **not yet identical to WSJT-X**: on 31 real off-air slots it finds 443 of the
446 decodes WSJT-X finds (442 shared, 1 extra), with identical SNR on 439 of them. The
remaining handful are pinned by `crates/rustyft8/tests/real_ft4_audio.rs` so they cannot silently grow. AP
decoding is limited to the CQ hypothesis; the callsign-dependent AP passes and contest modes
are not implemented for FT4.

## What is implemented

| Area | Module | Ported from WSJT-X |
|---|---|---|
| All 77-bit message types (standard, EU VHF, RTTY RU, nonstandard-call, DXpedition, Field Day, telemetry, free text, WSPR-in-FT8) and callsign hashing | `ft8::message` | `packjt77.f90` |
| CRC-14, LDPC(174,91) encode, belief propagation, OSD | `ft8::crc`, `ft8::ldpc` | `encode174_91`, `decode174_91`, `osd174_91`, `bpdecode174_91` |
| GFSK modulation | `ft8::modulate` | `genft8`, `gen_ft8wave` |
| Candidate search, downsampling, fine sync, baseline | `ft8::dsp` | `sync8`, `sync8d`, `ft8_downsample`, `get_spectrum_baseline` |
| Soft demod, multi-pass decode, signal subtraction, AP types 1-6, contest modes | `ft8::decode` (`mod`/`passes`/`ft8b`/`ap`/`subtract`) | `ft8b`, `ft8_decode`, `subtractft8` |
| a7 and a8 decoders | `ft8::ap` | `ft8_a7`, `ft8_a8d` |
| Streaming decode with early results | `stream` | slot timing of `jt9` / `decoder.f90` |
| QSO auto-sequencing | `qso` | `auto_sequence`, `processMessage`, `genStdMsgs` (GUI code) |

The decoder reproduces WSJT-X's three-stage handling of a slot (early pass on the audio available
after 11.8 s, subtraction of those signals using refined timing, final pass), because the final
result depends on it.

## Verification

The WSJT-X 3.0.2 source (`reference/`) was built locally with `gfortran` (the pieces needed:
`ft8code`, a wrapper around `unpack77`, and a driver around the real `ft8_decode` module; see
`build/ref/build_ref.sh`). Everything below compares against those real programs.

* **Encoder** — 869 messages (every `*.txt` message list shipped in `lib/77bit`, WSJT-X's own
  `ft8_testmsg` list, plus seeded random messages of every type) must match `ft8code` on packed
  bits, message type, re-decoded text, CRC, parity bits and all 79 tones.
  `crates/rustyft8/tests/ft8code_vectors.rs`
* **Message unpacking** — 12,400 arbitrary 77-bit words (all 64 `i3.n3` values, plus fully random)
  must unpack to the same text, or be rejected, exactly as WSJT-X does, with hash tables evolving
  identically. This found several corner cases a hand-written test would not.
* **Decoder** — recordings of 1-25 simulated signals in noise (SNR down to −28 dB) decode to the
  same message set, with the same frequency/DT and the same SNR estimate (±1 dB rounding), as
  WSJT-X for decoding depths 1, 2 and 3. a7/a8/AP decodes agree too. Scenarios, including contest
  modes and hash learning across slots, are replayed by `crates/rustyft8/tests/decode_vs_wsjtx.rs`.
* **Waveform** — matches `gen_ft8wave` to about 0.3% of full scale; the residual grows with
  carrier frequency and is consistent with WSJT-X's single-precision phase accumulation.

* **Real off-air audio** - seven consecutive slots of a busy 20 m band (378 decodes) must match
  WSJT-X message for message with identical SNRs: `crates/rustyft8/tests/real_audio.rs`. This exposed a
  loop-order subtlety that synthetic signals never triggered: with ~55 signals the same message
  is often decoded from two neighbouring candidates, and WSJT-X's `ft8b` subtracts *every*
  successful decode before the duplicate check, so repeats are subtracted twice.

### Running the tests

`cargo test` needs nothing beyond the repository: the fixtures it replays, including the real
off-air recordings, are committed under `crates/rustyft8/tests/data/`.

### Rebuilding the reference

The WSJT-X source tree (`reference/`) and the binaries built from it (`build/`) are **not** in
the repository - together they are about 290 MB, and the source is a published release that is
better fetched than vendored. They are only needed to regenerate fixtures or investigate a
divergence, not to run the tests.

To recreate them, from the repository root:

```sh
mkdir -p reference && cd reference
curl -LO https://github.com/WSJTX/wsjtx/releases/download/v3.0.2/wsjtx-3.0.2-src.tar.gz
mkdir -p wsjtx-src && tar -xzf wsjtx-3.0.2-src.tar.gz -C wsjtx-src
cd ..
```

Then build the comparison binaries and regenerate fixtures:

```sh
build/ref/build_ref.sh                       # needs gfortran and fftw (brew install gcc fftw)
python3 tools/gen_vectors.py build/ref/ft8code reference/wsjtx-src/wsjtx-3.0.2/lib tests/data/ft8code_vectors.tsv
python3 tools/gen_decode_fixtures.py
python3 tools/compare.py --files 60 --nsig-max 25 --snr-lo -28 --snr-hi -10
python3 tools/compare_ap.py --mode a7 --cases 20
tools/run_sweeps.sh                          # every message type, every contest mode
python3 tools/gen_real_fixture.py DIR        # record WSJT-X's decodes of a folder of real slots
```

## Scope and limits

* The target is WSJT-X's standard FT8 decoder. WSJT-X 3.0 also ships an optional experimental
  multithreaded decoder (`lib/ft8var`, "Use multithreaded FT8 decoder"; off by default). It uses
  different heuristics and is **not** ported.
* SuperFox (`ncontest = 7` with SuperFox enabled) is a different mode and is not implemented.
* Output order within a slot, SNR estimates and which weak signals decode depend on floating-point
  details; across the thousands of decodes compared, SNR differed by 1 dB in about 1 in 400.
* Decoding is single-threaded: about 0.5-1 s for a sparse or synthetic slot, about 2 s for a
  very busy real band (~55 signals), where the `-O1` Fortran reference build used for
  verification needs about 4 s.

## Diagnosing a divergence from WSJT-X

Set `RUSTYFT8_TRACE=1` to make `decode` print, on stderr, every candidate (`CAND stage pass n
freq dt sync`) and every successful decode (`RES ...`) per pass. Build an instrumented copy of
the reference decoder elsewhere (`build/ref/build_trace.sh`, which never touches the existing
reference binaries; patch a *copy* of `ft8_decode.f90` to print the same lines) and compare with
`tools/trace_diff.py` / `tools/trace_report.py`. The first pass whose candidate list or decode set
differs is where the two decoders part ways.

## License

GPL-3.0-or-later. The algorithms are derived from WSJT-X (© Joe Taylor K1JT and the WSJT
Development Group, GPLv3).
