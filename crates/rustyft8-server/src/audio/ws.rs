// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! A minimal WebSocket client: enough for the network receivers, with no extra dependency.
//! Plain `ws://` only; text out, binary and text in, pings answered by the caller.

use super::{handshake, AudioError};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;


pub(crate) struct WebSocket {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl WebSocket {
    /// A websocket over a stream that has already been upgraded (tests).
    #[cfg(test)]
    pub(crate) fn from_stream(stream: TcpStream) -> WebSocket {
        WebSocket { stream, buf: Vec::new() }
    }

    /// Connect to `ws://host:port{path}`, following redirects; `extra` headers go with the
    /// upgrade request (e.g. `Origin`, as a browser sends).
    pub(crate) fn connect(host: &str, port: u16, path: &str, extra: &[(&str, &str)]) -> Result<Self, AudioError> {
        let (mut host, mut port, mut path) = (host.to_string(), port, path.to_string());
        for _ in 0..=handshake::MAX_REDIRECTS {
            let stream = TcpStream::connect((host.as_str(), port))
                .map_err(|e| AudioError::Open(format!("{host}:{port}: {e}")))?;
            stream
                .set_read_timeout(Some(Duration::from_millis(250)))
                .map_err(|e| AudioError::Open(e.to_string()))?;
            let mut ws = WebSocket { stream, buf: Vec::new() };
            match handshake::request(&mut ws.stream, &host, port, &path, extra)? {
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
    pub(crate) fn send_text(&mut self, text: &str) -> Result<(), AudioError> {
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

    pub(crate) fn send_pong(&mut self, payload: &[u8]) -> Result<(), AudioError> {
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
    pub(crate) fn read_frame(&mut self) -> Result<Option<Vec<u8>>, AudioError> {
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
