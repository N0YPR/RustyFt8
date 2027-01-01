// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Running a [`TxScheduler`] against a real clock.

use super::{TxEvent, TxScheduler};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The system clock as Unix seconds. Pass a corrected clock instead where one is available:
/// FT8 needs UTC to a fraction of a second.
pub fn system_time() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Instructions for a running scheduler.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TxCommand {
    /// Stop the current transmission now (see [`TxScheduler::halt`]).
    Halt,
    /// Start or stop a tone at `freq` Hz (see [`TxScheduler::tone`]).
    Tone { on: bool, freq: f32 },
    /// Change the output level (see [`TxScheduler::set_level`]).
    Level(f32),
}

/// A [`TxScheduler`] ticking on its own thread. Shareable between threads (`Sync`).
///
/// It sleeps until the scheduler next has something to do, checking at least every 20 ms so a
/// [`halt`](Self::halt) takes effect at once. Dropping the runner stops the thread, and the
/// scheduler's own drop unkeys the transmitter.
pub struct TxRunner {
    commands: Option<Sender<TxCommand>>,
    events: Mutex<Receiver<TxEvent>>,
    thread: Option<JoinHandle<()>>,
}

impl TxRunner {
    /// Start ticking `scheduler`, reading the time from `clock` (corrected UTC, Unix seconds).
    pub fn spawn(mut scheduler: TxScheduler, clock: impl Fn() -> f64 + Send + 'static) -> TxRunner {
        let (cmd_tx, cmd_rx) = mpsc::channel::<TxCommand>();
        let (ev_tx, ev_rx) = mpsc::channel::<TxEvent>();
        let thread = std::thread::Builder::new()
            .name("tx".into())
            .spawn(move || loop {
                let now = clock();
                let wait = (scheduler.next_due(now) - now).clamp(0.0, 0.02);
                let events = match cmd_rx.recv_timeout(Duration::from_secs_f64(wait)) {
                    Ok(TxCommand::Halt) => scheduler.halt(),
                    Ok(TxCommand::Tone { on, freq }) => scheduler.tone(on, freq, clock()),
                    Ok(TxCommand::Level(level)) => match scheduler.set_level(level, clock()) {
                        Ok(()) => Vec::new(),
                        Err(error) => vec![TxEvent::Failed { slot_start: clock(), error }],
                    },
                    Err(RecvTimeoutError::Timeout) => scheduler.tick(clock()),
                    Err(RecvTimeoutError::Disconnected) => return, // dropping `scheduler` unkeys
                };
                for e in events {
                    let _ = ev_tx.send(e);
                }
            })
            .expect("spawn tx thread");
        TxRunner { commands: Some(cmd_tx), events: Mutex::new(ev_rx), thread: Some(thread) }
    }

    /// Stop the current transmission now.
    pub fn halt(&self) {
        if let Some(c) = &self.commands {
            let _ = c.send(TxCommand::Halt);
        }
    }

    /// Start or stop a tone at `freq` Hz.
    pub fn tone(&self, on: bool, freq: f32) {
        if let Some(c) = &self.commands {
            let _ = c.send(TxCommand::Tone { on, freq });
        }
    }

    /// Change the output level, fraction of full scale (at once for a tone going out).
    pub fn set_level(&self, level: f32) {
        if let Some(c) = &self.commands {
            let _ = c.send(TxCommand::Level(level));
        }
    }

    /// Events so far, without waiting.
    pub fn events(&self) -> Vec<TxEvent> {
        self.events.lock().unwrap().try_iter().collect()
    }

    /// Wait up to `timeout` for the next event.
    pub fn next_event(&self, timeout: Duration) -> Option<TxEvent> {
        self.events.lock().unwrap().recv_timeout(timeout).ok()
    }
}

impl Drop for TxRunner {
    fn drop(&mut self) {
        self.commands.take(); // disconnects the channel: the thread drops the scheduler and exits
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
