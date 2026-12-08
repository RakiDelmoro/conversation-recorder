//! Bridge recorder. A session opens when VADNet reports human speech and a
//! receiver has announced itself; from then on every block is queued, speech
//! or not, until a minute of silence closes it. Nothing is analysed or dropped
//! inside an open session: the device is a pipe, not a filter.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use log::{error, info, warn};

use crate::config;
use crate::queue::SharedQueue;

const SAMPLE_RATE: u64 = 16_000;
const MAX_CHUNK: usize = 1600;

enum State {
    Idle,
    Active,
}

pub struct Recorder {
    state: State,
    input_samples: u64,
    session_id: u32,
    total_samples: u32,
    speech_run_ms: u32,
    silence_run_ms: u64,
    ring_silence_ms: u32,
    pre_roll: Vec<i16>,
    pre_roll_cap: usize,
    pre_roll_len: usize,
    pre_roll_pos: usize,
    pending: [i16; MAX_CHUNK],
    pending_len: usize,
    queue_failed: bool,
    queue_error_logged_ms: i64,
    host_ready: Arc<AtomicBool>,
    recording: Arc<AtomicBool>,
    ring_speech: Arc<AtomicBool>,
}

impl Recorder {
    pub fn new(
        recording: Arc<AtomicBool>,
        host_ready: Arc<AtomicBool>,
        ring_speech: Arc<AtomicBool>,
    ) -> anyhow::Result<Box<Self>> {
        let cap = config::PRE_ROLL_MS as usize * 16;
        let mut pre_roll = Vec::new();
        let pre_roll_cap = if pre_roll.try_reserve_exact(cap).is_ok() {
            pre_roll.resize(cap, 0);
            cap
        } else {
            error!("recorder: pre-roll allocation failed");
            0
        };

        Ok(Box::new(Self {
            state: State::Idle,
            input_samples: 0,
            session_id: 0,
            total_samples: 0,
            speech_run_ms: 0,
            silence_run_ms: 0,
            ring_silence_ms: 0,
            pre_roll,
            pre_roll_cap,
            pre_roll_len: 0,
            pre_roll_pos: 0,
            pending: [0; MAX_CHUNK],
            pending_len: 0,
            queue_failed: false,
            queue_error_logged_ms: i64::MIN / 2,
            host_ready,
            recording,
            ring_speech,
        }))
    }

    fn publish_led(&self) {
        let recording = matches!(self.state, State::Active);
        self.recording.store(recording, Ordering::Relaxed);
        self.ring_speech.store(
            recording && self.ring_silence_ms < config::RING_SPEECH_HOLD_MS,
            Ordering::Relaxed,
        );
    }

    fn now_ms(&self) -> i64 {
        (self.input_samples as i64) * 1000 / SAMPLE_RATE as i64
    }

    pub fn process(&mut self, pcm: &[i16], shared: &SharedQueue, speech: bool) {
        let block_ms = (pcm.len() as u32 * 1000 / SAMPLE_RATE as u32).max(1);

        if matches!(self.state, State::Idle) {
            self.push_pre_roll(pcm);
            self.speech_run_ms = if speech {
                self.speech_run_ms.saturating_add(block_ms)
            } else {
                0
            };

            if self.speech_run_ms >= config::MIN_SPEECH_MS {
                if !self.host_ready.load(Ordering::Relaxed) {
                    if self.now_ms() - self.queue_error_logged_ms >= 5_000 {
                        info!("recorder: speech detected but no receiver is ready; gate closed");
                        self.queue_error_logged_ms = self.now_ms();
                    }
                } else if self.open_session(shared) {
                    self.input_samples += pcm.len() as u64;
                    self.publish_led();
                    return;
                }
            }

            self.input_samples += pcm.len() as u64;
            self.publish_led();
            return;
        }

        if speech {
            self.silence_run_ms = 0;
            self.ring_silence_ms = 0;
        } else {
            self.silence_run_ms = self.silence_run_ms.saturating_add(block_ms as u64);
            self.ring_silence_ms = self.ring_silence_ms.saturating_add(block_ms);
        }

        if !self.emit_audio(pcm, shared) {
            self.recorder_end(1, shared);
            self.input_samples += pcm.len() as u64;
            self.publish_led();
            return;
        }

        if self.silence_run_ms >= config::SILENCE_TIMEOUT_MS {
            self.recorder_end(0, shared);
        }

        self.input_samples += pcm.len() as u64;
        self.publish_led();
    }

    /// Queues `START` and the pre-roll, which already holds the current block.
    /// Returns false while the session stays closed.
    fn open_session(&mut self, shared: &SharedQueue) -> bool {
        let mut id = unsafe { esp_idf_svc::sys::esp_random() };
        if id == 0 {
            id = 1;
        }
        let start_ms = (unsafe { esp_idf_svc::sys::esp_timer_get_time() } / 1000) as u32;

        if !shared.push_start(id, start_ms) {
            if self.now_ms() - self.queue_error_logged_ms >= 1_000 {
                error!("recorder: cannot queue session start");
                self.queue_error_logged_ms = self.now_ms();
            }
            return false;
        }

        self.state = State::Active;
        self.session_id = id;
        self.total_samples = 0;
        self.silence_run_ms = 0;
        self.ring_silence_ms = 0;
        self.speech_run_ms = 0;
        self.pending_len = 0;
        self.queue_failed = false;

        if !self.emit_pre_roll(shared) {
            self.recorder_end(1, shared);
            return false;
        }

        info!(
            "session 0x{:08x} started with {} ms pre-roll",
            self.session_id,
            self.pre_roll_len as u64 * 1000 / SAMPLE_RATE
        );
        true
    }

    fn push_pre_roll(&mut self, pcm: &[i16]) {
        let cap = self.pre_roll_cap;
        if cap == 0 {
            return;
        }
        for &s in pcm {
            if self.pre_roll_len < cap {
                let idx = (self.pre_roll_pos + self.pre_roll_len) % cap;
                self.pre_roll[idx] = s;
                self.pre_roll_len += 1;
            } else {
                self.pre_roll[self.pre_roll_pos] = s;
                self.pre_roll_pos = (self.pre_roll_pos + 1) % cap;
            }
        }
    }

    fn clear_pre_roll(&mut self) {
        self.pre_roll_len = 0;
        self.pre_roll_pos = 0;
    }

    fn emit_pre_roll(&mut self, shared: &SharedQueue) -> bool {
        let cap = self.pre_roll_cap;
        if cap == 0 || self.pre_roll_len == 0 {
            return true;
        }
        let total = self.pre_roll_len;
        let start = if total < cap { 0 } else { self.pre_roll_pos };
        let mut tmp = [0i16; MAX_CHUNK];
        let mut emitted = 0usize;
        while emitted < total {
            let idx = (start + emitted) % cap;
            let n = (total - emitted).min(MAX_CHUNK).min(cap - idx);
            tmp[..n].copy_from_slice(&self.pre_roll[idx..idx + n]);
            if !self.emit_audio(&tmp[..n], shared) {
                return false;
            }
            emitted += n;
        }
        true
    }

    fn emit_audio(&mut self, pcm: &[i16], shared: &SharedQueue) -> bool {
        let mut offset = 0usize;
        while offset < pcm.len() {
            let space = MAX_CHUNK - self.pending_len;
            let n = space.min(pcm.len() - offset);
            self.pending[self.pending_len..self.pending_len + n]
                .copy_from_slice(&pcm[offset..offset + n]);
            self.pending_len += n;
            offset += n;
            if self.pending_len == MAX_CHUNK && !self.flush_pending(shared) {
                return false;
            }
        }
        true
    }

    fn flush_pending(&mut self, shared: &SharedQueue) -> bool {
        if self.pending_len == 0 {
            return true;
        }
        if shared.push_audio(self.session_id, self.total_samples, &self.pending[..self.pending_len]) {
            self.total_samples += self.pending_len as u32;
            self.pending_len = 0;
            true
        } else {
            if self.now_ms() - self.queue_error_logged_ms >= 1_000 {
                error!("recorder: queue full: session 0x{:08x}", self.session_id);
                self.queue_error_logged_ms = self.now_ms();
            }
            self.pending_len = 0;
            self.queue_failed = true;
            false
        }
    }

    /// Closes the session. `push_audio` keeps one slot free, so `END` always
    /// fits and the receiver always learns where the recording stopped.
    fn recorder_end(&mut self, mut reason: u8, shared: &SharedQueue) {
        if !matches!(self.state, State::Active) {
            return;
        }
        self.state = State::Idle;

        if reason == 0 && !self.queue_failed && !self.flush_pending(shared) {
            reason = 1;
        }
        if reason != 0 || self.pending_len > 0 {
            warn!("recorder: dropping {} pending samples", self.pending_len);
        }

        if !shared.push_end(self.session_id, self.total_samples, reason) {
            error!("recorder: cannot queue session end");
        }
        info!(
            "recorder: session 0x{:08x} ended, {} samples ({} ms), reason {}",
            self.session_id,
            self.total_samples,
            self.total_samples as u64 * 1000 / SAMPLE_RATE,
            reason
        );

        self.speech_run_ms = 0;
        self.silence_run_ms = 0;
        self.ring_silence_ms = 0;
        self.pending_len = 0;
        self.queue_failed = false;
        self.clear_pre_roll();
        self.publish_led();
    }
}
