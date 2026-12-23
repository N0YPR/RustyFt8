// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio from an [OpenWebRX+](https://github.com/luarvique/openwebrx) receiver over the network.
//!
//! OpenWebRX is open source (AGPL-3.0) and its protocol is implemented openly by
//! [`openwebrx-js`](https://github.com/boybook/openwebrx-js) (MIT), which this client was
//! written against. Both licences permit reimplementation, unlike PA3FWM's WebSDR.
//!
//! It is a particularly good fit for us: OpenWebRX's default audio output is **mono 16-bit PCM
//! at 12 kHz**, exactly what the decoders want, so no resampling is needed at all.
//!
//! # Protocol, as implemented here
//!
//! * A WebSocket to `ws://host:port/ws/`.
//! * The client sends the text handshake
//!   `SERVER DE CLIENT client=openwebrx-client type=receiver`; the server replies with
//!   `CLIENT DE SERVER ... version=...`.
//! * The client then sends JSON: `{"type":"connectionproperties","params":{"output_rate":12000,
//!   "hd_output_rate":48000}}`, `{"type":"dspcontrol","action":"start"}` and
//!   `{"type":"dspcontrol","params":{...}}` to set modulation and tuning offset.
//! * Binary frames begin with a one-byte opcode: `0x01` FFT, `0x02` audio, `0x03` secondary
//!   FFT, `0x04` HD audio. Audio is either raw little-endian `i16` or IMA ADPCM, depending on
//!   the server's `audio_compression` setting.
//!
//! # Tuning
//!
//! A receiver runs a *profile* covering one band, and tuning is an **offset from the profile's
//! centre frequency**, not an absolute frequency. [`OpenWebRxSource`] reads the centre from the
//! server's config and converts, so callers give an absolute frequency in kHz.
//!
//! The profile is shared by everyone on that receiver, and any of them can switch it to
//! another band. The server then sends a new config; the client re-tunes for the new centre,
//! and if the new profile does not cover the requested frequency it reports an error naming
//! the band the receiver is now on, rather than carrying on with silence.
//!
//! # Being a good guest
//!
//! These are volunteer-run receivers with limited slots. Use one connection at a time and
//! disconnect when finished.

use super::{handshake, AudioChunk, AudioError, AudioSource};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How to tune the receiver.
#[derive(Clone, Debug)]
pub struct OpenWebRxConfig {
    /// Host name or address.
    pub host: String,
    /// Port; OpenWebRX receivers vary, 8073 is common.
    pub port: u16,
    /// Absolute dial frequency in kHz, e.g. `7074.0` for 40 m FT8. The receiver must be running
    /// a profile that covers it.
    pub freq_khz: f64,
    /// Modulation: `usb`, `lsb`, `am`, `nfm`, ... FT8 and FT4 are decoded from USB.
    pub mode: String,
    /// Passband edges in Hz relative to the dial frequency.
    pub low_cut: i32,
    pub high_cut: i32,
    /// Audio handed to the caller per chunk.
    pub chunk_ms: u64,
}

impl Default for OpenWebRxConfig {
    /// 40 m FT8, with the passband FT8 needs.
    fn default() -> Self {
        OpenWebRxConfig {
            host: String::new(),
            port: 8073,
            freq_khz: 7074.0,
            mode: "usb".into(),
            low_cut: 0,
            high_cut: 3000,
            chunk_ms: 100,
        }
    }
}

/// Live audio from an OpenWebRX receiver.
pub struct OpenWebRxSource {
    ws: WebSocket,
    adpcm: AdpcmDecoder,
    compressed: bool,
    pending: Vec<f32>,
    chunk: usize,
    epoch: Option<f64>,
    emitted: u64,
    config: OpenWebRxConfig,
    /// The running profile's centre frequency in Hz, learned from the server's config.
    center_hz: Option<f64>,
    /// The running profile's bandwidth in Hz (its sample rate), when the server says.
    samp_rate: Option<f64>,
    server_version: String,
    /// The centre the current tuning was computed for.
    tuned_for: Option<f64>,
}

impl OpenWebRxSource {
    /// Connect, handshake and tune. Audio begins once the server sends its config, which the
    /// first few [`next_chunk`](AudioSource::next_chunk) calls wait for.
    pub fn connect(config: OpenWebRxConfig) -> Result<Self, AudioError> {
        if config.host.is_empty() {
            return Err(AudioError::Open("no OpenWebRX host given".into()));
        }
        let mut ws = WebSocket::connect(&config.host, config.port, "/ws/")?;

        // Text handshake, then the server replies before anything else is accepted.
        ws.send_text("SERVER DE CLIENT client=rustyft8 type=receiver")?;
        let mut server_version = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while server_version.is_empty() {
            if std::time::Instant::now() > deadline {
                return Err(AudioError::Open("no handshake reply from the server".into()));
            }
            match ws.read_frame()? {
                None => return Err(AudioError::Open("closed during handshake".into())),
                Some(f) if f.is_empty() => continue,
                Some(f) => {
                    let text = String::from_utf8_lossy(&f);
                    if let Some(rest) = text.strip_prefix("CLIENT DE SERVER") {
                        server_version = rest
                            .split_whitespace()
                            .find_map(|w| w.strip_prefix("version="))
                            .unwrap_or("unknown")
                            .to_string();
                    }
                }
            }
        }
        // Ask for 12 kHz audio: exactly what the decoders want.
        ws.send_text(
            r#"{"type":"connectionproperties","params":{"output_rate":12000,"hd_output_rate":48000}}"#,
        )?;
        ws.send_text(r#"{"type":"dspcontrol","action":"start"}"#)?;

        Ok(OpenWebRxSource {
            ws,
            adpcm: AdpcmDecoder::default(),
            compressed: true, // assume until the config says otherwise
            pending: Vec::new(),
            chunk: ((config.chunk_ms * 12_000 / 1000) as usize).max(1),
            epoch: None,
            emitted: 0,
            config,
            center_hz: None,
            samp_rate: None,
            server_version,
            tuned_for: None,
        })
    }

    /// The server's reported version.
    pub fn server_version(&self) -> &str {
        &self.server_version
    }

    /// The running profile's centre frequency in Hz, once known.
    pub fn center_hz(&self) -> Option<f64> {
        self.center_hz
    }

    /// The running profile's bandwidth in Hz, if the server reported it.
    pub fn profile_bandwidth_hz(&self) -> Option<f64> {
        self.samp_rate
    }

    /// Handle a JSON text message. The only ones we need are `config` (for the centre
    /// frequency, bandwidth and compression) and errors.
    fn on_text(&mut self, text: &str) -> Result<(), AudioError> {
        if let Some(v) = json_str(text, "audio_compression") {
            self.compressed = v == "adpcm";
        }
        if let Some(c) = json_num(text, "center_freq") {
            self.center_hz = Some(c);
        }
        if let Some(r) = json_num(text, "samp_rate") {
            self.samp_rate = Some(r);
        }
        // Tune once we know where the profile is centred, and again whenever someone switches
        // the receiver to another profile.
        if let Some(center) = self.center_hz {
            if self.tuned_for != Some(center) {
                self.tuned_for = Some(center);
                let want = self.config.freq_khz * 1000.0;
                if let Some(rate) = self.samp_rate {
                    // The whole passband must fit inside the profile.
                    let (lo, hi) = (center - rate / 2.0, center + rate / 2.0);
                    if want + (self.config.low_cut as f64) < lo || want + (self.config.high_cut as f64) > hi {
                        return Err(AudioError::Stream(format!(
                            "the receiver is on a profile covering {:.1}-{:.1} kHz (centre {:.1} kHz), \
                             which does not include {:.1} kHz; someone may have switched it to another band. \
                             Pick a frequency in that range or another receiver",
                            lo / 1000.0,
                            hi / 1000.0,
                            center / 1000.0,
                            self.config.freq_khz
                        )));
                    }
                }
                let offset = (want - center).round() as i64;
                let params = format!(
                    r#"{{"type":"dspcontrol","params":{{"mod":"{}","offset_freq":{},"low_cut":{},"high_cut":{},"squelch_level":-150}}}}"#,
                    self.config.mode, offset, self.config.low_cut, self.config.high_cut
                );
                self.ws.send_text(&params)?;
            }
        }
        Ok(())
    }

    /// Handle a binary frame: opcode byte, then payload.
    fn on_binary(&mut self, frame: &[u8]) {
        if frame.len() < 2 {
            return;
        }
        const OPCODE_AUDIO: u8 = 0x02;
        if frame[0] != OPCODE_AUDIO {
            return; // FFT and HD audio are not needed here
        }
        let data = &frame[1..];
        let samples: Vec<f32> = if self.compressed {
            self.adpcm.decode_with_sync(data).into_iter().map(|s| s as f32).collect()
        } else {
            data.chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32)
                .collect()
        };
        if samples.is_empty() {
            return;
        }
        if self.epoch.is_none() {
            self.epoch = Some(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0),
            );
        }
        self.pending.extend(samples);
    }
}

impl AudioSource for OpenWebRxSource {
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, AudioError> {
        loop {
            if self.pending.len() >= self.chunk {
                let rest = self.pending.split_off(self.chunk);
                let samples = std::mem::replace(&mut self.pending, rest);
                let time = self.epoch.unwrap_or(0.0) + self.emitted as f64 / 12_000.0;
                self.emitted += samples.len() as u64;
                return Ok(Some(AudioChunk { samples, time }));
            }
            match self.ws.read_frame()? {
                None => return Ok(None),
                Some(frame) if frame.is_empty() => return Ok(Some(AudioChunk {
                    samples: Vec::new(),
                    time: self.epoch.unwrap_or(0.0) + self.emitted as f64 / 12_000.0,
                })),
                Some(frame) => {
                    // Text frames are JSON; binary frames start with an opcode byte. The
                    // opcodes are all < 0x20, so a printable first byte means text.
                    if frame[0] == b'{' || frame[0] == b'C' {
                        let text = String::from_utf8_lossy(&frame).to_string();
                        self.on_text(&text)?;
                    } else {
                        self.on_binary(&frame);
                    }
                }
            }
        }
    }

    fn describe(&self) -> String {
        format!(
            "OpenWebRX {}:{} v{} {} {:.3} kHz{}",
            self.config.host,
            self.config.port,
            self.server_version,
            self.config.mode,
            self.config.freq_khz,
            match self.center_hz {
                Some(c) => format!(" (profile centre {:.3} kHz)", c / 1000.0),
                None => String::new(),
            }
        )
    }
}

// ---------------------------------------------------------------------------------------------
// IMA ADPCM with SYNC markers, as OpenWebRX uses for audio.
// ---------------------------------------------------------------------------------------------

const IMA_INDEX_TABLE: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

#[rustfmt::skip]
const IMA_STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408,
    449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066,
    2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630,
    9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
    32767,
];

/// IMA ADPCM decoder. The audio stream embeds `SYNC` markers followed by the codec state, so a
/// client that joins mid-stream (or loses sync) can recover.
#[derive(Default)]
struct AdpcmDecoder {
    step_index: i32,
    predictor: i32,
    step: i32,
    synchronized: usize,
    phase: u8,
    sync_buffer: [u8; 4],
    sync_buffer_index: usize,
    sync_counter: i32,
}

impl AdpcmDecoder {
    /// Decode a buffer that contains `SYNC` markers (the audio stream).
    fn decode_with_sync(&mut self, data: &[u8]) -> Vec<i16> {
        const SYNC: [u8; 4] = *b"SYNC";
        let mut out = Vec::with_capacity(data.len() * 2);
        for &byte in data {
            match self.phase {
                0 => {
                    // Hunt for the sync word.
                    if byte != SYNC[self.synchronized] {
                        self.synchronized = 0;
                        // A mismatch may itself start a new sync word.
                        if byte == SYNC[0] {
                            self.synchronized = 1;
                        }
                    } else {
                        self.synchronized += 1;
                    }
                    if self.synchronized == 4 {
                        self.synchronized = 0;
                        self.sync_buffer_index = 0;
                        self.phase = 1;
                    }
                }
                1 => {
                    // Four bytes of codec state: stepIndex then predictor, little-endian i16.
                    self.sync_buffer[self.sync_buffer_index] = byte;
                    self.sync_buffer_index += 1;
                    if self.sync_buffer_index == 4 {
                        self.step_index =
                            i16::from_le_bytes([self.sync_buffer[0], self.sync_buffer[1]]) as i32;
                        self.predictor =
                            i16::from_le_bytes([self.sync_buffer[2], self.sync_buffer[3]]) as i32;
                        self.step_index = self.step_index.clamp(0, 88);
                        self.step = IMA_STEP_TABLE[self.step_index as usize];
                        self.sync_counter = 1000;
                        self.phase = 2;
                    }
                }
                _ => {
                    out.push(self.decode_nibble(byte & 0x0f));
                    out.push(self.decode_nibble(byte >> 4));
                    self.sync_counter -= 1;
                    if self.sync_counter < 0 {
                        self.phase = 0;
                    }
                }
            }
        }
        out
    }

    fn decode_nibble(&mut self, nibble: u8) -> i16 {
        self.step_index += IMA_INDEX_TABLE[nibble as usize];
        self.step_index = self.step_index.clamp(0, 88);

        let mut diff = self.step >> 3;
        if nibble & 1 != 0 {
            diff += self.step >> 2;
        }
        if nibble & 2 != 0 {
            diff += self.step >> 1;
        }
        if nibble & 4 != 0 {
            diff += self.step;
        }
        if nibble & 8 != 0 {
            diff = -diff;
        }
        self.predictor = (self.predictor + diff).clamp(-32768, 32767);
        self.step = IMA_STEP_TABLE[self.step_index as usize];
        self.predictor as i16
    }
}

// ---------------------------------------------------------------------------------------------
// Tiny JSON field extraction: enough for the handful of values we need, without a dependency.
// ---------------------------------------------------------------------------------------------

/// The first string value of `"key":"..."` anywhere in `text`.
fn json_str(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let i = text.find(&pat)? + pat.len();
    let end = text[i..].find('"')?;
    Some(text[i..i + end].to_string())
}

/// The first numeric value of `"key":<number>` anywhere in `text`.
fn json_num(text: &str, key: &str) -> Option<f64> {
    let pat = format!("\"{key}\":");
    let i = text.find(&pat)? + pat.len();
    let rest = text[i..].trim_start();
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' || c == 'E' || c == '+'))
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

// ---------------------------------------------------------------------------------------------
// A minimal WebSocket client, as in the KiwiSDR module.
// ---------------------------------------------------------------------------------------------

struct WebSocket {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl WebSocket {
    fn connect(host: &str, port: u16, path: &str) -> Result<Self, AudioError> {
        let (mut host, mut port, mut path) = (host.to_string(), port, path.to_string());
        for _ in 0..=handshake::MAX_REDIRECTS {
            let stream = TcpStream::connect((host.as_str(), port))
                .map_err(|e| AudioError::Open(format!("{host}:{port}: {e}")))?;
            stream
                .set_read_timeout(Some(Duration::from_millis(250)))
                .map_err(|e| AudioError::Open(e.to_string()))?;
            let mut ws = WebSocket { stream, buf: Vec::new() };
            match handshake::request(&mut ws.stream, &host, port, &path)? {
                handshake::Handshake::Upgraded => return Ok(ws),
                handshake::Handshake::Redirected(r) => {
                    host = r.host;
                    port = r.port;
                    path = r.path;
                }
            }
        }
        Err(AudioError::Open(format!(
            "too many redirects (more than {})",
            handshake::MAX_REDIRECTS
        )))
    }
    fn send_text(&mut self, text: &str) -> Result<(), AudioError> {
        let payload = text.as_bytes();
        let mut frame = vec![0x81u8];
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        match payload.len() {
            n if n < 126 => frame.push(0x80 | n as u8),
            n if n < 65536 => {
                frame.push(0x80 | 126);
                frame.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                frame.push(0x80 | 127);
                frame.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.stream
            .write_all(&frame)
            .map_err(|e| AudioError::Stream(e.to_string()))
    }

    fn send_pong(&mut self, payload: &[u8]) -> Result<(), AudioError> {
        let mut frame = vec![0x8Au8];
        let mask = [0x11u8, 0x22, 0x33, 0x44];
        frame.push(0x80 | payload.len().min(125) as u8);
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().take(125).enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.stream
            .write_all(&frame)
            .map_err(|e| AudioError::Stream(e.to_string()))
    }

    /// Read one frame's payload. An empty vector means "nothing yet"; `None` means closed.
    fn read_frame(&mut self) -> Result<Option<Vec<u8>>, AudioError> {
        loop {
            if let Some(frame) = self.take_frame()? {
                return Ok(Some(frame));
            }
            let mut tmp = [0u8; 16384];
            match self.stream.read(&mut tmp) {
                Ok(0) => return Ok(None),
                Ok(n) => self.buf.extend_from_slice(&tmp[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(Some(Vec::new()))
                }
                Err(e) => return Err(AudioError::Stream(e.to_string())),
            }
        }
    }

    fn take_frame(&mut self) -> Result<Option<Vec<u8>>, AudioError> {
        if self.buf.len() < 2 {
            return Ok(None);
        }
        let opcode = self.buf[0] & 0x0f;
        let masked = self.buf[1] & 0x80 != 0;
        let len0 = (self.buf[1] & 0x7f) as usize;
        let mut off = 2;
        let len = match len0 {
            126 => {
                if self.buf.len() < 4 {
                    return Ok(None);
                }
                off = 4;
                u16::from_be_bytes([self.buf[2], self.buf[3]]) as usize
            }
            127 => {
                if self.buf.len() < 10 {
                    return Ok(None);
                }
                off = 10;
                u64::from_be_bytes(self.buf[2..10].try_into().unwrap()) as usize
            }
            n => n,
        };
        let mask: [u8; 4] = if masked {
            if self.buf.len() < off + 4 {
                return Ok(None);
            }
            let m = self.buf[off..off + 4].try_into().unwrap();
            off += 4;
            m
        } else {
            [0; 4]
        };
        if self.buf.len() < off + len {
            return Ok(None);
        }
        let mut payload = self.buf[off..off + len].to_vec();
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        self.buf.drain(..off + len);
        match opcode {
            0x8 => Ok(None),                        // close
            0x9 => {                                // ping: the server expects a pong
                self.send_pong(&payload)?;
                Ok(Some(Vec::new()))
            }
            _ => Ok(Some(payload)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_extraction() {
        let s = r#"{"type":"config","value":{"center_freq":7100000,"audio_compression":"adpcm","x":-3.5}}"#;
        assert_eq!(json_num(s, "center_freq"), Some(7_100_000.0));
        assert_eq!(json_str(s, "audio_compression").as_deref(), Some("adpcm"));
        assert_eq!(json_num(s, "x"), Some(-3.5));
        assert_eq!(json_num(s, "absent"), None);
    }

    /// Encode samples the way OpenWebRX does, so the decoder can be checked against known input.
    fn encode_ima(samples: &[i16]) -> Vec<u8> {
        let mut out = b"SYNC".to_vec();
        out.extend_from_slice(&0i16.to_le_bytes()); // step index
        out.extend_from_slice(&0i16.to_le_bytes()); // predictor
        let (mut predictor, mut index) = (0i32, 0i32);
        let mut nibbles = Vec::new();
        for &s in samples {
            let step = IMA_STEP_TABLE[index as usize];
            let mut diff = s as i32 - predictor;
            let mut code = 0u8;
            if diff < 0 {
                code = 8;
                diff = -diff;
            }
            let mut delta = step >> 3;
            if diff >= step {
                code |= 4;
                diff -= step;
                delta += step;
            }
            if diff >= step >> 1 {
                code |= 2;
                diff -= step >> 1;
                delta += step >> 1;
            }
            if diff >= step >> 2 {
                code |= 1;
                delta += step >> 2;
            }
            predictor += if code & 8 != 0 { -delta } else { delta };
            predictor = predictor.clamp(-32768, 32767);
            index = (index + IMA_INDEX_TABLE[code as usize]).clamp(0, 88);
            nibbles.push(code);
        }
        for pair in nibbles.chunks(2) {
            let lo = pair[0];
            let hi = *pair.get(1).unwrap_or(&0);
            out.push(lo | (hi << 4));
        }
        out
    }

    /// The decoder must recover a waveform closely from its ADPCM encoding.
    #[test]
    fn adpcm_round_trip() {
        let original: Vec<i16> = (0..512)
            .map(|i| (8000.0 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 12000.0).sin()) as i16)
            .collect();
        let encoded = encode_ima(&original);
        let decoded = AdpcmDecoder::default().decode_with_sync(&encoded);

        assert_eq!(decoded.len(), original.len(), "sample count must survive");
        // ADPCM is lossy; after the first few samples it should track closely.
        let worst = original[16..]
            .iter()
            .zip(&decoded[16..])
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .max()
            .unwrap();
        assert!(worst < 1200, "worst error {worst} is too large for IMA ADPCM");
    }

    /// Bytes before a SYNC marker must be skipped, so joining mid-stream works.
    #[test]
    fn adpcm_finds_sync_mid_stream() {
        let original: Vec<i16> = (0..64).map(|i| (i * 100) as i16).collect();
        let mut stream = vec![0x11u8, 0x22, b'S', b'Y', 0x99]; // junk, including a false start
        stream.extend(encode_ima(&original));
        let decoded = AdpcmDecoder::default().decode_with_sync(&stream);
        assert_eq!(decoded.len(), original.len(), "should resync and decode everything");
    }

    #[test]
    fn non_audio_opcodes_are_ignored() {
        let mut src = dummy_source();
        src.compressed = false;
        src.on_binary(&[0x01, 1, 2, 3, 4]); // FFT
        assert!(src.pending.is_empty());
        src.on_binary(&[0x02, 0x10, 0x27]); // audio: 0x2710 LE = 10000
        assert_eq!(src.pending, vec![10000.0]);
    }

    fn dummy_source() -> OpenWebRxSource {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let s = TcpStream::connect(addr).unwrap();
        OpenWebRxSource {
            ws: WebSocket { stream: s, buf: Vec::new() },
            adpcm: AdpcmDecoder::default(),
            compressed: false,
            pending: Vec::new(),
            chunk: 1200,
            epoch: None,
            emitted: 0,
            config: OpenWebRxConfig::default(),
            center_hz: None,
            samp_rate: None,
            server_version: "test".into(),
            tuned_for: None,
        }
    }
}
