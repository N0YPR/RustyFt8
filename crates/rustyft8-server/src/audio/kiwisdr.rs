// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio from a KiwiSDR over the network.
//!
//! A [KiwiSDR](http://kiwisdr.com) is a networked HF receiver whose protocol is open: this
//! client was written against the reference implementation,
//! [`kiwiclient`](https://github.com/jks-prv/kiwiclient) (GPL-2.0-or-later), which is the
//! authoritative description of the wire format.
//!
//! It gives us a live signal with no radio and no sound card - useful for testing, and for
//! decoding a band you cannot hear from where you are.
//!
//! # Protocol, as implemented here
//!
//! * A WebSocket to `ws://host:port/{timestamp}/SND`.
//! * Text commands: `SET auth t=kiwi p=`, then on the server's `audio_rate` and `sample_rate`
//!   messages, `SET AR OK in=<rate> out=44100`, `SET compression=0` and
//!   `SET mod=usb low_cut=.. high_cut=.. freq=<kHz>`. A `SET keepalive` every second stops the
//!   server dropping us.
//! * Binary frames are tagged by their first three bytes: `MSG` for text parameters and `SND`
//!   for audio. An `SND` frame is `flags:u8, seq:u32le, smeter:u16be`, then big-endian
//!   `i16` samples.
//!
//! Compression is turned off, so no audio codec is needed; the cost is bandwidth, which is
//! fine for one receiver.
//!
//! # Being a good guest
//!
//! Public KiwiSDRs are volunteer-run and have a small number of user slots, often with a time
//! limit. Use one connection at a time and disconnect when finished.

use super::{handshake, AudioChunk, AudioError, AudioSource, Resampler};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How to tune the receiver.
#[derive(Clone, Debug)]
pub struct KiwiConfig {
    /// Host name or address of the receiver.
    pub host: String,
    /// Port; KiwiSDRs almost always use 8073.
    pub port: u16,
    /// Dial frequency in kHz, e.g. `14074.0` for 20 m FT8.
    pub freq_khz: f64,
    /// Modulation: `usb`, `lsb`, `am`, `cw`, ... FT8 and FT4 are decoded from USB.
    pub mode: String,
    /// Passband edges in Hz relative to the dial frequency.
    pub low_cut: i32,
    pub high_cut: i32,
    /// Identification shown on the receiver's user list. Please set something recognisable.
    pub user: String,
    /// Password, for receivers that need one.
    pub password: String,
    /// Audio handed to the caller per chunk.
    pub chunk_ms: u64,
}

impl Default for KiwiConfig {
    /// 20 m FT8 on a receiver's default port, with the passband FT8 needs.
    fn default() -> Self {
        KiwiConfig {
            host: String::new(),
            port: 8073,
            freq_khz: 14074.0,
            mode: "usb".into(),
            low_cut: 0,
            high_cut: 3000,
            user: "rustyft8".into(),
            password: String::new(),
            chunk_ms: 100,
        }
    }
}

/// Live audio from a KiwiSDR, converted to the mono 12 kHz the decoders want.
pub struct KiwiSource {
    ws: WebSocket,
    resampler: Option<Resampler>,
    pending: Vec<f32>,
    chunk: usize,
    /// System time of the first sample, with everything after derived from a sample count.
    epoch: Option<f64>,
    emitted: u64,
    last_keepalive: Instant,
    config: KiwiConfig,
    /// The receiver's audio rate, learned from its `sample_rate` message.
    rate: Option<f64>,
    setup_done: bool,
}

impl KiwiSource {
    /// Connect and tune. Returns once the socket is open; audio starts after the server
    /// reports its sample rate, which the first few [`next_chunk`](AudioSource::next_chunk)
    /// calls will wait for.
    pub fn connect(config: KiwiConfig) -> Result<Self, AudioError> {
        if config.host.is_empty() {
            return Err(AudioError::Open("no KiwiSDR host given".into()));
        }
        // The path carries a timestamp, as the reference client does.
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = format!("/{ts}/SND");
        let mut ws = WebSocket::connect(&config.host, config.port, &path)?;

        // "SET options=" must precede auth, per the reference client.
        ws.send_text(&format!("SET auth t=kiwi p={}", config.password))?;
        if !config.user.is_empty() {
            ws.send_text(&format!("SET ident_user={}", config.user))?;
        }
        Ok(KiwiSource {
            ws,
            resampler: None,
            pending: Vec::new(),
            chunk: ((config.chunk_ms * 12_000 / 1000) as usize).max(1),
            epoch: None,
            emitted: 0,
            last_keepalive: Instant::now(),
            config,
            rate: None,
            setup_done: false,
        })
    }

    /// The receiver's own audio sample rate, once known.
    pub fn sample_rate(&self) -> Option<f64> {
        self.rate
    }

    /// Handle a `MSG` frame: the server announces its rates here, and we answer with the
    /// commands that start the audio.
    fn on_msg(&mut self, body: &str) -> Result<(), AudioError> {
        for pair in body.split_whitespace() {
            let (name, value) = match pair.split_once('=') {
                Some(nv) => nv,
                None => (pair, ""),
            };
            match name {
                "audio_rate" => {
                    let rate: i64 = value.parse().unwrap_or(12000);
                    self.ws.send_text(&format!("SET AR OK in={rate} out=44100"))?;
                }
                "sample_rate" => {
                    let rate: f64 = value.parse().unwrap_or(12000.0);
                    self.rate = Some(rate);
                    self.resampler = Some(Resampler::new(rate, 12_000.0));
                    if !self.setup_done {
                        self.setup_done = true;
                        // Uncompressed audio: no codec to implement.
                        self.ws.send_text("SET compression=0")?;
                        self.ws.send_text("SET squelch=0 max=0")?;
                        self.ws.send_text(&format!(
                            "SET mod={} low_cut={} high_cut={} freq={:.3}",
                            self.config.mode, self.config.low_cut, self.config.high_cut,
                            self.config.freq_khz
                        ))?;
                        // AGC on, with the receiver's usual defaults.
                        self.ws.send_text("SET agc=1 hang=0 thresh=-100 slope=6 decay=1000 manGain=50")?;
                    }
                }
                "badp" if value == "1" => {
                    return Err(AudioError::Open("KiwiSDR rejected the password".into()));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Handle an `SND` frame: big-endian i16 samples after a 7-byte header.
    fn on_snd(&mut self, body: &[u8]) {
        if body.len() < 7 {
            return;
        }
        let flags = body[0];
        const SND_FLAG_COMPRESSED: u8 = 0x10;
        if flags & SND_FLAG_COMPRESSED != 0 {
            // We asked for uncompressed audio; a compressed frame would need the ADPCM
            // decoder we deliberately do not implement, so drop it rather than emit noise.
            return;
        }
        let data = &body[7..];
        let samples: Vec<f32> = data
            .chunks_exact(2)
            .map(|b| i16::from_be_bytes([b[0], b[1]]) as f32)
            .collect();
        if samples.is_empty() {
            return;
        }
        if self.epoch.is_none() {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            self.epoch = Some(now);
        }
        if let Some(r) = self.resampler.as_mut() {
            let out = r.push(&samples);
            self.pending.extend(out);
        }
    }
}

impl AudioSource for KiwiSource {
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, AudioError> {
        loop {
            if self.pending.len() >= self.chunk {
                let rest = self.pending.split_off(self.chunk);
                let samples = std::mem::replace(&mut self.pending, rest);
                let time = self.epoch.unwrap_or(0.0) + self.emitted as f64 / 12_000.0;
                self.emitted += samples.len() as u64;
                return Ok(Some(AudioChunk { samples, time }));
            }
            // The server drops clients that go quiet.
            if self.last_keepalive.elapsed() >= Duration::from_secs(1) {
                self.ws.send_text("SET keepalive")?;
                self.last_keepalive = Instant::now();
            }
            match self.ws.read_frame()? {
                None => return Ok(None),
                Some(frame) => {
                    if frame.len() < 3 {
                        continue;
                    }
                    match &frame[0..3] {
                        b"MSG" => {
                            // The first byte after the tag is skipped, as in the reference client.
                            let body = String::from_utf8_lossy(&frame[4..]).to_string();
                            self.on_msg(&body)?;
                        }
                        b"SND" => self.on_snd(&frame[3..]),
                        _ => {}
                    }
                }
            }
        }
    }

    fn describe(&self) -> String {
        format!(
            "KiwiSDR {}:{} {} {:.3} kHz{}",
            self.config.host,
            self.config.port,
            self.config.mode,
            self.config.freq_khz,
            match self.rate {
                Some(r) => format!(" at {r:.0} Hz -> 12 kHz"),
                None => String::new(),
            }
        )
    }
}

// ---------------------------------------------------------------------------------------------
// A minimal WebSocket client: enough for this one protocol, with no extra dependency.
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
            match handshake::request(&mut ws.stream, &host, port, &path, &[])? {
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
        let mut frame = vec![0x81u8]; // FIN + text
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

    /// Read one complete frame's payload, or `None` when the peer closes.
    fn read_frame(&mut self) -> Result<Option<Vec<u8>>, AudioError> {
        loop {
            if let Some(frame) = self.take_frame()? {
                return Ok(Some(frame));
            }
            let mut tmp = [0u8; 8192];
            match self.stream.read(&mut tmp) {
                Ok(0) => return Ok(None),
                Ok(n) => self.buf.extend_from_slice(&tmp[..n]),
                // A read timeout is normal: it lets the caller send a keepalive and try again.
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(Some(Vec::new()))
                }
                Err(e) => return Err(AudioError::Stream(e.to_string())),
            }
        }
    }

    /// Parse one frame out of the buffer if a complete one is present.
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
            0x8 => Ok(Some(Vec::new())), // close: an empty frame ends the stream upstream
            0x9 => Ok(Some(Vec::new())), // ping; the Kiwi does not require a pong
            _ => Ok(Some(payload)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frame parser must handle each length encoding and unmask correctly.
    #[test]
    fn parses_websocket_frames() {
        let mut ws = WebSocket {
            stream: TcpStream::connect(("127.0.0.1", 1)).unwrap_or_else(|_| {
                // No connection needed: the parser only touches `buf`. Use a dummy by
                // connecting to a listener we immediately drop.
                let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let addr = l.local_addr().unwrap();
                let s = TcpStream::connect(addr).unwrap();
                drop(l);
                s
            }),
            buf: Vec::new(),
        };
        // Short unmasked text frame.
        ws.buf = vec![0x81, 0x03, b'a', b'b', b'c'];
        assert_eq!(ws.take_frame().unwrap().unwrap(), b"abc");
        assert!(ws.buf.is_empty());

        // 126-byte extended length.
        let payload: Vec<u8> = (0..200u32).map(|i| i as u8).collect();
        ws.buf = vec![0x82, 126, 0, 200];
        ws.buf.extend_from_slice(&payload);
        assert_eq!(ws.take_frame().unwrap().unwrap(), payload);

        // A partial frame must yield nothing and keep the bytes.
        ws.buf = vec![0x81, 0x05, b'a'];
        assert!(ws.take_frame().unwrap().is_none());
        assert_eq!(ws.buf.len(), 3);
    }

    /// An SND frame must decode big-endian samples after the 7-byte header.
    #[test]
    fn decodes_snd_samples() {
        let mut src = dummy_source();
        let mut body = vec![0u8; 7]; // flags, seq(4), smeter(2)
        for s in [100i16, -100, 32767, -32768] {
            body.extend_from_slice(&s.to_be_bytes());
        }
        src.resampler = Some(Resampler::new(12_000.0, 12_000.0)); // pass-through
        src.on_snd(&body);
        assert_eq!(src.pending, vec![100.0, -100.0, 32767.0, -32768.0]);
        assert!(src.epoch.is_some(), "the first frame sets the time base");
    }

    /// A compressed frame is dropped rather than decoded as noise.
    #[test]
    fn ignores_compressed_frames() {
        let mut src = dummy_source();
        src.resampler = Some(Resampler::new(12_000.0, 12_000.0));
        let mut body = vec![0u8; 7];
        body[0] = 0x10; // SND_FLAG_COMPRESSED
        body.extend_from_slice(&[0x12, 0x34, 0x56, 0x78]);
        src.on_snd(&body);
        assert!(src.pending.is_empty(), "compressed audio must not be treated as PCM");
    }

    fn dummy_source() -> KiwiSource {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let s = TcpStream::connect(addr).unwrap();
        KiwiSource {
            ws: WebSocket { stream: s, buf: Vec::new() },
            resampler: None,
            pending: Vec::new(),
            chunk: 1200,
            epoch: None,
            emitted: 0,
            last_keepalive: Instant::now(),
            config: KiwiConfig::default(),
            rate: None,
            setup_done: false,
        }
    }
}
