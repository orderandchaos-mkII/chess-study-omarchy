//! Resampling, RMS peak metering, and explicit typed `AudioRecorder` state machine.
//!
//! Live PipeWire/ALSA capture plugs in via `CaptureBackend` (e.g. a `cpal`
//! backend in the desktop shell), while the core buffering, 32 MiB cap, single-
//! session lock, atomic WAV finalization, and orphan cleanup stay pure Rust and
//! deterministically testable without audio hardware.

use crate::{MAX_MONO_SAMPLES, TARGET_SAMPLE_RATE, is_valid_recording_id, wav};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

/// Explicit state machine for a voice-note recording session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RecorderState {
    Idle,
    Recording {
        recording_id: String,
        path: PathBuf,
        sample_count: usize,
        level: f32,
    },
    Finalizing,
    Ready {
        recording_id: String,
        path: PathBuf,
        duration_secs: f64,
        bytes: usize,
    },
    Error {
        message: String,
    },
}

/// Active capture stream handle returned by a `CaptureBackend`.
pub trait CaptureHandle: Send {
    fn stop(self: Box<Self>);
}

/// Callback receiving interleaved `f32` samples, sample rate (Hz), and channel count.
pub type ChunkCallback = Box<dyn FnMut(&[f32], u32, u16) + Send + 'static>;

/// Platform audio input backend (PipeWire/ALSA via `cpal`, or test mock).
pub trait CaptureBackend {
    fn list_input_devices(&self) -> Result<Vec<String>, String>;
    fn start_capture(
        &mut self,
        device_name: Option<&str>,
        on_chunk: ChunkCallback,
    ) -> Result<Box<dyn CaptureHandle>, String>;
}

/// Downmixes interleaved `f32` audio (`-1.0..=1.0`) to mono and linearly
/// resamples to 16 kHz signed 16-bit PCM.
pub fn resample_to_16k_mono(interleaved: &[f32], sample_rate: u32, channels: u16) -> Vec<i16> {
    let ch = usize::from(channels);
    if interleaved.is_empty() || sample_rate == 0 || ch == 0 {
        return Vec::new();
    }
    let frames = interleaved.len() / ch;
    if frames == 0 {
        return Vec::new();
    }
    let mut mono = Vec::with_capacity(frames);
    let inv_ch = 1.0 / ch as f32;
    for frame in interleaved.chunks_exact(ch) {
        let mut sum = 0.0f32;
        for &sample in frame {
            if sample.is_finite() {
                sum += sample.clamp(-1.0, 1.0);
            }
        }
        mono.push((sum * inv_ch).clamp(-1.0, 1.0));
    }

    let to_i16 = |x: f32| -> i16 {
        let scaled = (f64::from(x.clamp(-1.0, 1.0)) * f64::from(i16::MAX)).round();
        scaled.clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
    };

    if sample_rate == TARGET_SAMPLE_RATE {
        return mono.into_iter().map(to_i16).collect();
    }

    let ratio = f64::from(sample_rate) / f64::from(TARGET_SAMPLE_RATE);
    // Boxcar-average integer downsampling (e.g. 48 kHz -> 16 kHz) to attenuate aliasing.
    if sample_rate > TARGET_SAMPLE_RATE && sample_rate.is_multiple_of(TARGET_SAMPLE_RATE) {
        let factor = (sample_rate / TARGET_SAMPLE_RATE) as usize;
        let out_len = frames.div_ceil(factor);
        let mut out = Vec::with_capacity(out_len);
        for chunk in mono.chunks(factor) {
            let avg = chunk.iter().copied().sum::<f32>() / chunk.len() as f32;
            out.push(to_i16(avg));
        }
        return out;
    }
    let out_len = ((frames as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = (src_pos.floor() as usize).min(frames - 1);
        let frac = (src_pos - idx as f64) as f32;
        let a = mono[idx];
        let b = mono[(idx + 1).min(frames - 1)];
        out.push(to_i16(a + (b - a) * frac));
    }
    out
}

/// Computes normalized RMS level in `0.0..=1.0` for UI waveform/level meters.
pub fn rms_level(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let norm = f64::from(s) / f64::from(i16::MAX);
            norm * norm
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt().clamp(0.0, 1.0) as f32
}

/// Single-session voice-note recorder enforcing state transitions, the 32 MiB
/// cap, atomic WAV writes, and cleanup of superseded unrevealed recordings.
pub struct AudioRecorder {
    audio_dir: PathBuf,
    state: RecorderState,
    buffer: Vec<i16>,
    unrevealed: Option<PathBuf>,
    max_samples: usize,
}

impl AudioRecorder {
    pub fn new(audio_dir: PathBuf) -> Self {
        Self {
            audio_dir,
            state: RecorderState::Idle,
            buffer: Vec::new(),
            unrevealed: None,
            max_samples: MAX_MONO_SAMPLES,
        }
    }

    #[cfg(test)]
    fn with_max_samples(audio_dir: PathBuf, max_samples: usize) -> Self {
        Self {
            audio_dir,
            state: RecorderState::Idle,
            buffer: Vec::new(),
            unrevealed: None,
            max_samples,
        }
    }

    pub fn state(&self) -> &RecorderState {
        &self.state
    }

    /// Starts a new recording session. Rejects double-start if a recording is
    /// already active or finalizing.
    pub fn start(&mut self, recording_id: &str) -> Result<PathBuf, String> {
        if matches!(
            self.state,
            RecorderState::Recording { .. } | RecorderState::Finalizing
        ) {
            return Err("A recording is already in progress.".into());
        }
        if !is_valid_recording_id(recording_id) {
            return Err(format!("Invalid recording id '{recording_id}'."));
        }
        let path = self.audio_dir.join(recording_id);
        self.buffer.clear();
        self.state = RecorderState::Recording {
            recording_id: recording_id.to_string(),
            path: path.clone(),
            sample_count: 0,
            level: 0.0,
        };
        Ok(path)
    }

    /// Appends raw interleaved input samples, resampled to 16 kHz mono PCM16.
    /// Returns the chunk's RMS level in `0.0..=1.0`.
    pub fn push_f32(
        &mut self,
        interleaved: &[f32],
        sample_rate: u32,
        channels: u16,
    ) -> Result<f32, String> {
        if !matches!(self.state, RecorderState::Recording { .. }) {
            return Err("Recorder is not active.".into());
        }
        let ch = usize::from(channels);
        if interleaved.is_empty() || sample_rate == 0 || ch == 0 {
            return self.push_pcm16(&[]);
        }
        let frames = interleaved.len() / ch;
        let estimated =
            ((frames as f64) * f64::from(TARGET_SAMPLE_RATE) / f64::from(sample_rate)).ceil();
        let remaining = self.max_samples.saturating_sub(self.buffer.len());
        if !estimated.is_finite() || estimated > (remaining as f64) + 1.0 {
            self.buffer = Vec::new();
            let msg = "Recording exceeded the 32 MiB safety limit.".to_string();
            self.state = RecorderState::Error {
                message: msg.clone(),
            };
            return Err(msg);
        }
        let converted = resample_to_16k_mono(interleaved, sample_rate, channels);
        self.push_pcm16(&converted)
    }

    /// Appends already-resampled 16 kHz mono PCM16 samples.
    pub fn push_pcm16(&mut self, samples: &[i16]) -> Result<f32, String> {
        if !matches!(self.state, RecorderState::Recording { .. }) {
            return Err("Recorder is not active.".into());
        }
        if samples.is_empty() {
            return Ok(match self.state {
                RecorderState::Recording { level, .. } => level,
                _ => 0.0,
            });
        }
        if self.buffer.len().saturating_add(samples.len()) > self.max_samples {
            self.buffer = Vec::new();
            let msg = "Recording exceeded the 32 MiB safety limit.".to_string();
            self.state = RecorderState::Error {
                message: msg.clone(),
            };
            return Err(msg);
        }
        self.buffer.extend_from_slice(samples);
        let level = rms_level(samples);
        if let RecorderState::Recording {
            sample_count,
            level: slot,
            ..
        } = &mut self.state
        {
            *sample_count = self.buffer.len();
            *slot = level;
        }
        Ok(level)
    }

    /// Finalizes the active recording atomically to disk. If a previous
    /// unrevealed recording exists for this turn, it is deleted after the new
    /// file succeeds so the user never loses their take on a write failure.
    pub fn stop(&mut self) -> Result<RecorderState, String> {
        let prev = std::mem::replace(&mut self.state, RecorderState::Finalizing);
        let RecorderState::Recording {
            recording_id, path, ..
        } = prev
        else {
            self.state = prev;
            return Err("No active recording to stop.".into());
        };
        if self.buffer.is_empty() {
            let msg = "Recording contains no audio samples.".to_string();
            self.state = RecorderState::Error {
                message: msg.clone(),
            };
            return Err(msg);
        }
        match wav::write_wav_atomic(&path, TARGET_SAMPLE_RATE, 1, &self.buffer) {
            Ok(bytes) => {
                let sample_count = self.buffer.len();
                self.buffer = Vec::new();
                if let Some(old) = self.unrevealed.replace(path.clone())
                    && old != path
                {
                    let _ = fs::remove_file(old);
                }
                let duration_secs = sample_count as f64 / f64::from(TARGET_SAMPLE_RATE);
                let ready = RecorderState::Ready {
                    recording_id,
                    path,
                    duration_secs,
                    bytes,
                };
                self.state = ready.clone();
                Ok(ready)
            }
            Err(message) => {
                // Keep `self.buffer` intact on transient write failure so the caller can retry or inspect.
                self.state = RecorderState::Error {
                    message: message.clone(),
                };
                Err(message)
            }
        }
    }

    /// Cancels an active recording without writing a WAV file.
    pub fn cancel(&mut self) {
        self.buffer = Vec::new();
        if matches!(
            self.state,
            RecorderState::Recording { .. } | RecorderState::Error { .. }
        ) {
            self.state = RecorderState::Idle;
        }
    }

    /// Marks the current ready WAV as permanently attached/revealed so future
    /// recordings will not delete it.
    pub fn commit_revealed(&mut self) {
        if matches!(self.state, RecorderState::Ready { .. }) {
            self.unrevealed = None;
            self.state = RecorderState::Idle;
        }
    }

    /// Deletes any unrevealed WAV left over (e.g. if the user cancels a turn).
    pub fn discard_unrevealed(&mut self) {
        if let Some(old) = self.unrevealed.take() {
            let _ = fs::remove_file(old);
        }
        self.buffer = Vec::new();
        self.state = RecorderState::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir(label: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "chess-audio-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resamples_48khz_stereo_to_16khz_mono_and_handles_nans() {
        // 4800 stereo frames at 48 kHz = 0.1 s -> 1600 mono samples at 16 kHz.
        let mut stereo = Vec::with_capacity(4800 * 2);
        for _ in 0..4800 {
            stereo.push(0.5);
            stereo.push(-0.1);
        }
        stereo[0] = f32::NAN;
        let out = resample_to_16k_mono(&stereo, 48_000, 2);
        assert_eq!(out.len(), 1600);
        // Expected steady-state average: (0.5 + -0.1) / 2 = 0.2 -> ~6553.
        assert!((out[800] - 6553).abs() <= 2, "got {}", out[800]);
        let level = rms_level(&out);
        assert!((level - 0.2).abs() < 0.01, "got rms {level}");
    }

    #[test]
    fn recorder_guards_double_start_and_cleans_superseded_unrevealed_wav() {
        let dir = temp_dir("fsm");
        let mut rec = AudioRecorder::new(dir.clone());
        let p1 = rec.start("take-1.wav").unwrap();
        // Double start must be rejected.
        assert!(rec.start("take-2.wav").is_err());

        rec.push_pcm16(&[1000i16; 1600]).unwrap();
        let ready1 = rec.stop().unwrap();
        assert!(matches!(ready1, RecorderState::Ready { .. }));
        assert!(p1.exists());

        // Re-recording before reveal replaces and removes take-1.wav.
        let p2 = rec.start("take-2.wav").unwrap();
        rec.push_pcm16(&[2000i16; 3200]).unwrap();
        rec.stop().unwrap();
        assert!(!p1.exists(), "superseded unrevealed WAV should be deleted");
        assert!(p2.exists());

        // Once committed/revealed, a later take leaves take-2.wav intact.
        rec.commit_revealed();
        let p3 = rec.start("take-3.wav").unwrap();
        rec.push_pcm16(&[500i16; 800]).unwrap();
        rec.stop().unwrap();
        assert!(p2.exists(), "revealed WAV must not be deleted");
        assert!(p3.exists());

        rec.discard_unrevealed();
        assert!(!p3.exists());
        assert!(p2.exists());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recorder_enforces_sample_cap_and_transitions_to_error() {
        let dir = temp_dir("cap");
        let mut rec = AudioRecorder::with_max_samples(dir.clone(), 100);
        rec.start("bounded.wav").unwrap();
        rec.push_pcm16(&[1i16; 60]).unwrap();
        let err = rec.push_pcm16(&[1i16; 60]).unwrap_err();
        assert!(err.contains("32 MiB"));
        assert!(matches!(rec.state(), RecorderState::Error { .. }));
        assert!(rec.stop().is_err());
        rec.cancel();
        assert_eq!(rec.state(), &RecorderState::Idle);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn commit_revealed_ignored_while_recording_and_empty_push_preserves_rms() {
        let dir = temp_dir("reveal_guard");
        let mut rec = AudioRecorder::new(dir.clone());
        let p1 = rec.start("first.wav").unwrap();
        rec.push_pcm16(&[4000i16; 400]).unwrap();
        let level_of = |r: &AudioRecorder| match r.state() {
            RecorderState::Recording { level, .. } => *level,
            other => panic!("expected Recording state, got {other:?}"),
        };
        let rms_before = level_of(&rec);
        rec.push_pcm16(&[]).unwrap();
        assert_eq!(level_of(&rec), rms_before);
        rec.stop().unwrap();
        assert!(p1.exists());

        // Start a second recording and call commit_revealed() *during* Recording —
        // must NOT protect `first.wav` from cleanup when second recording finishes.
        let p2 = rec.start("second.wav").unwrap();
        rec.commit_revealed();
        rec.push_pcm16(&[500i16; 400]).unwrap();
        rec.stop().unwrap();
        assert!(
            !p1.exists(),
            "commit_revealed must only apply in Ready state"
        );
        assert!(p2.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
