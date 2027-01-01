// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Decoding, for the server and for `rustyft8 listen`: FT8 through the streaming decoder (which
//! also keeps the clock correction), FT4 a slot at a time. Each decode can be printed, sent to
//! the web UI with what is known about its sender, given to the station's QSO engine, and
//! reported to PSKReporter.

use crate::audio::AudioChunk;
use crate::enrich::Enricher;
use crate::settings::{ClockSource, Settings};
use crate::station::Station;
use crate::web::{DecodeStage, WebDecode, WebServer};
use rustyft8::clock::{ClockMode, SharedOffset};
use rustyft8::ft4::decode::{Decoder as Ft4Decoder, Params as Ft4Params};
use rustyft8::stream::{Stage, StreamDecoder};
use rustyft8::Params;

/// The settings decoding follows. All can change while decoding.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodeConfig {
    pub depth: i32,
    pub clock: ClockSource,
    pub ft4: bool,
    /// Report the stations decoded to PSKReporter (needs a station).
    pub psk_send: bool,
    /// cty.dat to use for countries; empty for the newest available.
    pub cty: String,
}

impl DecodeConfig {
    pub fn from_settings(s: &Settings) -> DecodeConfig {
        DecodeConfig {
            depth: s.decode.depth,
            clock: s.clock.mode,
            ft4: s.decode.ft4,
            psk_send: s.pskreporter.send,
            cty: s.station.cty.clone(),
        }
    }
}

fn clock_mode(c: ClockSource) -> ClockMode {
    match c {
        ClockSource::System => ClockMode::System,
        ClockSource::Decodes => ClockMode::Decodes,
        ClockSource::Audio => ClockMode::Audio,
    }
}

/// FT4 has no streaming decoder yet: whole slots are buffered and decoded.
struct Ft4Slots {
    dec: Ft4Decoder,
    buf: Vec<f32>,
    /// System time of `buf[0]`.
    buf_time: f64,
}

/// What WSJT-X buffers for one FT4 slot.
const FT4_SLOT: usize = 21 * 3456;

/// Decodes audio and hands the results on. Not a thread itself: feed it from one.
pub struct Decoding {
    cfg: DecodeConfig,
    sd: StreamDecoder,
    ft4: Ft4Slots,
    station: Option<Station>,
    web: Option<WebServer>,
    enricher: Option<Enricher>,
    #[cfg(feature = "pskreporter")]
    uploader: Option<crate::pskreporter::Uploader>,
    print: bool,
}

impl Decoding {
    /// Decoding per `cfg`, for the web UI `web` when there is one (the server), printing each
    /// decode to stdout when `print`. Also returns the clock correction the decoder keeps:
    /// everything that must agree with it on where the slots are (the station and the
    /// transmitter above all) reads its time from that. The station, made with that clock, is
    /// given with [`set_station`](Self::set_station).
    pub fn new(cfg: DecodeConfig, web: Option<WebServer>, print: bool) -> (Decoding, SharedOffset) {
        let mut sd = StreamDecoder::new(Params { depth: cfg.depth, ..Params::default() });
        sd.set_clock_mode(clock_mode(cfg.clock));
        let utc = sd.shared_offset();
        let ft4 = Ft4Slots { dec: Ft4Decoder::new(), buf: Vec::with_capacity(FT4_SLOT), buf_time: 0.0 };
        let d = Decoding {
            cfg: cfg.clone(),
            sd,
            ft4,
            station: None,
            web,
            enricher: None,
            #[cfg(feature = "pskreporter")]
            uploader: None,
            print,
        };
        // The enricher and PSKReporter come with the station (set_station).
        (d, utc)
    }

    /// The station the decodes go to (its QSO engine, and the grid that distances are from).
    pub fn set_station(&mut self, station: Station) {
        self.station = Some(station);
        self.enricher = self.make_enricher();
        #[cfg(feature = "pskreporter")]
        self.set_uploader();
    }

    /// Follow new settings.
    pub fn configure(&mut self, cfg: DecodeConfig) {
        let old = std::mem::replace(&mut self.cfg, cfg.clone());
        if old.depth != cfg.depth {
            self.sd.params_mut().depth = cfg.depth;
        }
        if old.clock != cfg.clock {
            self.sd.set_clock_mode(clock_mode(cfg.clock));
        }
        if old.ft4 != cfg.ft4 {
            self.restart();
        }
        if old.cty != cfg.cty {
            self.enricher = self.make_enricher();
        }
        #[cfg(feature = "pskreporter")]
        if old.psk_send != cfg.psk_send {
            self.set_uploader();
        }
    }

    /// Start afresh after a break in the audio: what was collected of the slot under way is
    /// dropped.
    pub fn restart(&mut self) {
        self.sd.restart();
        self.ft4.buf.clear();
    }

    /// Decode what `c` completes.
    pub fn push(&mut self, c: AudioChunk) {
        if self.cfg.ft4 {
            self.push_ft4(c);
        } else {
            self.push_ft8(c);
        }
    }

    /// The decoder and cty.dat for the web UI, when there is one.
    fn make_enricher(&self) -> Option<Enricher> {
        use crate::enrich::{cty::default_path, Cty};
        self.web.as_ref()?;
        let cty = match self.cfg.cty.as_str() {
            "" => Cty::best(default_path().as_deref()),
            path => match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| Cty::parse(&t)) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("cty.dat {path}: {e}; using the newest available instead");
                    Cty::best(default_path().as_deref())
                }
            },
        };
        eprintln!("countries: cty.dat {} ({} entities)", cty.version.as_deref().unwrap_or("?"), cty.entities());
        let grid = self.station.as_ref().map(|s| s.my_grid()).unwrap_or_default();
        Some(Enricher::new((!grid.is_empty()).then_some(grid.as_str()), Some(cty)))
    }

    #[cfg(feature = "pskreporter")]
    fn set_uploader(&mut self) {
        use crate::pskreporter::uploader::{Uploader, HOST, PORT, SEND_INTERVAL};
        self.uploader = None;
        if !self.cfg.psk_send || self.station.is_none() {
            return;
        }
        let name = format!("RustyFT8 {}", env!("CARGO_PKG_VERSION"));
        match Uploader::start((HOST, PORT), &name, std::time::Duration::from_secs(SEND_INTERVAL)) {
            Ok(u) => {
                eprintln!("PSKReporter: sending the stations we decode");
                self.uploader = Some(u);
            }
            Err(e) => eprintln!("PSKReporter: cannot send ({e}); carrying on without"),
        }
    }

    fn push_ft8(&mut self, c: AudioChunk) {
        if let Some(st) = &self.station {
            // The QSO steers the decoder as in WSJT-X: own and DX calls for a-priori decoding,
            // candidates near RX tried first, AP limited to near RX/TX.
            let (decoder, params) = self.sd.decoder_and_params_mut();
            st.apply_to_decoder(decoder, params);
        } else if let Some(web) = &self.web {
            let f = web.freqs();
            let p = self.sd.params_mut();
            p.rx_freq = f.rx as f32;
            p.tx_freq = f.tx as f32;
        }
        for ev in self.sd.push(&c.samples, c.time) {
            if self.print {
                for d in &ev.decodes {
                    let tag = match d.ap_type {
                        0 => "",
                        9 => " r",
                        _ => " a",
                    };
                    println!("{:>4} {:>5.1} {:>5.0} ~  {}{}", d.snr, d.dt, d.freq, d.message, tag);
                }
            }
            // Distances follow your grid, which the web UI can change.
            if let (Some(e), Some(st)) = (self.enricher.as_mut(), &self.station) {
                e.set_my_grid(Some(&st.my_grid()));
            }
            if let Some(web) = &self.web {
                let list: Vec<_> = ev
                    .decodes
                    .iter()
                    .map(|d| WebDecode {
                        snr: d.snr,
                        dt: d.dt,
                        freq: d.freq,
                        message: d.message.clone(),
                        ap: d.ap_type.clamp(0, 255) as u8,
                        info: self.enricher.as_mut().and_then(|e| e.enrich(&d.message)),
                    })
                    .collect();
                let stage = match ev.stage {
                    Stage::Early => DecodeStage::Early,
                    Stage::Final => DecodeStage::Final,
                    Stage::Rescue => DecodeStage::Rescue,
                };
                web.send_decodes("FT8", ev.slot_start, stage, &list);
                #[cfg(feature = "pskreporter")]
                self.report(&list, ev.slot_start);
            }
            if let Some(st) = &self.station {
                let rx: Vec<_> = ev.decodes.iter().map(|d| crate::qso::Rx::from_decoded(d, ev.slot_start)).collect();
                if !rx.is_empty() {
                    st.on_decodes(&rx);
                }
            }
        }
        for a in self.sd.take_adjustments() {
            eprintln!("clock {:?}: {:+.2}s -> {:+.2}s (confidence {:.2})", a.source, a.old_offset, a.new_offset, a.confidence);
        }
    }

    /// PSKReporter, when asked to: each sender heard, at its RF frequency, so only when the
    /// dial is known; the grid only when the message carried one.
    #[cfg(feature = "pskreporter")]
    fn report(&mut self, list: &[WebDecode], slot_start: f64) {
        let (Some(u), Some(st)) = (self.uploader.as_mut(), &self.station) else { return };
        let state = st.state();
        u.set_local_station(&state.qso.my_call, &state.qso.my_grid);
        let (Some(dial), false) = (state.dial, state.qso.my_grid.is_empty()) else { return };
        for d in list {
            let Some(info) = &d.info else { continue };
            u.add_spot(crate::pskreporter::Spot {
                callsign: info.call.clone(),
                locator: if info.grid_in_msg { info.grid.clone().unwrap_or_default() } else { String::new() },
                snr: d.snr,
                frequency: dial + d.freq.max(0.0).round() as u64,
                mode: "FT8".into(),
                time: slot_start as u32,
            });
        }
    }

    fn push_ft4(&mut self, c: AudioChunk) {
        let params = Ft4Params { depth: self.cfg.depth, ..Ft4Params::default() };
        let f = &mut self.ft4;
        if f.buf.is_empty() {
            f.buf_time = c.time;
        }
        f.buf.extend(c.samples);
        // FT4 slots start every 7.5 s; decode whenever a slot's worth has arrived.
        while f.buf.len() >= FT4_SLOT {
            let slot: Vec<f32> = f.buf.drain(..FT4_SLOT).collect();
            let found = f.dec.decode(&slot, &params);
            if self.print {
                for d in &found {
                    println!("{:>4} {:>5.1} {:>5.0} ~  {}", d.snr, d.dt, d.freq, d.message);
                }
            }
            if let Some(web) = &self.web {
                let list: Vec<_> = found
                    .into_iter()
                    .map(|d| {
                        let info = self.enricher.as_mut().and_then(|e| e.enrich(&d.message));
                        WebDecode { snr: d.snr, dt: d.dt, freq: d.freq, message: d.message, ap: 0, info }
                    })
                    .collect();
                // Not slot-aligned yet, so this is when the buffer began.
                web.send_decodes("FT4", f.buf_time, DecodeStage::Final, &list);
            }
            f.buf_time += FT4_SLOT as f64 / 12_000.0;
        }
    }
}
