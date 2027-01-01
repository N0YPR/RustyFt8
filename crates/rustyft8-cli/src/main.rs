// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later

use clap::{Parser, Subcommand};
use rustyft8::{Decoder, Params};
use rustyft8::fec::ldpc::encode_with_crc;
use rustyft8::message::{pack77, unpack77, Context};
use rustyft8::ft8::modulate::{frame_with_signal, tones_from_bits};
use rustyft8::audio::sim::{simulate, SimSignal};
use rustyft8::stream::{SlotEvent, Stage, StreamDecoder};
use rustyft8::clock::{self, ClockMode, GpsConfig, GpsMonitor, GpsSource};
use rustyft8::audio::wav;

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
    /// Decodes from the radio or receiver and serves the waterfall, decodes, QSOs,
    /// transmitting, rig control and PSKReporter to a browser. Open the printed address on a
    /// phone or tablet on the same network.
    ///
    /// Everything is set in the settings file, ~/.rustyft8/server.toml, which is written with
    /// the defaults (and comments on each setting) the first time the server runs.
    Server {
        /// The settings file to use instead of ~/.rustyft8/server.toml
        #[arg(long)]
        config: Option<String>,
    },
    /// Set the password the web UI asks for.
    ///
    /// Asks for it twice, without showing it, and keeps its hash in the settings file. Every
    /// browser logged in before has to log in again. Stop the server first: it keeps its own
    /// copy of the settings. (A running server's password can be changed from the web UI.)
    Password {
        /// The settings file to use instead of ~/.rustyft8/server.toml
        #[arg(long)]
        config: Option<String>,
    },
    /// Print the 79 channel tones of a message.
    Tones { message: String },
}

/// Where the audio comes from and how it is decoded: shared by `listen` and `server`.
#[derive(clap::Args)]
struct RxArgs {
    /// Where the audio comes from: soundcard, icom, openwebrx, kiwisdr, websdr or file. `icom`
    /// is an Icom radio over the network (IC-705, IC-9700, ...); `websdr` a public WebSDR
    #[arg(long, default_value = "soundcard")]
    source: String,
    /// WAV file for `--source file`, replayed in real time and looped
    #[arg(long)]
    file: Option<String>,
    /// Host name or address of the radio or network receiver (icom, openwebrx, kiwisdr,
    /// websdr); for a WebSDR, its page's URL works too
    #[arg(long, default_value = "")]
    host: String,
    /// Its port: 8073 by default, 50001 for icom, 8901 for websdr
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
    let cli = Cli::parse();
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
        Cmd::Listen { rx } => listen(&rx),
        Cmd::Server { config } => server(config),
        Cmd::Password { config } => password(config),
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

/// `rustyft8 server`: read the settings file (writing it with the defaults the first time) and
/// run the station from it until Ctrl-C.
fn server(config: Option<String>) {
    use rustyft8_server::run::{Options, Server};
    use rustyft8_server::settings::SettingsFile;
    let (path, legacy) = settings_path(config);
    let dir = legacy.as_ref().and_then(|p| p.parent()).map(|d| d.to_path_buf());
    let (file, notes) = SettingsFile::open(&path, legacy.as_deref()).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    for n in notes {
        eprintln!("{n}");
    }
    eprintln!("settings: {}", path.display());
    let opts = Options { drive_file: dir.as_ref().map(|d| d.join("drive.json")), print_decodes: true, ..Options::default() };
    let server = Server::start(file, opts).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    eprintln!("web UI: http://{}/", server.web_addr());
    eprintln!("{:>4} {:>5} {:>5}    message", "SNR", "DT", "Hz");
    stop_on_ctrl_c();
    while !stopping() {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    // Never leave the radio keyed on the way out.
    server.stop();
}

/// The settings file: `--config`, else ~/.rustyft8/server.toml; and `station.json`, which a
/// callsign from before the settings file may be in.
fn settings_path(config: Option<String>) -> (std::path::PathBuf, Option<std::path::PathBuf>) {
    let dir = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".rustyft8"));
    let Some(path) = config.map(std::path::PathBuf::from).or_else(|| dir.as_ref().map(|d| d.join("server.toml"))) else {
        eprintln!("no home directory: give the settings file with --config");
        std::process::exit(2);
    };
    (path, dir.map(|d| d.join("station.json")))
}

/// `rustyft8 password`: set the web UI's password in the settings file.
fn password(config: Option<String>) {
    use rustyft8_server::{auth, settings::SettingsFile};
    let (path, legacy) = settings_path(config);
    let (mut file, notes) = SettingsFile::open(&path, legacy.as_deref()).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    for n in notes {
        eprintln!("{n}");
    }
    let ask = |prompt: &str| {
        rpassword::prompt_password(prompt).unwrap_or_else(|e| {
            eprintln!("cannot read the password: {e}");
            std::process::exit(1);
        })
    };
    let pw = ask("New password for the web UI: ");
    if let Err(e) = auth::check_new_password(&pw) {
        eprintln!("{e}");
        std::process::exit(2);
    }
    if ask("Again: ") != pw {
        eprintln!("they differ; nothing changed");
        std::process::exit(2);
    }
    let hash = auth::hash_password(&pw).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    file.update_with(|s| {
        s.web.password = hash;
        s.web.session_secret = auth::new_secret();
    })
    .unwrap_or_else(|e| {
        eprintln!("{}", rustyft8_server::settings::describe(&e));
        std::process::exit(1);
    });
    println!("Password set in {}. Browsers logged in before will be asked for it.", path.display());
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

/// `rustyft8 listen`: decode from a source and print what is heard, until interrupted.
fn listen(rx: &RxArgs) {
    use rustyft8_server::run::{open_source, DecodeConfig, Decoding};
    use rustyft8_server::settings::{Channel, ClockSource, RadioSettings, Settings, Source};
    let RxArgs { source, file, host, port, icom_user, icom_password, freq, device, channel, ft4, depth, clock, seconds } = rx;
    let fail = |m: String| -> ! {
        eprintln!("{m}");
        std::process::exit(2);
    };
    let source = match source.as_str() {
        "soundcard" => Source::Soundcard,
        "icom" => Source::Icom,
        "openwebrx" => Source::Openwebrx,
        "kiwisdr" => Source::Kiwisdr,
        "websdr" => Source::Websdr,
        "file" => Source::File,
        other => fail(format!("--source must be soundcard, icom, openwebrx, kiwisdr, websdr or file (got {other})")),
    };
    let channel = match channel.as_str() {
        "left" => Channel::Left,
        "right" => Channel::Right,
        "mono" => Channel::Mono,
        other => fail(format!("--channel must be left, right or mono (got {other})")),
    };
    let clock = match clock.as_str() {
        "system" => ClockSource::System,
        "decodes" => ClockSource::Decodes,
        "audio" => ClockSource::Audio,
        other => fail(format!("--clock must be system, decodes or audio (got {other})")),
    };
    let radio = RadioSettings {
        source,
        device: device.clone().unwrap_or_default(),
        channel,
        host: host.clone(),
        port: port.unwrap_or(0),
        user: icom_user.clone(),
        password: icom_password.clone(),
        freq: *freq,
        file: file.clone().unwrap_or_default(),
    };
    // The same checks as the server's settings, in the options' words.
    let mut s = Settings { radio, ..Settings::default() };
    s.decode.depth = *depth;
    s.normalise();
    let radio = s.radio.clone();
    if let Err(errs) = s.validate() {
        let word = |f: &str| match f {
            "user" => "--icom-user".to_string(),
            f => format!("--{f}"),
        };
        fail(errs.iter().map(|e| format!("{}: {}", word(e.field), e.message)).collect::<Vec<_>>().join("\n"));
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
    let (mut src, _radio) = open_source(&radio, now).unwrap_or_else(|e| {
        eprintln!("{e}");
        if source == Source::Soundcard {
            eprintln!("Try `rustyft8 devices` to see what is available.");
        }
        std::process::exit(1);
    });
    let cfg = DecodeConfig { depth: *depth, clock, ft4: *ft4, psk_send: false, cty: String::new() };
    let (mut decoding, _utc) = Decoding::new(cfg, None, true);
    eprintln!("listening: {}", src.describe());
    eprintln!("mode: {}  depth: {}  clock: {}", if *ft4 { "FT4" } else { "FT8" }, depth, rx.clock);
    eprintln!("{:>4} {:>5} {:>5}    message", "SNR", "DT", "Hz");
    stop_on_ctrl_c();
    let start = std::time::Instant::now();
    loop {
        if (*seconds > 0 && start.elapsed().as_secs() >= *seconds) || stopping() {
            break;
        }
        match src.next_chunk() {
            Ok(Some(c)) if c.samples.is_empty() => {}
            Ok(Some(c)) => decoding.push(c),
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
