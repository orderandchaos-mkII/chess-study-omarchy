//! Pure-Rust PCM16 RIFF/WAVE encoder/decoder with atomic writes and size caps.

use crate::MAX_RECORDING_BYTES;
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

pub const CANONICAL_HEADER_BYTES: usize = 44;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WavData {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<i16>,
}

impl WavData {
    pub fn duration_secs(&self) -> f64 {
        if self.sample_rate == 0 || self.channels == 0 {
            return 0.0;
        }
        let frames = self.samples.len() / usize::from(self.channels);
        frames as f64 / f64::from(self.sample_rate)
    }
}

/// Encodes interleaved 16-bit signed PCM samples into a canonical 44-byte header WAV.
pub fn encode_wav_bytes(
    sample_rate: u32,
    channels: u16,
    samples: &[i16],
) -> Result<Vec<u8>, String> {
    if sample_rate == 0 {
        return Err("sample rate must be non-zero".into());
    }
    if channels == 0 {
        return Err("channel count must be non-zero".into());
    }
    if !samples.len().is_multiple_of(usize::from(channels)) {
        return Err("sample count is not aligned to channel count".into());
    }
    let data_bytes = samples
        .len()
        .checked_mul(2)
        .ok_or("recording size overflow")?;
    let total_bytes = CANONICAL_HEADER_BYTES
        .checked_add(data_bytes)
        .ok_or("recording size overflow")?;
    if total_bytes > MAX_RECORDING_BYTES {
        return Err(format!(
            "recording exceeds maximum size of {} MiB",
            MAX_RECORDING_BYTES / (1024 * 1024)
        ));
    }
    let riff_size = u32::try_from(total_bytes - 8).map_err(|_| "recording exceeds WAV limit")?;
    let data_size = u32::try_from(data_bytes).map_err(|_| "recording exceeds WAV limit")?;
    let block_align = channels.checked_mul(2).ok_or("channel count overflow")?;
    let byte_rate = sample_rate
        .checked_mul(u32::from(block_align))
        .ok_or("byte rate overflow")?;

    let mut out = Vec::with_capacity(total_bytes);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk length
    out.extend_from_slice(&1u16.to_le_bytes()); // AudioFormat = PCM (1)
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes()); // BitsPerSample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(out)
}

/// Atomically writes a PCM16 WAV file via a unique sibling `.tmp` file + rename.
pub fn write_wav_atomic(
    path: &Path,
    sample_rate: u32,
    channels: u16,
    samples: &[i16],
) -> Result<usize, String> {
    let data_bytes = samples
        .len()
        .checked_mul(2)
        .ok_or_else(|| "WAV sample count overflow".to_string())?;
    let total_bytes = CANONICAL_HEADER_BYTES
        .checked_add(data_bytes)
        .ok_or_else(|| "WAV file size overflow".to_string())?;
    if sample_rate == 0 || channels == 0 {
        return Err("WAV sample rate and channel count must be non-zero".into());
    }
    if total_bytes > MAX_RECORDING_BYTES {
        return Err("WAV recording exceeds 32 MiB limit".into());
    }
    let header = encode_wav_header(sample_rate, channels, data_bytes as u32)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| format!("failed to create audio dir: {e}"))?;

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let mut opened = None;
    for _ in 0..32 {
        let tmp_name = format!(
            ".tmp-{}-{}.wav",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let candidate = parent.join(tmp_name);
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => {
                opened = Some((candidate, file));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("failed to create temp WAV file: {e}")),
        }
    }
    let (tmp_path, file) =
        opened.ok_or_else(|| "failed to allocate unique temp WAV file".to_string())?;
    let write_res = (|| -> Result<(), String> {
        let mut writer = std::io::BufWriter::new(file);
        writer
            .write_all(&header)
            .map_err(|e| format!("failed to write WAV header: {e}"))?;
        for &sample in samples {
            writer
                .write_all(&sample.to_le_bytes())
                .map_err(|e| format!("failed to write WAV data: {e}"))?;
        }
        let file = writer
            .into_inner()
            .map_err(|e| format!("failed to flush WAV buffer: {}", e.error()))?;
        file.sync_all()
            .map_err(|e| format!("failed to flush WAV file: {e}"))?;
        drop(file);
        fs::rename(&tmp_path, path).map_err(|e| format!("failed to finalize WAV file: {e}"))?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res?;
    Ok(total_bytes)
}

fn encode_wav_header(sample_rate: u32, channels: u16, data_size: u32) -> Result<[u8; 44], String> {
    let block_align = channels
        .checked_mul(2)
        .ok_or_else(|| "WAV channel count overflow".to_string())?;
    let byte_rate = sample_rate
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| "WAV byte rate overflow".to_string())?;
    let riff_size = 36u32
        .checked_add(data_size)
        .ok_or_else(|| "WAV RIFF size overflow".to_string())?;
    let mut header = [0u8; 44];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&riff_size.to_le_bytes());
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&1u16.to_le_bytes());
    header[22..24].copy_from_slice(&channels.to_le_bytes());
    header[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    header[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    header[32..34].copy_from_slice(&block_align.to_le_bytes());
    header[34..36].copy_from_slice(&16u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&data_size.to_le_bytes());
    Ok(header)
}

/// Decodes a PCM16 RIFF/WAVE buffer, skipping optional non-PCM metadata chunks.
pub fn decode_wav_bytes(bytes: &[u8]) -> Result<WavData, String> {
    if bytes.len() > MAX_RECORDING_BYTES {
        return Err("WAV file exceeds 32 MiB limit".into());
    }
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a valid RIFF/WAVE file".into());
    }
    let mut offset = 12usize;
    let mut fmt: Option<(u16, u32)> = None;
    let mut data_slice: Option<&[u8]> = None;

    while offset + 8 <= bytes.len() {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_len = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .expect("4-byte slice"),
        ) as usize;
        offset += 8;
        let Some(end) = offset.checked_add(chunk_len) else {
            return Err("corrupt WAV chunk length".into());
        };
        if end > bytes.len() {
            return Err("truncated WAV chunk".into());
        }
        let body = &bytes[offset..end];
        if chunk_id == b"fmt " {
            if body.len() < 16 {
                return Err("truncated WAV fmt chunk".into());
            }
            let format_tag = u16::from_le_bytes([body[0], body[1]]);
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let sample_rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            if format_tag != 1 || bits != 16 {
                return Err(format!(
                    "unsupported WAV encoding (format={format_tag}, bits={bits}); expected 16-bit PCM"
                ));
            }
            if channels == 0 || sample_rate == 0 {
                return Err("invalid WAV channel count or sample rate".into());
            }
            fmt = Some((channels, sample_rate));
        } else if chunk_id == b"data" {
            data_slice = Some(body);
        }
        // RIFF chunks are word-aligned (padded with 1 byte if odd length).
        offset = end.saturating_add(chunk_len % 2);
    }

    let (channels, sample_rate) = fmt.ok_or("WAV file is missing fmt chunk")?;
    let raw = data_slice.ok_or("WAV file is missing data chunk")?;
    if !raw.len().is_multiple_of(2) {
        return Err("WAV data chunk has odd byte length".into());
    }
    let (pairs, _) = raw.as_chunks::<2>();
    let samples: Vec<i16> = pairs.iter().map(|&pair| i16::from_le_bytes(pair)).collect();
    if !samples.len().is_multiple_of(usize::from(channels)) {
        return Err("WAV sample count is not aligned to channel count".into());
    }
    Ok(WavData {
        sample_rate,
        channels,
        samples,
    })
}

/// Reads and validates a PCM16 WAV file from disk (enforcing the 32 MiB cap).
pub fn read_wav(path: &Path) -> Result<WavData, String> {
    use std::io::Read;
    let file = File::open(path).map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("failed to stat {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "WAV path is not a regular file: {}",
            path.display()
        ));
    }
    let limit = MAX_RECORDING_BYTES as u64;
    if meta.len() > limit {
        return Err("WAV file exceeds 32 MiB limit".into());
    }
    let mut bytes = Vec::with_capacity(meta.len().min(limit) as usize);
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    if bytes.len() > MAX_RECORDING_BYTES {
        return Err("WAV file exceeds 32 MiB limit".into());
    }
    decode_wav_bytes(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MAX_MONO_SAMPLES, TARGET_SAMPLE_RATE};

    #[test]
    fn round_trips_wav_samples_and_duration() {
        let dir = std::env::temp_dir().join(format!("chess-audio-wav-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("note.wav");
        let samples: Vec<i16> = (-8000..8000).collect();
        let written = write_wav_atomic(&path, TARGET_SAMPLE_RATE, 1, &samples).unwrap();
        assert_eq!(written, CANONICAL_HEADER_BYTES + samples.len() * 2);

        let decoded = read_wav(&path).unwrap();
        assert_eq!(decoded.sample_rate, TARGET_SAMPLE_RATE);
        assert_eq!(decoded.channels, 1);
        assert_eq!(decoded.samples, samples);
        assert!((decoded.duration_secs() - 1.0).abs() < 1e-6);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn skips_extra_riff_metadata_chunks() {
        let mut bytes = encode_wav_bytes(16_000, 1, &[123, -456, 789]).unwrap();
        // Splice a 5-byte odd-length JUNK chunk right before "data" (at offset 36).
        let junk = [b'J', b'U', b'N', b'K', 5, 0, 0, 0, 1, 2, 3, 4, 5, 0];
        bytes.splice(36..36, junk);
        let riff_len = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff_len.to_le_bytes());

        let decoded = decode_wav_bytes(&bytes).unwrap();
        assert_eq!(decoded.samples, vec![123, -456, 789]);
    }

    #[test]
    fn rejects_recordings_over_32_mib_cap() {
        let too_many = vec![0i16; MAX_MONO_SAMPLES + 1];
        let err = encode_wav_bytes(TARGET_SAMPLE_RATE, 1, &too_many).unwrap_err();
        assert!(err.contains("32 MiB"), "unexpected error: {err}");
    }
}
