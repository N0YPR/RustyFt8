// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
mod config;

use clap::{Parser, Subcommand};
use rustyft8::{Decoder, Params};
use rustyft8::fec::ldpc::encode_with_crc;
use rustyft8::message::{pack77, unpack77, Context};
use rustyft8::ft8::modulate::{frame_with_signal, tones_from_bits};
use rustyft8::audio::sim::{simulate, SimSignal};
use rustyft8::stream::{SlotEvent, Stage, StreamDecoder};
use rustyft8::clock::{self, ClockMode, GpsConfig, GpsMonitor, GpsSource};
use rustyft8::audio::wav;
use rustyft8_server::audio::AudioSource;

#[derive(Parser)]
#[command(name = "rustyft8", version, about = "FT8 encoder/decoder compatible with WSJT-X")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
// Parsed once at start-up: one variant being large (listen's options) costs nothing.
#[allow(clippy::large_enum_variant)]
enum Cmd {
    /// Encode a message; print packing details (like WSJT-X ft8code) and optionally write a WAV.
    Encode {
        /// Message text, e.g. "CQ K1ABC FN42"
        message: String,
        /// Write a 15 s, 12 kHz mono WAV containing the signal
        #[arg(short, long)]
        output: Option<String>,
        /// Audio frequency of tone 0 in Hz
        #[arg(short, long, default_value_t = 1500.0)]
        freq: f64,
        /// Time offset in seconds relative to the nominal 0.5 s start
        #[arg(long, default_value_t = 0.0)]
        dt: f64,
        /// Peak amplitude (0..32767) of the written signal
        #[arg(long, default_value_t = 10000.0)]
        amp: f32,
    },
    /// Decode FT8 signals from one or more 12 kHz WAV files (one 15 s slot each).
    Decode {
        files: Vec<String>,
        /// Low edge of the search range (Hz)
        #[arg(long, default_value_t = 200)]
        freq_min: i32,
        /// High edge of the search range (Hz)
        #[arg(long, default_value_t = 4000)]
        freq_max: i32,
        /// RX frequency (Hz): decodes near it are prioritised
        #[arg(long, default_value_t = 1500.0)]
        rx_freq: f32,
        /// Decoding depth 1..3
        #[arg(short, long, default_value_t = 3)]
        depth: i32,
        /// Own callsign (enables AP decoding with --ap)
        #[arg(long, default_value = "")]
        mycall: String,
        /// DX callsign
        #[arg(long, default_value = "")]
        hiscall: String,
        /// Enable a-priori decoding
        #[arg(long)]
        ap: bool,
        /// DX station grid (for a8 decoding)
        #[arg(long, default_value = "")]
        grid: String,
        /// Try the a8 decoder at --rx_freq (needs --ap, --mycall, --hiscall, --grid)
        #[arg(long)]
        a8: bool,
        /// Extra rescue pass: decode weak stations hidden by repeated subtraction (marked "r").
        /// Slower; goes beyond what WSJT-X decodes.
        #[arg(long)]
        rescue: bool,
        /// Minimum coarse sync metric for rescue candidates
        #[arg(long, default_value_t = 3.0)]
        rescue_min_sync: f32,
        /// WSJT-X contest mode number (0 none, 1 NA VHF, 2 EU VHF, 3 Field Day, 4 RTTY, 5 WW Digi, 8 ARRL Digi)
        #[arg(long, default_value_t = 0)]
        contest: i32,
    },
    /// Synthesize a noisy test recording containing one or more FT8 signals.
    Simulate {
        /// Output WAV file
        #[arg(short, long)]
        output: String,
        /// Signal as "MESSAGE,FREQ_HZ,DT_S,SNR_DB" (repeatable)
        #[arg(short, long = "sig", required = true)]
        sigs: Vec<String>,
        /// Noise seed
        #[arg(long, default_value_t = 1)]
        seed: u64,
    },
    /// Feed a recording (any length, 12 kHz or convertible) through the streaming decoder in
    /// small chunks, printing early and final decodes per 15 s slot as they become available.
    Replay {
        file: String,
        /// UTC time (Unix seconds) of the first sample; default 0 = slot aligned
        #[arg(long, default_value_t = 0.0)]
        start: f64,
        /// Chunk size in milliseconds
        #[arg(long, default_value_t = 100)]
        chunk_ms: u64,
        /// Also run the rescue pass (delivered as a late "rescue" event)
        #[arg(long)]
        rescue: bool,
        /// Decoding depth 1..3
        #[arg(short, long, default_value_t = 3)]
        depth: i32,
        /// Clock source: system (default), decodes or audio
        #[arg(long, default_value = "system")]
        clock: String,
    },
    /// Show the clock offset reported by a GPS receiver (gpsd or raw NMEA), once per second.
    ClockGps {
        /// gpsd address, e.g. 127.0.0.1:2947
        #[arg(long)]
        gpsd: Option<String>,
        /// NMEA device or file, e.g. /dev/ttyACM0 (configure the port first with stty)
        #[arg(long)]
        nmea: Option<String>,
        #[arg(long, default_value_t = 9600)]
        baud: u32,
        /// Seconds from the true UTC second to the start of the NMEA sentence
        #[arg(long, default_value_t = 0.0)]
        delay: f64,
        /// How long to watch (seconds)
        #[arg(long, default_value_t = 30)]
        seconds: u64,
    },
    /// Estimate the clock error of a recording (>= 30 s, 12 kHz) from its audio alone.
    ClockAudio {
        file: String,
        /// Time of the first sample, Unix seconds, as read from the (possibly wrong) clock.
        /// Default 0 treats the file start as an exact slot boundary.
        #[arg(long, default_value_t = 0.0)]
        start: f64,
    },
    /// Decode FT4 signals from one or more 12 kHz WAV files (one 7.5 s slot each).
    Ft4Decode {
        files: Vec<String>,
        /// Decoding depth 1..3
        #[arg(short, long, default_value_t = 3)]
        depth: i32,
        /// Low edge of the search range (Hz)
        #[arg(long, default_value_t = 200.0)]
        freq_min: f32,
        /// High edge of the search range (Hz)
        #[arg(long, default_value_t = 4000.0)]
        freq_max: f32,
    },
    /// List the sound-card devices: inputs for `--source soundcard`, outputs for `send --device`.
    Devices,
    /// Transmit one FT8 message in the next suitable slot (experimental).
    ///
    /// By default the audio is written to a WAV file named after the slot, which `decode` reads:
    /// the whole transmit path with no radio. With --device it is played out of that sound card
    /// instead, keyed through Hamlib's rigctld with --rigctld, or by the radio's VOX without it.
    /// That is a real transmission: be licensed, on a clear frequency, and start into a dummy load.
    ///
    /// Examples:
    ///   rustyft8 send "CQ N0YPR DN70"
    ///   rustyft8 send "K1ABC N0YPR -12" --freq 1234 --slot odd --wav-dir /tmp/tx
    ///   rustyft8 send "CQ N0YPR DN70" --device "USB Audio CODEC" --rigctld localhost --level 0.3
    Send {
        message: String,
        /// Audio frequency of tone 0, Hz
        #[arg(long, default_value_t = 1500.0)]
        freq: f32,
        /// Which slots: even (:00/:30), odd (:15/:45) or next
        #[arg(long, default_value = "next")]
        slot: String,
        /// Directory for the WAV file (when not using --device)
        #[arg(long, default_value = ".")]
        wav_dir: String,
        /// Play out of this sound-card output ("default" for the system default) instead of writing a file
        #[arg(long)]
        device: Option<String>,
        /// Output level, fraction of full scale; set it so the radio's ALC stays at zero
        #[arg(long, default_value_t = 0.5)]
        level: f32,
        /// Key the radio through Hamlib's rigctld at HOST[:PORT] (port 4532 by default)
        #[arg(long)]
        rigctld: Option<String>,
        /// With --rigctld: use data PTT (T 3), so the radio takes audio from its rear/USB input
        #[arg(long)]
        data_ptt: bool,
    },
    /// Download the latest cty.dat (callsign prefixes to countries) to ~/.rustyft8/cty.dat.
    ///
    /// A copy is built in, so this is only needed to pick up changes since this build; the
    /// server uses whichever is newer.
    UpdateCty,
    /// Show what Hamlib's rigctld reports for the radio, and optionally set its frequency or mode.
    ///
    /// Examples:
    ///   rustyft8 rig
    ///   rustyft8 rig --rigctld pi.local:4532 --freq 14074 --mode PKTUSB
    Rig {
        /// rigctld at HOST[:PORT]
        #[arg(long, default_value = "127.0.0.1")]
        rigctld: String,
        /// Set the dial frequency, kHz
        #[arg(long)]
        freq: Option<f64>,
        /// Set the mode, e.g. USB or PKTUSB
        #[arg(long)]
        mode: Option<String>,
    },
    /// Decode continuously from a live source, printing each decode as it is found.
    ///
    /// Terminal only; `server` runs the station, with the web UI and transmitting.
    ///
    /// Examples:
    ///   rustyft8 listen --source openwebrx --host some-receiver.example.org --freq 7074
    ///   rustyft8 listen --source soundcard --device "USB Audio CODEC"
    ///   rustyft8 listen --source kiwisdr --host example.proxy.kiwisdr.com --freq 7074
    Listen {
        #[command(flatten)]
        rx: RxArgs,
    },
    /// Run the station and serve the web UI that drives it.
    ///
    /// Decodes from a source and serves the waterfall, decodes, QSOs, transmitting, rig control
    /// and PSKReporter to a browser. Open the printed address on a phone or tablet on the same
    /// network.
    ///
    /// Examples:
    ///   rustyft8 server --source soundcard --device "USB Audio CODEC" --tx-device "USB Audio CODEC" --rigctld localhost --data-ptt
    ///   rustyft8 server --source openwebrx --host some-receiver.example.org --freq 7074   # receive only
    ///   rustyft8 server --source file --file slot.wav --call N0YPR --tx-wav /tmp/tx      # no radio
    ///
    /// Every option can also go in a config file, ~/.rustyft8/server.toml (or --config), as
    /// `tx-device = "USB Audio CODEC"`, `data-ptt = true` and so on; the command line overrides it.
    #[command(args_override_self = true)]
    Server {
        /// Read options from this TOML file instead of ~/.rustyft8/server.toml
        #[arg(long)]
        config: Option<String>,
        #[command(flatten)]
        rx: RxArgs,
        /// Address to serve the web UI on (0.0.0.0 for every network interface)
        #[arg(long, default_value = "0.0.0.0:8080")]
        web: String,
        /// Your callsign (else the one last set in the web UI)
        #[arg(long)]
        call: Option<String>,
        /// Your 4-character grid: distances and bearings to other stations, and transmitting
        #[arg(long, default_value = "")]
        grid: String,
        /// cty.dat for countries (default: the newer of the built-in copy and ~/.rustyft8/cty.dat)
        #[arg(long)]
        cty: Option<String>,
        /// Transmit audio out of this sound-card output ("default" for the system default)
        #[arg(long)]
        tx_device: Option<String>,
        /// Write transmissions to WAV files in this directory instead (testing without a radio)
        #[arg(long)]
        tx_wav: Option<String>,
        /// Key the radio through Hamlib's rigctld at HOST[:PORT]; without it the radio must key on VOX
        #[arg(long)]
        rigctld: Option<String>,
        /// With --rigctld: use data PTT (T 3)
        #[arg(long)]
        data_ptt: bool,
        /// Transmit level, fraction of full scale; set it so the radio's ALC stays at zero.
        /// Default: the level last set for the band (in the web UI), else 0.5
        #[arg(long)]
        tx_level: Option<f32>,
        /// Start with Hold TX frequency on: answering a station leaves TX where it is
        #[arg(long)]
        hold_tx: bool,
        /// Do not ask PSKReporter who heard us (it is asked every 5 minutes once a callsign is set)
        #[arg(long)]
        no_psk: bool,
        /// How far back to ask PSKReporter for reports of us, minutes (max 1440)
        #[arg(long, default_value_t = 10)]
        psk_minutes: u32,
        /// Also send the stations we decode to PSKReporter (off by default; needs a callsign,
        /// a grid and a known dial frequency, e.g. from --rigctld)
        #[arg(long)]
        psk_send: bool,
    },
    /// Print the 79 channel tones of a message.
    Tones { message: String },
}

/// Where the audio comes from and how it is decoded: shared by `listen` and `server`.
#[derive(clap::Args)]
struct RxArgs {
    /// Where the audio comes from: soundcard, icom, openwebrx, kiwisdr or file. `icom` is an
    /// Icom radio over the network (IC-705, IC-9700, ...); `server` then also transmits
    /// through it and controls it by CI-V
    #[arg(long, default_value = "soundcard")]
    source: String,
    /// WAV file for `--source file`, replayed in real time and looped
    #[arg(long)]
    file: Option<String>,
    /// Host name or address of the radio or network receiver (icom, openwebrx, kiwisdr)
    #[arg(long, default_value = "")]
    host: String,
    /// Its port: 8073 by default, or the radio's control port (50001) for icom
    #[arg(long)]
    port: Option<u16>,
    /// The network user name set on the Icom radio
    #[arg(long, default_value = "")]
    icom_user: String,
    /// The network password set on the Icom radio
    #[arg(long, default_value = "")]
    icom_password: String,
    /// Dial frequency in kHz (network sources), e.g. 7074 or 14074
    #[arg(long, default_value_t = 7074.0)]
    freq: f64,
    /// Sound-card device name; omit for the system default
    #[arg(long)]
    device: Option<String>,
    /// Which channel of a stereo device: left, right or mono
    #[arg(long, default_value = "left")]
    channel: String,
    /// FT4 instead of FT8
    #[arg(long)]
    ft4: bool,
    /// Decoding depth 1..3
    #[arg(short, long, default_value_t = 3)]
    depth: i32,
    /// Clock source: system, decodes or audio
    #[arg(long, default_value = "system")]
    clock: String,
    /// Stop after this many seconds (0 = run until interrupted)
    #[arg(long, default_value_t = 0)]
    seconds: u64,
}

/// Slot parity (0 = :00/:30, 1 = :15/:45) from a WSJT-X style `..._HHMMSS.wav` file name.
fn slot_parity(path: &str) -> usize {
    let stem = std::path::Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let t: String = stem.chars().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect();
    if t.len() == 6 && t.chars().all(|c| c.is_ascii_digit()) {
        let sec: usize = t[4..6].parse().unwrap_or(0);
        (sec / 15) % 2
    } else {
        0
    }
}

fn main() {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let args = config::with_config::<Cli>(std::env::args_os().collect(), home.as_deref()).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2)
    });
    let cli = Cli::parse_from(args);
    match cli.cmd {
        Cmd::Encode { message, output, freq, dt, amp } => {
            let mut ctx = Context::new();
            let p = pack77(&message.to_uppercase(), &mut ctx);
            let sent = unpack77(&p.bits, false, &mut ctx).unwrap_or_else(|| "*** bad message ***".into());
            let cw = encode_with_crc(&p.bits);
            let tones = tones_from_bits(&p.bits);
            let bits = |b: &[u8]| b.iter().map(|x| x.to_string()).collect::<String>();
            println!("Message:  {message}\nSent as:  {sent}\nType:     i3={} n3={}", p.i3, p.n3);
            println!("Source-encoded message, 77 bits:\n{}", bits(&p.bits));
            println!("14-bit CRC:\n{}", bits(&cw[77..91]));
            println!("83 parity bits:\n{}", bits(&cw[91..]));
            let t: Vec<String> = tones.iter().map(|x| x.to_string()).collect();
            println!(
                "Channel symbols (79 tones):\n{} {} {} {} {}",
                t[..7].concat(), t[7..36].concat(), t[36..43].concat(), t[43..72].concat(), t[72..].concat()
            );
            if let Some(path) = output {
                let frame = frame_with_signal(&tones, freq, 0.5 + dt, amp);
                wav::write_wav(&path, &frame).unwrap_or_else(|e| {
                    eprintln!("error writing {path}: {e}");
                    std::process::exit(1)
                });
                println!("Wrote {path}");
            }
        }
        Cmd::Simulate { output, sigs, seed } => {
            let mut v = Vec::new();
            for s in &sigs {
                let f: Vec<&str> = s.rsplitn(4, ',').collect(); // snr, dt, freq, message
                if f.len() != 4 {
                    eprintln!("bad --sig {s:?}: expected MESSAGE,FREQ,DT,SNR");
                    std::process::exit(2);
                }
                let num = |x: &str| x.trim().parse::<f64>().unwrap_or_else(|_| {
                    eprintln!("bad number {x:?} in --sig {s:?}");
                    std::process::exit(2)
                });
                v.push(SimSignal { message: f[3].trim().to_string(), freq: num(f[2]), dt: num(f[1]), snr_db: num(f[0]) });
            }
            let frame = simulate(&v, seed, 100.0);
            wav::write_wav(&output, &frame).unwrap_or_else(|e| {
                eprintln!("error writing {output}: {e}");
                std::process::exit(1)
            });
            println!("Wrote {output} with {} signal(s)", v.len());
        }
        Cmd::Replay { file, start, chunk_ms, rescue, depth, clock } => {
            let samples = wav::read_wav(&file).unwrap_or_else(|e| {
                eprintln!("{file}: {e}");
                std::process::exit(1)
            });
            let mut sd = StreamDecoder::new(Params { depth: depth, rescue, ..Params::default() });
            sd.set_clock_mode(match clock.as_str() {
                "decodes" => ClockMode::Decodes,
                "audio" => ClockMode::Audio,
                "system" => ClockMode::System,
                other => {
                    eprintln!("--clock must be system, decodes or audio (got {other})");
                    std::process::exit(2)
                }
            });
            let n = (chunk_ms as usize * 12).max(1);
            let show = |ev: &SlotEvent, t: f64| {
                let stage = match ev.stage {
                    Stage::Early => "early",
                    Stage::Final => "final",
                    Stage::Rescue => "rescue",
                };
                println!("== slot +{:.0}s {stage} (audio time {:.1}s): {} decode(s)", ev.slot_start - start, t - start, ev.decodes.len());
                for d in &ev.decodes {
                    println!("{:>4} {:>5.1} {:>5.0} ~  {}", d.snr, d.dt, d.freq, d.message);
                }
            };
            let mut pos = 0;
            while pos < samples.len() {
                let end = (pos + n).min(samples.len());
                let t = start + end as f64 / 12000.0;
                for ev in sd.push(&samples[pos..end], start + pos as f64 / 12000.0) {
                    show(&ev, t);
                }
                for a in sd.take_adjustments() {
                    println!("== clock {:?}: offset {:+.2}s -> {:+.2}s (confidence {:.2}, evidence {})", a.source, a.old_offset, a.new_offset, a.confidence, a.evidence);
                }
                pos = end;
            }
            let t = start + samples.len() as f64 / 12000.0;
            for ev in sd.flush() {
                show(&ev, t);
            }
        }
        Cmd::ClockGps { gpsd, nmea, baud, delay, seconds } => {
            let source = match (gpsd, nmea) {
                (Some(a), None) => GpsSource::Gpsd(a),
                (None, Some(p)) => GpsSource::NmeaDevice(p),
                _ => {
                    eprintln!("give exactly one of --gpsd or --nmea");
                    std::process::exit(2)
                }
            };
            let mon = GpsMonitor::spawn(source, GpsConfig { baud, receiver_delay: delay, window: 15 });
            for _ in 0..seconds {
                std::thread::sleep(std::time::Duration::from_secs(1));
                match mon.latest() {
                    Some(g) => println!(
                        "offset {:+.3} s ({}; {} samples, spread {:.3} s)",
                        g.offset,
                        if g.precise { "PPS" } else { "sentence arrival: accuracy limited by receiver delay" },
                        g.n,
                        g.spread
                    ),
                    None => println!("waiting for GPS... {}", mon.last_error().unwrap_or_default()),
                }
            }
        }
        Cmd::ClockAudio { file, start } => {
            let samples = wav::read_wav(&file).unwrap_or_else(|e| {
                eprintln!("{file}: {e}");
                std::process::exit(1)
            });
            match clock::estimate_from_audio(&samples, start, 0.0) {
                Some(e) => println!(
                    "clock correction {:+.2} s (mod 15 s; confidence {:.2}, {} sync peaks)\nadd this to the system clock to align with the signals",
                    e.delta, e.confidence, e.signals
                ),
                None => println!("no usable timing found (need >= 30 s of audio containing FT8 signals)"),
            }
        }
        Cmd::Ft4Decode { files, depth, freq_min, freq_max } => {
            use rustyft8::ft4::decode::{Decoder as Ft4Decoder, Params as Ft4Params};
            let mut dec = Ft4Decoder::new();
            let params = Ft4Params { depth, freq_min, freq_max, ..Ft4Params::default() };
            for f in &files {
                let samples = match wav::read_wav(f) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("{f}: {e}");
                        continue;
                    }
                };
                for d in dec.decode(&samples, &params) {
                    println!("{:>4} {:>5.1} {:>5.0} ~  {}", d.snr, d.dt, d.freq, d.message);
                }
                if files.len() > 1 {
                    println!("--- end of {f}");
                }
            }
        }
        Cmd::Devices => {
            use rustyft8_server::audio::soundcard::{input_devices, output_devices};
            for (what, list) in [("input", input_devices()), ("output", output_devices())] {
                match list {
                    Ok(list) if list.is_empty() => println!("no {what} devices found"),
                    Ok(list) => {
                        println!("{} {what} device(s):", list.len());
                        for d in list {
                            println!("  {}{}", d.name, if d.is_default { "  (default)" } else { "" });
                        }
                    }
                    Err(e) => {
                        eprintln!("cannot list {what} devices: {e}");
                        std::process::exit(1);
                    }
                }
            }
        }
        Cmd::Send { message, freq, slot, wav_dir, device, level, rigctld, data_ptt } => {
            send(&message, freq, &slot, &wav_dir, device.as_deref(), level, rigctld.as_deref(), data_ptt);
        }
        Cmd::Rig { rigctld, freq, mode } => rig(&rigctld, freq, mode.as_deref()),
        Cmd::UpdateCty => update_cty(),
        Cmd::Listen { rx } => listen(&rx, ListenOpts::default()),
        Cmd::Server {
            config: _, rx, web, call, grid, cty, tx_device, tx_wav, rigctld, data_ptt, tx_level, hold_tx,
            no_psk, psk_minutes, psk_send,
        } => {
            let my_grid = grid.clone();
            let tx = TxOpts { call, grid, device: tx_device, wav: tx_wav, rigctld, data_ptt, level: tx_level, hold_tx };
            let psk = PskOpts { query: !no_psk, minutes: psk_minutes, send: psk_send };
            listen(&rx, ListenOpts { web: Some(web), tx, grid: my_grid, cty, psk });
        }
        Cmd::Tones { message } => {
            let mut ctx = Context::new();
            let p = pack77(&message.to_uppercase(), &mut ctx);
            let t: String = tones_from_bits(&p.bits).iter().map(|x| x.to_string()).collect();
            println!("{t}");
        }
        Cmd::Decode { files, freq_min, freq_max, rx_freq, depth, mycall, hiscall, ap, grid, a8, rescue, rescue_min_sync, contest } => {
            let mut dec = Decoder::new();
            dec.set_calls(&mycall, &hiscall);
            let params = Params {
                freq_min,
                freq_max,
                rx_freq,
                tx_freq: rx_freq,
                depth: depth,
                contest_mode: contest,
                use_ap: ap,
                dx_grid: grid,
                try_a8: a8,
                rescue,
                rescue_min_sync,
                ..Params::default()
            };
            for f in &files {
                let mut params = params.clone();
                params.sequence = slot_parity(f);
                let params = &params;
                let samples = match wav::read_wav(f) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("{f}: {e}");
                        continue;
                    }
                };
                for d in dec.decode(&samples, params) {
                    let ap = match d.ap_type {
                        0 => String::new(),
                        9 => "r".to_string(),
                        t => format!("a{t}"),
                    };
                    println!("{:>4} {:>5.1} {:>5.0} ~  {:<22} {}", d.snr, d.dt, d.freq, d.message, ap);
                }
                if files.len() > 1 {
                    println!("--- end of {f}");
                }
            }
        }
    }
}

/// What `server` adds to `listen`: the web UI, the station and PSKReporter. The default is
/// none of it, for `listen`.
#[derive(Default)]
struct ListenOpts {
    web: Option<String>,
    tx: TxOpts,
    grid: String,
    cty: Option<String>,
    psk: PskOpts,
}

/// `server`'s PSKReporter options.
#[derive(Default)]
struct PskOpts {
    query: bool,
    minutes: u32,
    send: bool,
}

/// The decode enricher for the web UI: your grid, and the newest cty.dat available.
fn make_enricher(grid: &str, cty: Option<&str>) -> rustyft8_server::enrich::Enricher {
    use rustyft8_server::enrich::{cty::default_path, Cty, Enricher};
    let cty = match cty {
        Some(p) => match std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|t| Cty::parse(&t)) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("--cty {p}: {e}");
                std::process::exit(2);
            }
        },
        None => Cty::best(default_path().as_deref()),
    };
    eprintln!(
        "countries: cty.dat {} ({} entities){}",
        cty.version.as_deref().unwrap_or("?"),
        cty.entities(),
        if grid.is_empty() { "; no --grid, so no distances" } else { "" }
    );
    Enricher::new((!grid.is_empty()).then_some(grid), Some(cty))
}

/// `server`'s station options: identity (from the command line, else saved by the UI) and the
/// transmitter, if any.
#[derive(Default)]
struct TxOpts {
    call: Option<String>,
    grid: String,
    device: Option<String>,
    wav: Option<String>,
    rigctld: Option<String>,
    data_ptt: bool,
    level: Option<f32>,
    hold_tx: bool,
}

/// Set by Ctrl-C. The first one stops `listen`/`server`/`send` cleanly - halting any transmission and
/// unkeying the radio - and a second exits at once.
static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn stop_on_ctrl_c() {
    use std::sync::atomic::Ordering;
    let _ = ctrlc::set_handler(|| {
        if STOP.swap(true, Ordering::SeqCst) {
            std::process::exit(130);
        }
        eprintln!("\nstopping (Ctrl-C again to force)");
    });
}

fn stopping() -> bool {
    STOP.load(std::sync::atomic::Ordering::SeqCst)
}

/// Build the station that the web UI's transmit commands drive, and the scheduler and runner
/// that transmit for it.
/// The station the web UI drives: always present with `--web`, so the UI can set a callsign and
/// grid; transmitting also needs a transmitter (`--tx-device` or `--tx-wav`).
///
/// Identity: `--call`/`--grid` when given, else what the UI last saved (~/.rustyft8/station.json).
/// `fixed_dial` is the frequency a network receiver was tuned to (Hz), reported read-only
/// when there is no rig control.
///
/// `clock` is corrected UTC from the decoder's clock tracker: the QSO engine and the
/// transmitter keep time by it, so we transmit in the same slots we decode in, whatever the
/// system clock says.
///
/// With an Icom radio (`--source icom`), transmit audio, PTT and rig control go to it as well,
/// unless `--tx-device`/`--tx-wav` or `--rigctld` say otherwise.
fn start_station(
    t: TxOpts,
    server: &rustyft8_server::web::WebServer,
    fixed_dial: Option<f64>,
    clock: &rustyft8::clock::SharedOffset,
    icom: Option<&rustyft8_server::icom::Icom>,
) -> rustyft8_server::station::Station {
    use rustyft8_server::audio::{soundcard::SoundCardSink, AudioSink, WavSink};
    use rustyft8_server::qso::QsoConfig;
    use rustyft8_server::rig::PttMode;
    use rustyft8_server::station::{load_identity, Station};
    use rustyft8_server::tx::{Ptt, TxConfig, TxRunner, TxScheduler, Vox};

    let die = |m: String| -> ! {
        eprintln!("{m}");
        std::process::exit(2);
    };
    let sink: Option<Box<dyn AudioSink>> = match (&t.device, &t.wav) {
        (Some(_), Some(_)) => die("give --tx-device or --tx-wav, not both".into()),
        (Some(d), None) => Some(Box::new(
            SoundCardSink::open(if d == "default" { None } else { Some(d) })
                .unwrap_or_else(|e| die(format!("{e}\nTry `rustyft8 devices`."))),
        )),
        (None, Some(dir)) => Some(Box::new(WavSink::new(dir, 15.0).unwrap_or_else(|e| die(e.to_string())))),
        (None, None) => icom.map(|r| Box::new(r.audio_sink()) as Box<dyn AudioSink>),
    };
    // The radio holds network audio a moment before sending it: start that much early.
    let tx_latency = match (&t.device, &t.wav, icom) {
        (None, None, Some(r)) => r.tx_latency().as_secs_f64(),
        _ => 0.0,
    };
    if t.level.is_some_and(|l| !(0.0..=1.0).contains(&l)) {
        die("--tx-level must be between 0 and 1".into());
    }
    if t.data_ptt && t.rigctld.is_none() {
        die("--data-ptt needs --rigctld".into());
    }

    let saved_file = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".rustyft8").join("station.json"));
    let saved = saved_file.as_deref().and_then(load_identity);
    let call = t.call.clone().or_else(|| saved.as_ref().map(|s| s.0.clone())).unwrap_or_default();
    let grid = if t.grid.is_empty() { saved.map(|s| s.1).unwrap_or_default() } else { t.grid.clone() };
    let cfg = QsoConfig { my_call: call, my_grid: grid, hold_tx_freq: t.hold_tx, ..QsoConfig::default() };
    let w = server.clone();
    let station = Station::new(cfg, move |ev| w.station_event(&ev), clock.clock()).unwrap_or_else(|e| die(e));
    if let Some(f) = &saved_file {
        station.save_identity_to(f);
    }
    eprintln!(
        "station: {} {}{}",
        if station.my_call().is_empty() { "(no callsign yet: set one in the web UI)".to_string() } else { station.my_call() },
        station.my_grid(),
        if sink.is_none() { "; no transmitter (--tx-device, --tx-wav or --source icom to transmit)" } else { "" }
    );
    // Rig control (dial, the radio's tuner): its own rigctld connection, so PTT keeps the
    // other; the dial is polled so the radio's knob shows up. Without it, a network
    // receiver's frequency, read-only.
    match (&t.rigctld, icom) {
        (Some(addr), _) => station.attach_rig(Box::new(open_rigctld(addr)), std::time::Duration::from_secs(1)),
        (None, Some(r)) => station.attach_rig(Box::new(r.rig()), std::time::Duration::from_secs(1)),
        (None, None) => {
            if let Some(hz) = fixed_dial {
                station.set_fixed_dial(hz);
            }
        }
    }
    // The drive level per band, remembered from the web UI (after the dial is known, so the
    // band is); --tx-level overrides it for now.
    if let Some(home) = std::env::var_os("HOME") {
        station.use_drive_file(std::path::PathBuf::from(home).join(".rustyft8").join("drive.json"), t.level);
    } else if let Some(l) = t.level {
        let _ = station.set_tx_level(l);
    }
    // Auto drive waits, after each change of level, for the radio's buffered audio to go out
    // and its meters to follow.
    station.set_auto_drive_settle(std::time::Duration::from_secs_f64(0.35 + tx_latency));
    server.attach_station(station.clone());
    if let Some(sink) = sink {
        let ptt: Box<dyn Ptt> = match (&t.rigctld, icom) {
            (Some(addr), _) => Box::new(open_rigctld(addr).with_ptt_mode(if t.data_ptt { PttMode::Data } else { PttMode::Mic })),
            (None, Some(r)) => Box::new(r.rig()),
            (None, None) => Box::new(Vox),
        };
        eprintln!("transmit: {}; PTT: {}", sink.describe(), ptt.describe());
        let defaults = TxConfig::default();
        let cfg = TxConfig { level: station.tx_level(), audio_offset: defaults.audio_offset - tx_latency, ..defaults };
        let sched = TxScheduler::new(cfg, station.source(), sink, ptt);
        station.attach_runner(TxRunner::spawn(sched, clock.clock()));
    }
    station
}

/// Replays a WAV file at real time, forever, stamped with the current system time: a stand-in
/// for a radio when trying out the web UI.
struct LiveFile {
    samples: Vec<f32>,
    pos: usize,
    name: String,
    started: std::time::Instant,
    start_time: f64,
    sent: usize,
}

impl LiveFile {
    fn open(path: &str) -> Result<Self, String> {
        let samples = wav::read_wav(path)?;
        if samples.is_empty() {
            return Err(format!("{path}: no audio"));
        }
        // Recordings start on a slot boundary, so start playing on one too: the decoder and the
        // waterfall's slot lines then line up with the signals.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
        let start_time = (now / 15.0).ceil() * 15.0;
        eprintln!("replay starts at the next slot boundary, in {:.1} s", start_time - now);
        std::thread::sleep(std::time::Duration::from_secs_f64(start_time - now));
        Ok(LiveFile { samples, pos: 0, name: path.into(), started: std::time::Instant::now(), start_time, sent: 0 })
    }
}

impl AudioSource for LiveFile {
    fn next_chunk(&mut self) -> Result<Option<rustyft8_server::audio::AudioChunk>, rustyft8_server::audio::AudioError> {
        const CHUNK: usize = 1200; // 100 ms
        let due = std::time::Duration::from_secs_f64((self.sent + CHUNK) as f64 / 12_000.0);
        if let Some(wait) = due.checked_sub(self.started.elapsed()) {
            std::thread::sleep(wait);
        }
        let mut out = Vec::with_capacity(CHUNK);
        while out.len() < CHUNK {
            let take = (CHUNK - out.len()).min(self.samples.len() - self.pos);
            out.extend_from_slice(&self.samples[self.pos..self.pos + take]);
            self.pos = (self.pos + take) % self.samples.len();
        }
        let time = self.start_time + self.sent as f64 / 12_000.0;
        self.sent += CHUNK;
        Ok(Some(rustyft8_server::audio::AudioChunk { samples: out, time }))
    }

    fn describe(&self) -> String {
        format!("file {} (looped, real time)", self.name)
    }
}

/// Fans audio out to the waterfall and the web clients, if `--web` was given.
struct WebTap {
    server: rustyft8_server::web::WebServer,
    waterfall: rustyft8_server::waterfall::Waterfall,
}

impl WebTap {
    fn start(addr: Option<&str>) -> Option<WebTap> {
        let addr = addr?;
        let server = match rustyft8_server::web::WebServer::start(addr) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("cannot start web server on {addr}: {e}");
                std::process::exit(1);
            }
        };
        eprintln!("web UI: http://{}/", server.local_addr());
        let waterfall = rustyft8_server::waterfall::Waterfall::new(Default::default());
        Some(WebTap { server, waterfall })
    }

    fn push(&mut self, samples: &[f32], time: f64) {
        for row in self.waterfall.push(samples, time) {
            self.server.send_row(&row);
        }
    }

}

fn web_stage(stage: &Stage) -> rustyft8_server::web::DecodeStage {
    use rustyft8_server::web::DecodeStage;
    match stage {
        Stage::Early => DecodeStage::Early,
        Stage::Final => DecodeStage::Final,
        Stage::Rescue => DecodeStage::Rescue,
    }
}

/// Open the requested audio source and decode from it until interrupted: `listen`, and with
/// the web UI and station in `opts`, `server`.
fn listen(rx: &RxArgs, opts: ListenOpts) {
    let RxArgs { source, file, host, port, icom_user, icom_password, freq, device, channel, ft4, depth, clock, seconds } = rx;
    let port = port.unwrap_or(if source == "icom" { 50001 } else { 8073 });
    let (source, host, freq, device, channel, ft4, depth, clock, seconds) =
        (source.as_str(), host.as_str(), *freq, device.as_deref(), channel.as_str(), *ft4, *depth, clock.as_str(), *seconds);
    // An Icom radio is the audio source and, for `server`, the transmitter and rig too.
    let mut icom: Option<rustyft8_server::icom::Icom> = None;
    use rustyft8_server::audio::{
        kiwisdr::{KiwiConfig, KiwiSource},
        openwebrx::{OpenWebRxConfig, OpenWebRxSource},
        soundcard::{Channel, SoundCardSource},
    };

    let need_host = |what: &str| {
        if host.is_empty() {
            eprintln!("--source {what} needs --host");
            std::process::exit(2);
        }
    };
    let mut src: Box<dyn AudioSource> = match source {
        "soundcard" => {
            let ch = match channel {
                "left" => Channel::Left,
                "right" => Channel::Right,
                "mono" => Channel::Mono,
                other => {
                    eprintln!("--channel must be left, right or mono (got {other})");
                    std::process::exit(2);
                }
            };
            match SoundCardSource::open(device, ch, 100) {
                Ok(s) => Box::new(s),
                Err(e) => {
                    eprintln!("{e}\nTry `rustyft8 devices` to see what is available.");
                    std::process::exit(1);
                }
            }
        }
        "openwebrx" => {
            need_host("openwebrx");
            match OpenWebRxSource::connect(OpenWebRxConfig {
                host: host.into(),
                port,
                freq_khz: freq,
                ..Default::default()
            }) {
                Ok(s) => Box::new(s),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        "kiwisdr" => {
            need_host("kiwisdr");
            match KiwiSource::connect(KiwiConfig {
                host: host.into(),
                port,
                freq_khz: freq,
                ..Default::default()
            }) {
                Ok(s) => Box::new(s),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        "icom" => {
            need_host("icom");
            if icom_user.is_empty() {
                eprintln!("--source icom needs --icom-user and --icom-password (the radio's network user)");
                std::process::exit(2);
            }
            let mut cfg = rustyft8_server::icom::IcomConfig::new(host, icom_user.as_str(), icom_password.as_str());
            cfg.port = port;
            let radio = rustyft8_server::icom::Icom::connect(&cfg).unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1);
            });
            let src = radio.audio_source().expect("a new connection has its audio");
            icom = Some(radio);
            Box::new(src)
        }
        "file" => {
            let Some(path) = file else {
                eprintln!("--source file needs --file");
                std::process::exit(2);
            };
            match LiveFile::open(path) {
                Ok(s) => Box::new(s),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        other => {
            eprintln!("--source must be soundcard, icom, openwebrx, kiwisdr or file (got {other})");
            std::process::exit(2);
        }
    };

    // The decoder keeps the clock correction (--clock); the QSO engine, the transmitter and the
    // waterfall all read time from it, never from the system clock directly. FT4 has no
    // streaming decoder yet, so there the correction stays 0.
    let mut sd = StreamDecoder::new(Params { depth, ..Params::default() });
    sd.set_clock_mode(match clock {
        "decodes" => ClockMode::Decodes,
        "audio" => ClockMode::Audio,
        "system" => ClockMode::System,
        other => {
            eprintln!("--clock must be system, decodes or audio (got {other})");
            std::process::exit(2);
        }
    });
    let utc = sd.shared_offset();

    eprintln!("listening: {}", src.describe());
    eprintln!("mode: {}  depth: {}  clock: {}", if ft4 { "FT4" } else { "FT8" }, depth, clock);
    let web = WebTap::start(opts.web.as_deref());
    stop_on_ctrl_c();
    let has_tx = opts.tx.device.is_some() || opts.tx.wav.is_some() || icom.is_some();
    // Only `server` has a web UI, and with it the station; `listen` just prints decodes.
    let station = match &web {
        None => None,
        Some(_) if ft4 && has_tx => {
            eprintln!("transmitting is FT8 only for now");
            std::process::exit(2);
        }
        Some(w) => {
            let fixed_dial = matches!(source, "openwebrx" | "kiwisdr").then_some(freq * 1000.0);
            Some(start_station(opts.tx, &w.server, fixed_dial, &utc, icom.as_ref()))
        }
    };
    // PSKReporter: who heard us (every 5 minutes, once a callsign is set), and - only when
    // asked for - uploading what we hear.
    let _psk_monitor = match (&station, &web) {
        (Some(st), Some(w)) if opts.psk.query => {
            let (st, server) = (st.clone(), w.server.clone());
            eprintln!("PSKReporter: asking who heard us every 5 minutes, last {} min", opts.psk.minutes);
            Some(rustyft8_server::pskreporter::Monitor::start(
                opts.psk.minutes,
                move || Some(st.my_call()).filter(|c| !c.is_empty()),
                move |report| server.send_heardby(report),
            ))
        }
        _ => None,
    };
    let mut uploader = match &station {
        Some(_) if opts.psk.send => {
            use rustyft8_server::pskreporter::uploader::{Uploader, HOST, PORT, SEND_INTERVAL};
            match Uploader::start((HOST, PORT), &format!("RustyFT8 {}", env!("CARGO_PKG_VERSION")), std::time::Duration::from_secs(SEND_INTERVAL)) {
                Ok(u) => {
                    eprintln!("PSKReporter: sending the stations we decode (--psk-send)");
                    Some(u)
                }
                Err(e) => {
                    eprintln!("PSKReporter: cannot send ({e}); carrying on without");
                    None
                }
            }
        }
        _ => None,
    };
    eprintln!("{:>4} {:>5} {:>5}    message", "SNR", "DT", "Hz");

    if ft4 {
        let enricher = web.as_ref().map(|_| make_enricher(&opts.grid, opts.cty.as_deref()));
        run_listen(src.as_mut(), seconds, web, utc, ft4_decoder(depth, enricher));
        return;
    }

    let st = station.clone();
    let mut enricher = web.as_ref().map(|_| {
        make_enricher(station.as_ref().map(|s| s.my_grid()).as_deref().unwrap_or(&opts.grid), opts.cty.as_deref())
    });
    run_listen(src.as_mut(), seconds, web, utc, move |c, server| {
        if let Some(st) = &st {
            // The QSO steers the decoder as in WSJT-X: own and DX calls for a-priori decoding,
            // candidates near RX tried first, AP limited to near RX/TX.
            let (decoder, params) = sd.decoder_and_params_mut();
            st.apply_to_decoder(decoder, params);
        } else if let Some(server) = server {
            // The RX/TX frequencies set on the phone steer the decoder as in WSJT-X:
            // candidates near RX are tried first and AP is limited to near RX/TX.
            let f = server.freqs();
            let p = sd.params_mut();
            p.rx_freq = f.rx as f32;
            p.tx_freq = f.tx as f32;
        }
        for ev in sd.push(&c.samples, c.time) {
            for d in &ev.decodes {
                let tag = match d.ap_type {
                    0 => "",
                    9 => " r",
                    _ => " a",
                };
                println!("{:>4} {:>5.1} {:>5.0} ~  {}{}", d.snr, d.dt, d.freq, d.message, tag);
            }
            // Distances follow your grid, which the web UI can change.
            if let (Some(e), Some(st)) = (enricher.as_mut(), &st) {
                e.set_my_grid(Some(&st.my_grid()));
            }
            if let Some(server) = server {
                let list: Vec<_> = ev
                    .decodes
                    .iter()
                    .map(|d| WebDecode {
                        snr: d.snr,
                        dt: d.dt,
                        freq: d.freq,
                        message: d.message.clone(),
                        ap: d.ap_type.clamp(0, 255) as u8,
                        info: enricher.as_mut().and_then(|e| e.enrich(&d.message)),
                    })
                    .collect();
                server.send_decodes("FT8", ev.slot_start, web_stage(&ev.stage), &list);
                // PSKReporter (with --psk-send): each sender heard, at its RF frequency, so only
                // when the dial is known; the grid only when the message carried one.
                if let (Some(u), Some(st)) = (uploader.as_mut(), &st) {
                    let state = st.state();
                    u.set_local_station(&state.qso.my_call, &state.qso.my_grid);
                    if let (Some(dial), false) = (state.dial, state.qso.my_grid.is_empty()) {
                        for d in &list {
                            let Some(info) = &d.info else { continue };
                            u.add_spot(rustyft8_server::pskreporter::Spot {
                                callsign: info.call.clone(),
                                locator: if info.grid_in_msg { info.grid.clone().unwrap_or_default() } else { String::new() },
                                snr: d.snr,
                                frequency: dial + d.freq.max(0.0).round() as u64,
                                mode: "FT8".into(),
                                time: ev.slot_start as u32,
                            });
                        }
                    }
                }
            }
            if let Some(st) = &st {
                let rx: Vec<_> = ev.decodes.iter().map(|d| rustyft8_server::qso::Rx::from_decoded(d, ev.slot_start)).collect();
                if !rx.is_empty() {
                    st.on_decodes(&rx);
                }
            }
        }
        for a in sd.take_adjustments() {
            eprintln!(
                "clock {:?}: {:+.2}s -> {:+.2}s (confidence {:.2})",
                a.source, a.old_offset, a.new_offset, a.confidence
            );
        }
    });
    if let Some(st) = station {
        // Never leave the radio keyed on the way out.
        st.halt();
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

use rustyft8_server::audio::AudioChunk;
use rustyft8_server::web::{DecodeStage, WebDecode, WebServer};

/// Read audio until the source ends (or `seconds` pass), feeding the waterfall as each chunk
/// arrives and handing the chunk to `decode` on a thread of its own. The waterfall's rows are
/// stamped in corrected UTC (`utc`), so its slot lines match the decoder's slots.
///
/// The split matters for the web UI: a decoder pass holds its thread for up to a second at
/// each slot mark, and on one thread the waterfall stalled for that long and then burst.
fn run_listen<F>(src: &mut dyn AudioSource, seconds: u64, mut web: Option<WebTap>, utc: rustyft8::clock::SharedOffset, mut decode: F)
where
    F: FnMut(AudioChunk, Option<&WebServer>) + Send + 'static,
{
    let server = web.as_ref().map(|w| w.server.clone());
    let (tx, rx) = std::sync::mpsc::channel::<AudioChunk>();
    let worker = std::thread::Builder::new()
        .name("decoder".into())
        .spawn(move || {
            for chunk in rx {
                decode(chunk, server.as_ref());
            }
        })
        .expect("spawn decoder thread");

    let start = std::time::Instant::now();
    loop {
        if (seconds > 0 && start.elapsed().as_secs() >= seconds) || stopping() {
            break;
        }
        match src.next_chunk() {
            Ok(Some(c)) if c.samples.is_empty() => {}
            Ok(Some(c)) => {
                if let Some(w) = web.as_mut() {
                    w.push(&c.samples, utc.system_to_utc(c.time));
                }
                if tx.send(c).is_err() {
                    break; // the decoder thread died; its panic is reported below
                }
            }
            Ok(None) => {
                eprintln!("source ended");
                break;
            }
            Err(e) => {
                eprintln!("audio error: {e}");
                break;
            }
        }
    }
    drop(tx); // let the decoder finish what it has, then stop
    if worker.join().is_err() {
        eprintln!("the decoder thread panicked");
    }
}

/// FT4 has no streaming decoder yet, so buffer whole slots and decode them.
fn ft4_decoder(
    depth: i32,
    mut enricher: Option<rustyft8_server::enrich::Enricher>,
) -> impl FnMut(AudioChunk, Option<&WebServer>) + Send + 'static {
    use rustyft8::ft4::decode::{Decoder as Ft4Decoder, Params as Ft4Params};
    const SLOT: usize = 21 * 3456; // what WSJT-X buffers for one FT4 slot

    let mut dec = Ft4Decoder::new();
    let params = Ft4Params { depth, ..Ft4Params::default() };
    let mut buf: Vec<f32> = Vec::with_capacity(SLOT);
    let mut buf_time = 0.0; // system time of buf[0]
    move |c, server| {
        if buf.is_empty() {
            buf_time = c.time;
        }
        buf.extend(c.samples);
        // FT4 slots start every 7.5 s; decode whenever a slot's worth has arrived.
        while buf.len() >= SLOT {
            let slot: Vec<f32> = buf.drain(..SLOT).collect();
            let found = dec.decode(&slot, &params);
            for d in &found {
                println!("{:>4} {:>5.1} {:>5.0} ~  {}", d.snr, d.dt, d.freq, d.message);
            }
            if let Some(server) = server {
                let list: Vec<_> = found
                    .into_iter()
                    .map(|d| {
                        let info = enricher.as_mut().and_then(|e| e.enrich(&d.message));
                        WebDecode { snr: d.snr, dt: d.dt, freq: d.freq, message: d.message, ap: 0, info }
                    })
                    .collect();
                // Not slot-aligned yet, so this is when the buffer began.
                server.send_decodes("FT4", buf_time, DecodeStage::Final, &list);
            }
            buf_time += SLOT as f64 / 12_000.0;
        }
    }
}

/// `host` or `host:port`, with rigctld's default port when none is given.
fn rigctld_addr(s: &str) -> String {
    if s.contains(':') {
        s.to_string()
    } else {
        format!("{s}:{}", rustyft8_server::rig::rigctld::DEFAULT_PORT)
    }
}

fn open_rigctld(addr: &str) -> rustyft8_server::rig::Rigctld {
    let addr = rigctld_addr(addr);
    match rustyft8_server::rig::Rigctld::connect(&addr, std::time::Duration::from_secs(3)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}\nIs rigctld running? e.g. `rigctld -m <model> -r <serial port>`; `rigctl -l` lists models.");
            std::process::exit(1);
        }
    }
}

/// Show (and optionally set) the radio's frequency and mode through rigctld.
fn rig(addr: &str, freq: Option<f64>, mode: Option<&str>) {
    let mut r = open_rigctld(addr);
    let fail = |e: rustyft8_server::rig::RigError| -> ! {
        eprintln!("{e}");
        std::process::exit(1);
    };
    if let Some(khz) = freq {
        r.set_freq(khz * 1000.0).unwrap_or_else(|e| fail(e));
    }
    if let Some(m) = mode {
        r.set_mode(m, 0).unwrap_or_else(|e| fail(e));
    }
    println!("rigctld:   {}", r.addr());
    println!("frequency: {:.3} kHz", r.freq().unwrap_or_else(|e| fail(e)) / 1000.0);
    match r.mode() {
        Ok((m, pb)) => println!("mode:      {m} (passband {pb} Hz)"),
        Err(e) => println!("mode:      unknown ({e})"),
    }
    println!("PTT:       {}", if r.ptt().unwrap_or_else(|e| fail(e)) { "transmitting" } else { "receiving" });
}

/// Transmit one message in the next suitable slot.
#[allow(clippy::too_many_arguments)]
fn send(
    message: &str,
    freq: f32,
    slot: &str,
    wav_dir: &str,
    device: Option<&str>,
    level: f32,
    rigctld: Option<&str>,
    data_ptt: bool,
) {
    use rustyft8_server::audio::{soundcard::SoundCardSink, AudioSink, WavSink};
    use rustyft8_server::rig::PttMode;
    use rustyft8_server::tx::{ft8_waveform, system_time, Ptt, TxConfig, TxEvent, TxRequest, TxRunner, TxScheduler, Vox};

    // Refuse a bad message or frequency before waiting for a slot.
    if let Err(e) = ft8_waveform(message, freq) {
        eprintln!("{e}");
        std::process::exit(2);
    }
    let parity = match slot {
        "even" => Some(0),
        "odd" => Some(1),
        "next" => None,
        other => {
            eprintln!("--slot must be even, odd or next (got {other})");
            std::process::exit(2);
        }
    };
    if !(0.0..=1.0).contains(&level) {
        eprintln!("--level must be between 0 and 1");
        std::process::exit(2);
    }
    let sink: Box<dyn AudioSink> = match device {
        Some(name) => match SoundCardSink::open(if name == "default" { None } else { Some(name) }) {
            Ok(s) => {
                eprintln!("transmitting through {}", s.describe());
                Box::new(s)
            }
            Err(e) => {
                eprintln!("{e}\nTry `rustyft8 devices` to see what is available.");
                std::process::exit(1);
            }
        },
        None => match WavSink::new(wav_dir, 15.0) {
            Ok(s) => Box::new(s),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        },
    };

    let request = TxRequest { message: message.to_uppercase(), freq };
    let mut sent = false;
    let source = move |slot_start: f64| {
        let ok = parity.is_none_or(|p| ((slot_start / 15.0).floor() as i64 & 1) == p);
        (!sent && ok).then(|| {
            sent = true;
            request.clone()
        })
    };
    let ptt: Box<dyn Ptt> = match rigctld {
        Some(addr) => {
            let mode = if data_ptt { PttMode::Data } else { PttMode::Mic };
            Box::new(open_rigctld(addr).with_ptt_mode(mode))
        }
        None if data_ptt => {
            eprintln!("--data-ptt needs --rigctld");
            std::process::exit(2);
        }
        None => Box::new(Vox),
    };
    eprintln!("PTT: {}", ptt.describe());
    let cfg = TxConfig { level, ..TxConfig::default() };
    let runner = TxRunner::spawn(TxScheduler::new(cfg, Box::new(source), sink, ptt), system_time);

    let utc = |t: f64| rustyft8_server::audio::sink::utc_stamp(t)[7..].to_string();
    match slot {
        "next" => eprintln!("waiting for the next slot ..."),
        _ => eprintln!("waiting for the next {slot} slot ..."),
    }
    stop_on_ctrl_c();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(40);
    loop {
        if stopping() {
            runner.halt(); // dropping the runner on return also unkeys
            let _ = runner.next_event(std::time::Duration::from_secs(1));
            eprintln!("halted");
            return;
        }
        let ev = runner.next_event(std::time::Duration::from_millis(100));
        if ev.is_none() && std::time::Instant::now() < deadline {
            continue;
        }
        match ev {
            Some(TxEvent::Keyed { slot_start, message, freq }) => {
                eprintln!("{}  keyed: {message:?} at {freq} Hz", utc(slot_start))
            }
            Some(TxEvent::Started { late, .. }) if late > 0.0 => eprintln!("        audio started {late:.2} s late"),
            Some(TxEvent::Started { .. }) => eprintln!("        audio started"),
            Some(TxEvent::Finished { slot_start }) => {
                eprintln!("        done, unkeyed");
                if device.is_none() {
                    let file = std::path::Path::new(wav_dir).join(format!("{}.wav", rustyft8_server::audio::sink::utc_stamp(slot_start)));
                    println!("{}", file.display());
                }
                return;
            }
            Some(TxEvent::Halted { .. }) => return,
            Some(TxEvent::ToneStarted { .. } | TxEvent::ToneStopped { .. }) => {} // `send` sends no tone
            Some(TxEvent::Failed { error, .. }) => {
                eprintln!("failed: {error}");
                std::process::exit(1);
            }
            None => {
                eprintln!("no transmission within 40 s; giving up");
                std::process::exit(1);
            }
        }
    }
}

/// Download the latest cty.dat to ~/.rustyft8/cty.dat.
fn update_cty() {
    use rustyft8_server::enrich::{cty, Cty};
    let Some(path) = cty::default_path() else {
        eprintln!("HOME is not set: nowhere to save cty.dat");
        std::process::exit(1);
    };
    eprintln!("downloading {} ...", cty::CTY_URL);
    let text = match cty::download() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let new = Cty::parse(&text).expect("download() checked it parses");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, &text) {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1);
    }
    let built_in = Cty::bundled().version;
    println!("saved cty.dat {} ({} entities) to {}", new.version.as_deref().unwrap_or("?"), new.entities(), path.display());
    println!(
        "built-in copy: {}; the server will use {}",
        built_in.as_deref().unwrap_or("?"),
        if new.version > built_in { "the downloaded one" } else { "the built-in one (it is as new)" }
    );
}
