// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The parts of the station that connect to the radio: the audio source and the thread reading
//! it, the transmitter (audio out and PTT), and rig control. Each is opened from the settings
//! and can be closed and opened again while the rest of the server carries on.

use crate::audio::{AudioChunk, AudioSink, AudioSource, LoopedFile};
use crate::rig::{PttMode, RigControl, Rigctld};
use crate::settings::{RadioSettings, Source, TransmitSettings};
use crate::tx::{Ptt, Vox};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "icom")]
pub use crate::icom::Icom;
/// Stands in for the Icom connection in a build without Icom support: never made.
#[cfg(not(feature = "icom"))]
pub struct Icom(std::convert::Infallible);

/// Open the audio source `r` describes. For an Icom, the connection to the radio comes back
/// too: it is the transmitter and rig control as well. `now` is the system time (Unix
/// seconds), for a file, which starts on the next slot boundary.
pub fn open_source(r: &RadioSettings, now: f64) -> Result<(Box<dyn AudioSource>, Option<Icom>), String> {
    match r.source {
        Source::Soundcard => {
            #[cfg(feature = "soundcard")]
            {
                use crate::audio::soundcard::{Channel, SoundCardSource};
                let ch = match r.channel {
                    crate::settings::Channel::Left => Channel::Left,
                    crate::settings::Channel::Right => Channel::Right,
                    crate::settings::Channel::Mono => Channel::Mono,
                };
                let device = (!r.device.is_empty()).then_some(r.device.as_str());
                let s = SoundCardSource::open(device, ch, 100).map_err(|e| e.to_string())?;
                Ok((Box::new(s), None))
            }
            #[cfg(not(feature = "soundcard"))]
            Err("this build has no sound-card support".into())
        }
        Source::Openwebrx => {
            #[cfg(feature = "openwebrx")]
            {
                use crate::audio::{OpenWebRxConfig, OpenWebRxSource};
                let cfg = OpenWebRxConfig { host: r.host.clone(), port: r.port_or_default(), freq_khz: r.freq, ..Default::default() };
                Ok((Box::new(OpenWebRxSource::connect(cfg).map_err(|e| e.to_string())?), None))
            }
            #[cfg(not(feature = "openwebrx"))]
            Err("this build has no OpenWebRX support".into())
        }
        Source::Kiwisdr => {
            #[cfg(feature = "kiwisdr")]
            {
                use crate::audio::{KiwiConfig, KiwiSource};
                let cfg = KiwiConfig { host: r.host.clone(), port: r.port_or_default(), freq_khz: r.freq, ..Default::default() };
                Ok((Box::new(KiwiSource::connect(cfg).map_err(|e| e.to_string())?), None))
            }
            #[cfg(not(feature = "kiwisdr"))]
            Err("this build has no KiwiSDR support".into())
        }
        Source::Icom => {
            #[cfg(feature = "icom")]
            {
                let mut cfg = crate::icom::IcomConfig::new(r.host.as_str(), r.user.as_str(), r.password.as_str());
                cfg.port = r.port_or_default();
                let radio = Icom::connect(&cfg).map_err(|e| e.to_string())?;
                let src = radio.audio_source().ok_or("the radio gave no audio")?;
                Ok((Box::new(src), Some(radio)))
            }
            #[cfg(not(feature = "icom"))]
            Err("this build has no Icom support".into())
        }
        Source::Websdr => {
            #[cfg(feature = "websdr")]
            {
                use crate::audio::websdr::{WebSdrConfig, WebSdrSource};
                let cfg = WebSdrConfig { host: r.host.clone(), port: r.port_or_default(), freq_khz: r.freq };
                Ok((Box::new(WebSdrSource::connect(cfg).map_err(|e| e.to_string())?), None))
            }
            #[cfg(not(feature = "websdr"))]
            Err("this build has no WebSDR support".into())
        }
        Source::File => Ok((Box::new(LoopedFile::open(&r.file, now).map_err(|e| e.to_string())?), None)),
    }
}

/// A network receiver's dial frequency, Hz, which is fixed while it is connected.
pub fn fixed_dial(r: &RadioSettings) -> Option<f64> {
    matches!(r.source, Source::Openwebrx | Source::Kiwisdr | Source::Websdr).then_some(r.freq * 1000.0)
}

/// A transmitter: where its audio goes and how the radio is keyed.
pub struct Transmitter {
    pub sink: Box<dyn AudioSink>,
    pub ptt: Box<dyn Ptt>,
    /// How long the radio holds audio before sending it, seconds: transmissions start that much
    /// early.
    pub latency: f64,
}

impl Transmitter {
    pub fn describe(&self) -> String {
        format!("{}; PTT: {}", self.sink.describe(), self.ptt.describe())
    }
}

/// `host` or `host:port`, with rigctld's usual port when none is given.
pub fn rigctld_addr(s: &str) -> String {
    if s.contains(':') {
        s.to_string()
    } else {
        format!("{s}:{}", crate::rig::rigctld::DEFAULT_PORT)
    }
}

fn open_rigctld(addr: &str) -> Result<Rigctld, String> {
    Rigctld::connect(rigctld_addr(addr), Duration::from_secs(3)).map_err(|e| format!("rigctld at {addr}: {e} (is rigctld running?)"))
}

/// The transmitter `t` describes, if any: a sound card, WAV files, or the Icom the audio comes
/// from; keyed by rigctld, by the Icom, or (neither) by the radio's VOX.
pub fn open_transmitter(t: &TransmitSettings, icom: Option<&Icom>) -> Result<Option<Transmitter>, String> {
    #[cfg(not(feature = "icom"))]
    let _ = icom;
    #[cfg_attr(not(feature = "icom"), allow(unused_mut))]
    let mut latency = 0.0;
    let sink: Box<dyn AudioSink> = if !t.device.is_empty() {
        #[cfg(feature = "soundcard")]
        {
            use crate::audio::soundcard::SoundCardSink;
            let name = (t.device != "default").then_some(t.device.as_str());
            Box::new(SoundCardSink::open(name).map_err(|e| e.to_string())?)
        }
        #[cfg(not(feature = "soundcard"))]
        return Err("this build has no sound-card support".into());
    } else if !t.wav.is_empty() {
        Box::new(crate::audio::WavSink::new(&t.wav, 15.0).map_err(|e| e.to_string())?)
    } else {
        #[cfg(feature = "icom")]
        match icom {
            Some(r) => {
                latency = r.tx_latency().as_secs_f64();
                Box::new(r.audio_sink())
            }
            None => return Ok(None),
        }
        #[cfg(not(feature = "icom"))]
        return Ok(None);
    };
    let ptt: Box<dyn Ptt> = if !t.rigctld.is_empty() {
        Box::new(open_rigctld(&t.rigctld)?.with_ptt_mode(if t.data_ptt { PttMode::Data } else { PttMode::Mic }))
    } else {
        #[cfg(feature = "icom")]
        match icom {
            Some(r) => Box::new(r.rig()),
            None => Box::new(Vox),
        }
        #[cfg(not(feature = "icom"))]
        Box::new(Vox)
    };
    Ok(Some(Transmitter { sink, ptt, latency }))
}

/// Rig control (the dial, the radio's tuner and meters), if any: rigctld, else the Icom. Its
/// own connection, so a slow read never holds up keying.
pub fn open_rig(t: &TransmitSettings, icom: Option<&Icom>) -> Result<Option<Box<dyn RigControl>>, String> {
    #[cfg(not(feature = "icom"))]
    let _ = icom;
    if !t.rigctld.is_empty() {
        return Ok(Some(Box::new(open_rigctld(&t.rigctld)?)));
    }
    #[cfg(feature = "icom")]
    if let Some(r) = icom {
        return Ok(Some(Box::new(r.rig())));
    }
    Ok(None)
}

/// The thread reading an audio source: it hands each chunk to `on_chunk` until stopped, or
/// until the source fails or ends, when it calls `on_end` with why.
pub struct AudioThread {
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<()>,
    describe: String,
}

impl AudioThread {
    pub fn spawn(
        mut src: Box<dyn AudioSource>,
        mut on_chunk: impl FnMut(AudioChunk) + Send + 'static,
        on_end: impl FnOnce(String) + Send + 'static,
    ) -> AudioThread {
        let describe = src.describe();
        let stop = Arc::new(AtomicBool::new(false));
        let (done_tx, done) = mpsc::channel();
        let stopped = stop.clone();
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                let why = loop {
                    if stopped.load(Ordering::SeqCst) {
                        break None;
                    }
                    match src.next_chunk() {
                        Ok(Some(c)) if c.samples.is_empty() => {}
                        Ok(Some(c)) => on_chunk(c),
                        Ok(None) => break Some("the audio ended".to_string()),
                        Err(e) => break Some(e.to_string()),
                    }
                };
                drop(src);
                let _ = done_tx.send(());
                if let (Some(why), false) = (why, stopped.load(Ordering::SeqCst)) {
                    on_end(why);
                }
            })
            .expect("spawn audio thread");
        AudioThread { stop, done, describe }
    }

    pub fn describe(&self) -> &str {
        &self.describe
    }

    /// Stop reading and close the source. Waits up to 2 s for a source that is slow to return;
    /// after that the thread is left to finish by itself.
    pub fn stop(self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.done.recv_timeout(Duration::from_secs(2));
    }
}
