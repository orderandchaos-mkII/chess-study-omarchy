//! Audio notes, soft synthesized move placement sounds, and optional on-device
//! `whisper-cli` transcription for Chess Study.

pub mod capture;
pub mod sound;
pub mod wav;
pub mod whisper;

pub use capture::{
    AudioRecorder, CaptureBackend, CaptureHandle, ChunkCallback, RecorderState,
    resample_to_16k_mono, rms_level,
};
pub use sound::{synthesize_capture_tap, synthesize_move_tap};
pub use wav::{WavData, decode_wav_bytes, encode_wav_bytes, read_wav, write_wav_atomic};
pub use whisper::{
    Transcript, WhisperConfig, compute_timeout, detect_whisper, is_valid_language, transcribe,
};

/// Target sample rate for stored voice notes (matches Whisper's native rate).
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Maximum WAV file size permitted per recorded voice note (32 MiB).
pub const MAX_RECORDING_BYTES: usize = 32 * 1024 * 1024;

/// Maximum PCM16 mono sample count that fits inside `MAX_RECORDING_BYTES`
/// alongside the 44-byte canonical RIFF/WAVE header (~17.4 minutes at 16 kHz).
pub const MAX_MONO_SAMPLES: usize = (MAX_RECORDING_BYTES - wav::CANONICAL_HEADER_BYTES) / 2;

/// Validates a voice-note recording filename (`[a-zA-Z0-9._-]+.wav`, no traversal).
pub fn is_valid_recording_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.ends_with(".wav")
        && !id.starts_with('.')
        && !id.starts_with('-')
        && !id.contains("..")
        && !id.contains('/')
        && !id.contains('\\')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_recording_ids_against_path_traversal() {
        assert!(is_valid_recording_id("note-0001_a.wav"));
        assert!(!is_valid_recording_id(""));
        assert!(!is_valid_recording_id(".hidden.wav"));
        assert!(!is_valid_recording_id("-flag.wav"));
        assert!(!is_valid_recording_id("../escape.wav"));
        assert!(!is_valid_recording_id("dir/note.wav"));
        assert!(!is_valid_recording_id("note.mp3"));
        assert!(!is_valid_recording_id("note with spaces.wav"));
    }
}
