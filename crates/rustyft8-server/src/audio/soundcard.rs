// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio from a sound card, via [`cpal`].
//!
//! This is how WSJT-X gets audio in the usual case: a rig's USB codec, an outboard interface,
//! or a virtual cable fed by SDR software all appear as ordinary input devices. The device is
//! opened at whatever rate and format it prefers, then converted to the mono 12 kHz `f32` the
//! decoders want.
//!
//! The callback runs on a realtime audio thread, so it does the minimum - convert, resample and
//! push to a queue - and [`SoundCardSource::next_chunk`] does the waiting on the caller's thread.
//!
//! [`SoundCardSink`] is the transmit side: it plays 12 kHz audio out of an output device (the
//! rig's USB codec), converted to the device's own rate.

use super::{AudioChunk, AudioError, AudioSink, AudioSource, Resampler};
use std::collections::VecDeque;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Which channel of a multi-channel device to take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Channel {
    #[default]
    Left,
    Right,
    /// The average of all channels.
    Mono,
}

/// An input device the user can choose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub name: String,
    /// True for the host's default input.
    pub is_default: bool,
}

/// List the available input devices, for a UI to offer.
pub fn input_devices() -> Result<Vec<DeviceInfo>, AudioError> {
    let host = cpal::default_host();
    let default = host.default_input_device().and_then(|d| device_name(&d).ok());
    let devices = host.input_devices().map_err(|e| AudioError::Open(e.to_string()))?;
    Ok(devices
        .filter_map(|d| device_name(&d).ok())
        .map(|name| DeviceInfo { is_default: Some(&name) == default.as_ref(), name })
        .collect())
}

/// List the available output devices, for a UI to offer as the transmit audio device.
pub fn output_devices() -> Result<Vec<DeviceInfo>, AudioError> {
    let host = cpal::default_host();
    let default = host.default_output_device().and_then(|d| device_name(&d).ok());
    let devices = host.output_devices().map_err(|e| AudioError::Open(e.to_string()))?;
    Ok(devices
        .filter_map(|d| device_name(&d).ok())
        .map(|name| DeviceInfo { is_default: Some(&name) == default.as_ref(), name })
        .collect())
}

/// Live audio from a sound card, converted to mono 12 kHz.
pub struct SoundCardSource {
    rx: Receiver<AudioChunk>,
    /// Kept alive for as long as we are reading: dropping it stops the capture.
    _stream: cpal::Stream,
    device_name: String,
    input_rate: u32,
    /// Set by the callback if the stream reports an error.
    error: Arc<Mutex<Option<String>>>,
}

impl SoundCardSource {
    /// Open an input device by name, or the host default when `name` is `None`.
    ///
    /// `channel` selects which channel of a stereo device to use (WSJT-X offers the same
    /// choice). Audio is delivered in chunks of roughly `chunk_ms` milliseconds.
    pub fn open(name: Option<&str>, channel: Channel, chunk_ms: u64) -> Result<Self, AudioError> {
        let host = cpal::default_host();
        let device = match name {
            Some(want) => host
                .input_devices()
                .map_err(|e| AudioError::Open(e.to_string()))?
                .find(|d| device_name(d).map(|n| n == want).unwrap_or(false))
                .ok_or_else(|| AudioError::Open(format!("no input device named {want:?}")))?,
            None => host
                .default_input_device()
                .ok_or_else(|| AudioError::Open("no default input device".into()))?,
        };
        let device_name = device_name(&device).unwrap_or_else(|_| "<unnamed>".into());
        let config = device
            .default_input_config()
            .map_err(|e| AudioError::Format(format!("{device_name}: {e}")))?;
        let input_rate = config.sample_rate();
        let channels = config.channels() as usize;
        let sample_format = config.sample_format();
        let stream_config: cpal::StreamConfig = config.into();

        let (tx, rx) = mpsc::channel::<AudioChunk>();
        let error = Arc::new(Mutex::new(None));
        let err_cb = {
            let error = error.clone();
            move |e: cpal::Error| {
                *error.lock().unwrap() = Some(e.to_string());
            }
        };

        // State owned by the audio callback.
        let mut resampler = Resampler::new(input_rate as f64, 12_000.0);
        let mut pending: Vec<f32> = Vec::new();
        let target = ((chunk_ms * 12_000 / 1000) as usize).max(1);
        // Timestamp from a sample count rather than the wall clock: the clock is read once, and
        // everything after is derived from how many samples have been produced, so jitter in
        // callback scheduling does not leak into the slot timing.
        let mut epoch: Option<f64> = None;
        let mut emitted: u64 = 0;

        let mut handle = move |input: &[f32]| {
            if epoch.is_none() {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0);
                // This callback's samples start `input.len()/channels` frames in the past.
                epoch = Some(now - (input.len() / channels) as f64 / input_rate as f64);
            }
            let mono = pick_channel(input, channels, channel);
            pending.extend(resampler.push(&mono));
            while pending.len() >= target {
                let rest = pending.split_off(target);
                let chunk = std::mem::replace(&mut pending, rest);
                let time = epoch.unwrap() + emitted as f64 / 12_000.0;
                emitted += chunk.len() as u64;
                // A full queue means the consumer has gone away; nothing useful to do here.
                let _ = tx.send(AudioChunk { samples: chunk, time });
            }
        };

        // Scale to the +-32768 convention the decoders use, whatever the device's format.
        let stream = match sample_format {
            cpal::SampleFormat::F32 => device.build_input_stream(
                stream_config,
                move |data: &[f32], _: &_| {
                    let v: Vec<f32> = data.iter().map(|s| s * 32768.0).collect();
                    handle(&v);
                },
                err_cb,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                stream_config,
                move |data: &[i16], _: &_| {
                    let v: Vec<f32> = data.iter().map(|&s| s as f32).collect();
                    handle(&v);
                },
                err_cb,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_input_stream(
                stream_config,
                move |data: &[u16], _: &_| {
                    let v: Vec<f32> = data.iter().map(|&s| s as f32 - 32768.0).collect();
                    handle(&v);
                },
                err_cb,
                None,
            ),
            other => {
                return Err(AudioError::Format(format!("{device_name}: unsupported format {other:?}")))
            }
        }
        .map_err(|e| AudioError::Open(format!("{device_name}: {e}")))?;

        stream.play().map_err(|e| AudioError::Stream(format!("{device_name}: {e}")))?;
        Ok(SoundCardSource { rx, _stream: stream, device_name, input_rate, error })
    }

    /// The device's own sample rate, before conversion to 12 kHz.
    pub fn input_rate(&self) -> u32 {
        self.input_rate
    }
}

impl AudioSource for SoundCardSource {
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, AudioError> {
        loop {
            if let Some(e) = self.error.lock().unwrap().take() {
                return Err(AudioError::Stream(format!("{}: {e}", self.device_name)));
            }
            match self.rx.try_recv() {
                Ok(chunk) => return Ok(Some(chunk)),
                // Nothing yet: wait briefly rather than spin, then re-check for errors.
                Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
                Err(TryRecvError::Disconnected) => return Ok(None),
            }
        }
    }

    fn describe(&self) -> String {
        format!("sound card {:?} at {} Hz -> 12 kHz", self.device_name, self.input_rate)
    }
}

/// Transmit audio out of a sound card.
///
/// The output stream runs from the moment the device is opened, playing silence when there is
/// nothing to send, so a transmission starts without the delay of opening a stream. Audio is
/// resampled from 12 kHz to the device's rate when [`play`](AudioSink::play) is called and
/// queued; the realtime callback only copies samples out of the queue, writing the same value
/// to every channel.
pub struct SoundCardSink {
    queue: Arc<Mutex<VecDeque<f32>>>,
    _stream: cpal::Stream,
    device_name: String,
    output_rate: u32,
    error: Arc<Mutex<Option<String>>>,
}

impl SoundCardSink {
    /// Open an output device by name, or the host default when `name` is `None`.
    pub fn open(name: Option<&str>) -> Result<Self, AudioError> {
        let host = cpal::default_host();
        let device = match name {
            Some(want) => host
                .output_devices()
                .map_err(|e| AudioError::Open(e.to_string()))?
                .find(|d| device_name(d).map(|n| n == want).unwrap_or(false))
                .ok_or_else(|| AudioError::Open(format!("no output device named {want:?}")))?,
            None => host
                .default_output_device()
                .ok_or_else(|| AudioError::Open("no default output device".into()))?,
        };
        let device_name = device_name(&device).unwrap_or_else(|_| "<unnamed>".into());
        let config = device
            .default_output_config()
            .map_err(|e| AudioError::Format(format!("{device_name}: {e}")))?;
        let output_rate = config.sample_rate();
        let channels = config.channels() as usize;
        let sample_format = config.sample_format();
        let stream_config: cpal::StreamConfig = config.into();

        let queue: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::new()));
        let error = Arc::new(Mutex::new(None));
        let err_cb = {
            let error = error.clone();
            move |e: cpal::Error| {
                *error.lock().unwrap() = Some(e.to_string());
            }
        };
        // Fill `frames` frames from the queue (silence once it runs dry), via `put(index, value)`.
        let fill = {
            let queue = queue.clone();
            move |frames: usize, put: &mut dyn FnMut(usize, f32)| {
                let mut q = queue.lock().unwrap();
                for f in 0..frames {
                    let v = q.pop_front().unwrap_or(0.0).clamp(-1.0, 1.0);
                    for c in 0..channels {
                        put(f * channels + c, v);
                    }
                }
            }
        };

        let stream = match sample_format {
            cpal::SampleFormat::F32 => device.build_output_stream(
                stream_config,
                move |data: &mut [f32], _: &_| fill(data.len() / channels, &mut |i, v| data[i] = v),
                err_cb,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream(
                stream_config,
                move |data: &mut [i16], _: &_| {
                    fill(data.len() / channels, &mut |i, v| data[i] = (v * 32767.0) as i16)
                },
                err_cb,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_output_stream(
                stream_config,
                move |data: &mut [u16], _: &_| {
                    fill(data.len() / channels, &mut |i, v| data[i] = (v * 32767.0 + 32768.0) as u16)
                },
                err_cb,
                None,
            ),
            other => {
                return Err(AudioError::Format(format!("{device_name}: unsupported format {other:?}")))
            }
        }
        .map_err(|e| AudioError::Open(format!("{device_name}: {e}")))?;
        stream.play().map_err(|e| AudioError::Stream(format!("{device_name}: {e}")))?;
        Ok(SoundCardSink { queue, _stream: stream, device_name, output_rate, error })
    }

    /// The device's own sample rate.
    pub fn output_rate(&self) -> u32 {
        self.output_rate
    }
}

impl AudioSink for SoundCardSink {
    fn play(&mut self, samples: Vec<f32>, _time: f64) -> Result<(), AudioError> {
        if let Some(e) = self.error.lock().unwrap().take() {
            return Err(AudioError::Stream(format!("{}: {e}", self.device_name)));
        }
        let mut r = Resampler::new(12_000.0, self.output_rate as f64);
        let mut out = r.push(&samples);
        out.extend(r.flush());
        let mut q = self.queue.lock().unwrap();
        q.clear();
        q.extend(out);
        Ok(())
    }

    fn stop(&mut self) {
        self.queue.lock().unwrap().clear();
    }

    fn is_playing(&self) -> bool {
        !self.queue.lock().unwrap().is_empty()
    }

    fn describe(&self) -> String {
        format!("sound card {:?} at {} Hz", self.device_name, self.output_rate)
    }
}

/// A device's human-readable name.
fn device_name(d: &cpal::Device) -> Result<String, AudioError> {
    d.description()
        .map(|desc| desc.name().to_string())
        .map_err(|e| AudioError::Open(e.to_string()))
}

/// Reduce interleaved multi-channel audio to one channel.
fn pick_channel(input: &[f32], channels: usize, which: Channel) -> Vec<f32> {
    if channels <= 1 {
        return input.to_vec();
    }
    match which {
        Channel::Left => input.iter().step_by(channels).copied().collect(),
        Channel::Right => input.iter().skip(1).step_by(channels).copied().collect(),
        Channel::Mono => input
            .chunks_exact(channels)
            .map(|f| f.iter().sum::<f32>() / channels as f32)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_selection() {
        // Two frames of stereo: (1,2) and (3,4).
        let stereo = [1.0, 2.0, 3.0, 4.0];
        assert_eq!(pick_channel(&stereo, 2, Channel::Left), vec![1.0, 3.0]);
        assert_eq!(pick_channel(&stereo, 2, Channel::Right), vec![2.0, 4.0]);
        assert_eq!(pick_channel(&stereo, 2, Channel::Mono), vec![1.5, 3.5]);
        // Mono input passes through whatever the setting.
        assert_eq!(pick_channel(&[5.0, 6.0], 1, Channel::Right), vec![5.0, 6.0]);
    }

    /// Enumerating devices must not panic, even with no sound card present (as in CI).
    #[test]
    fn listing_devices_is_safe() {
        match input_devices() {
            Ok(list) => {
                for d in &list {
                    assert!(!d.name.is_empty());
                }
                assert!(list.iter().filter(|d| d.is_default).count() <= 1);
            }
            Err(e) => println!("no audio hosts available ({e}), which is fine here"),
        }
    }
}
