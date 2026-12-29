// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! A client for Hamlib's `rigctld`, the network rig-control daemon.
//!
//! `rigctld -m <model> -r <port>` owns the serial (or network) connection to the radio and
//! accepts text commands on TCP port 4532. This client uses the *extended* response format
//! (commands prefixed with `+`): every reply is a block of lines ending in `RPRT <code>`, so a
//! reply is always complete and unambiguous, whatever the command.
//!
//! ```text
//! > +T 1              > +f
//! < set_ptt: 1        < get_freq:
//! < RPRT 0            < Frequency: 14074000
//!                     < RPRT 0
//! ```
//!
//! The connection is re-opened once and the command retried if it has dropped (rigctld
//! restarted, the network blipped), so a long-running server survives that.
//!
//! As a [`Ptt`], it unkeys when dropped if it keyed, and retries an unkey over a fresh
//! connection: leaving a transmitter keyed is the failure that matters most here.

use crate::tx::{Ptt, PttError};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// rigctld's default port.
pub const DEFAULT_PORT: u16 = 4532;

/// How PTT is asserted. WSJT-X offers the same choice ("Mic" or "Data"/"Rear").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PttMode {
    /// `T 1`: ordinary PTT, audio from the microphone input selected on the radio.
    #[default]
    Mic,
    /// `T 3`: data PTT, so radios that distinguish them take audio from the rear/USB data input.
    Data,
}

/// A rig-control failure.
#[derive(Clone, Debug, PartialEq)]
pub enum RigError {
    /// Could not reach rigctld, or the connection failed.
    Io(String),
    /// rigctld answered with an error code (`RPRT -n`).
    Rig { code: i32, command: String },
    /// rigctld sent something this client does not understand.
    Protocol(String),
    /// A radio controlled directly (not through rigctld) failed or refused.
    Radio(String),
}

impl std::fmt::Display for RigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RigError::Io(e) => write!(f, "rigctld: {e}"),
            RigError::Rig { code, command } => write!(f, "rigctld: {command:?} failed: {} (RPRT {code})", hamlib_error(*code)),
            RigError::Protocol(e) => write!(f, "rigctld: unexpected reply: {e}"),
            RigError::Radio(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RigError {}

/// Hamlib's error codes (`enum rig_errcode_e`), for messages a person can act on.
fn hamlib_error(code: i32) -> &'static str {
    match -code {
        1 => "invalid parameter",
        2 => "invalid configuration",
        3 => "out of memory",
        4 => "not implemented by this radio's backend",
        5 => "timed out talking to the radio",
        6 => "I/O error talking to the radio",
        7 => "internal Hamlib error",
        8 => "protocol error talking to the radio",
        9 => "command rejected by the radio",
        10 => "argument truncated",
        11 => "not available on this radio",
        12 => "VFO not targetable",
        13 => "bus error",
        14 => "bus busy",
        15 => "invalid argument",
        16 => "invalid VFO",
        17 => "argument out of range",
        18 => "deprecated",
        19 => "security error",
        20 => "radio is powered off",
        _ => "error",
    }
}

/// A connection to rigctld.
pub struct Rigctld {
    addr: SocketAddr,
    conn: Option<(BufReader<TcpStream>, TcpStream)>,
    timeout: Duration,
    ptt_mode: PttMode,
    /// True once this client has keyed the radio and not yet unkeyed it.
    keyed: bool,
}

impl Rigctld {
    /// Connect to rigctld at `addr` (e.g. `"127.0.0.1:4532"`, or a host name), checking that it
    /// answers. `timeout` bounds every network operation; rigctld itself waits on the radio, so
    /// allow it a second or two.
    pub fn connect(addr: impl ToSocketAddrs, timeout: Duration) -> Result<Self, RigError> {
        let addr = addr
            .to_socket_addrs()
            .map_err(|e| RigError::Io(e.to_string()))?
            .next()
            .ok_or_else(|| RigError::Io("no address".into()))?;
        let mut rig = Rigctld { addr, conn: None, timeout, ptt_mode: PttMode::Mic, keyed: false };
        rig.open()?;
        rig.ptt()?; // proves rigctld is up and talking to a radio
        Ok(rig)
    }

    /// Use data PTT (`T 3`) instead of ordinary PTT.
    pub fn with_ptt_mode(mut self, mode: PttMode) -> Self {
        self.ptt_mode = mode;
        self
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Key or unkey the transmitter.
    pub fn set_ptt(&mut self, on: bool) -> Result<(), RigError> {
        let code = match (on, self.ptt_mode) {
            (false, _) => 0,
            (true, PttMode::Mic) => 1,
            (true, PttMode::Data) => 3,
        };
        if on {
            self.keyed = true; // before sending: if the reply is lost, still unkey on drop
        }
        self.command(&format!("T {code}"))?;
        if !on {
            self.keyed = false;
        }
        Ok(())
    }

    /// Whether the radio reports it is transmitting.
    pub fn ptt(&mut self) -> Result<bool, RigError> {
        let v = value(&self.command("t")?, "PTT")?;
        Ok(v.parse::<i32>().map_err(|_| RigError::Protocol(format!("PTT {v:?}")))? != 0)
    }

    /// The dial frequency, Hz.
    pub fn freq(&mut self) -> Result<f64, RigError> {
        let v = value(&self.command("f")?, "Frequency")?;
        v.parse().map_err(|_| RigError::Protocol(format!("frequency {v:?}")))
    }

    /// Set the dial frequency, Hz.
    pub fn set_freq(&mut self, hz: f64) -> Result<(), RigError> {
        self.command(&format!("F {}", hz.round() as i64)).map(|_| ())
    }

    /// The mode (e.g. `USB`, `PKTUSB`) and passband in Hz.
    pub fn mode(&mut self) -> Result<(String, i64), RigError> {
        let lines = self.command("m")?;
        let mode = value(&lines, "Mode")?;
        let pb = value(&lines, "Passband")?;
        Ok((mode, pb.parse().map_err(|_| RigError::Protocol(format!("passband {pb:?}")))?))
    }

    /// Run a VFO operation (`G <op>`), e.g. `TUNE` to start the radio's antenna-tuner cycle.
    /// A radio without it answers "not available on this radio" or "not implemented".
    pub fn vfo_op(&mut self, op: &str) -> Result<(), RigError> {
        self.command(&format!("G {op}")).map(|_| ())
    }

    /// Set the mode (`USB`, `PKTUSB`, ...); `passband` 0 keeps the radio's default.
    pub fn set_mode(&mut self, mode: &str, passband: i64) -> Result<(), RigError> {
        self.command(&format!("M {mode} {passband}")).map(|_| ())
    }

    // ------------------------------------------------------------------------------------

    fn open(&mut self) -> Result<(), RigError> {
        let s = TcpStream::connect_timeout(&self.addr, self.timeout).map_err(|e| RigError::Io(format!("{}: {e}", self.addr)))?;
        s.set_read_timeout(Some(self.timeout)).map_err(|e| RigError::Io(e.to_string()))?;
        s.set_write_timeout(Some(self.timeout)).map_err(|e| RigError::Io(e.to_string()))?;
        let _ = s.set_nodelay(true);
        let r = BufReader::new(s.try_clone().map_err(|e| RigError::Io(e.to_string()))?);
        self.conn = Some((r, s));
        Ok(())
    }

    /// Send `+<cmd>` and return the reply lines before `RPRT`, retrying once over a fresh
    /// connection if the old one has failed.
    fn command(&mut self, cmd: &str) -> Result<Vec<String>, RigError> {
        match self.try_command(cmd) {
            Err(RigError::Io(_)) => {
                self.conn = None;
                self.open()?;
                self.try_command(cmd)
            }
            r => r,
        }
    }

    fn try_command(&mut self, cmd: &str) -> Result<Vec<String>, RigError> {
        if self.conn.is_none() {
            self.open()?;
        }
        let (reader, writer) = self.conn.as_mut().unwrap();
        let io = |e: std::io::Error| RigError::Io(e.to_string());
        writer.write_all(format!("+{cmd}\n").as_bytes()).map_err(io)?;
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).map_err(io)? == 0 {
                return Err(RigError::Io("connection closed".into()));
            }
            let line = line.trim_end().to_string();
            if let Some(code) = line.strip_prefix("RPRT ") {
                let code: i32 = code.trim().parse().map_err(|_| RigError::Protocol(line.clone()))?;
                if code != 0 {
                    return Err(RigError::Rig { code, command: cmd.to_string() });
                }
                return Ok(lines);
            }
            lines.push(line);
            if lines.len() > 64 {
                return Err(RigError::Protocol(format!("no RPRT after {cmd:?}")));
            }
        }
    }
}

/// The value of a `Key: value` line in an extended reply.
fn value(lines: &[String], key: &str) -> Result<String, RigError> {
    lines
        .iter()
        .find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix(':')).map(|v| v.trim().to_string()))
        .ok_or_else(|| RigError::Protocol(format!("no {key} in {lines:?}")))
}

impl Ptt for Rigctld {
    fn set(&mut self, transmit: bool) -> Result<(), PttError> {
        self.set_ptt(transmit).map_err(|e| PttError(e.to_string()))
    }

    fn describe(&self) -> String {
        format!("rigctld at {} ({} PTT)", self.addr, if self.ptt_mode == PttMode::Data { "data" } else { "mic" })
    }
}

impl Drop for Rigctld {
    /// Never leave the transmitter keyed.
    fn drop(&mut self) {
        if self.keyed {
            let _ = self.set_ptt(false);
        }
    }
}
