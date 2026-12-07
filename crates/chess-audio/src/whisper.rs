//! Optional on-device voice-note transcription via `whisper-cli` (`whisper.cpp`).
//!
//! Includes kill-on-drop subprocess guarding, `AtomicBool` cancellation, adaptive
//! timeout, file-redirected stderr (avoiding pipe deadlocks), and automatic temp
//! file cleanup.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WhisperConfig {
    pub executable: PathBuf,
    pub model: PathBuf,
    /// ISO language code such as `"en"`, `"es"`, or `"auto"`.
    pub language: String,
    pub threads: u32,
    #[serde(skip)]
    pub timeout_override: Option<Duration>,
}

impl WhisperConfig {
    pub fn new(executable: PathBuf, model: PathBuf, language: impl Into<String>) -> Self {
        Self {
            executable,
            model,
            language: language.into(),
            threads: 2,
            timeout_override: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transcript {
    pub text: String,
    pub language: String,
    pub elapsed_ms: u64,
    pub wav_sha256: String,
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Locates `whisper-cli` via `$CHESS_STUDY_WHISPER`, standard Arch/Linux/macOS
/// paths, and `PATH`.
pub fn detect_whisper() -> Option<PathBuf> {
    if let Some(override_path) = std::env::var_os("CHESS_STUDY_WHISPER") {
        let candidate = PathBuf::from(override_path);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    for fixed in [
        "/usr/bin/whisper-cli",
        "/usr/local/bin/whisper-cli",
        "/opt/homebrew/bin/whisper-cli",
    ] {
        let candidate = PathBuf::from(fixed);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join("whisper-cli");
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Scales the transcription deadline from recording duration:
/// `(duration * 6 + 120)` clamped to `180 s .. 24 h`.
pub fn compute_timeout(duration_secs: f64) -> Duration {
    let safe = if duration_secs.is_finite() && duration_secs > 0.0 {
        duration_secs
    } else {
        0.0
    };
    let secs = (safe * 6.0 + 120.0).clamp(180.0, 86_400.0);
    Duration::from_secs_f64(secs)
}

pub fn is_valid_language(lang: &str) -> bool {
    !lang.is_empty()
        && lang.len() <= 16
        && lang.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && !lang.ends_with('-')
        && lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn safe_cli_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_relative() && !path.starts_with(".") {
            Path::new(".").join(path)
        } else {
            path.to_path_buf()
        }
    })
}

fn hash_wav_bounded(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let limit = crate::MAX_RECORDING_BYTES as u64;
    let file = File::open(path).map_err(|e| format!("failed to read audio for hashing: {e}"))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("failed to stat audio for hashing: {e}"))?;
    if !meta.is_file() {
        return Err("Audio path is not a regular file.".into());
    }
    if meta.len() > limit {
        return Err("Audio file exceeds 32 MiB safety limit.".into());
    }
    let mut reader = file.take(limit + 1);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("failed to read audio for hashing: {e}"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > limit {
            return Err("Audio file exceeds 32 MiB safety limit.".into());
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn read_tail_lossy(path: &Path, max_bytes: u64, max_chars: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(max_bytes);
    if start > 0 && file.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    if file.take(max_bytes).read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let trimmed = text.trim();
    let count = trimmed.chars().count();
    if count <= max_chars {
        trimmed.to_string()
    } else {
        trimmed.chars().skip(count - max_chars).collect()
    }
}

fn read_bounded_utf8(path: &Path, max_bytes: u64) -> Result<String, String> {
    use std::io::Read;
    let file = File::open(path)
        .map_err(|e| format!("whisper-cli did not produce transcript output: {e}"))?;
    let mut buf = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read transcript output: {e}"))?;
    if buf.len() as u64 > max_bytes {
        return Err("whisper-cli transcript exceeded safety limit.".into());
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

struct ChildGuard(Option<Child>);
impl ChildGuard {
    fn as_mut(&mut self) -> &mut Child {
        self.0.as_mut().expect("child present")
    }
    fn disarm(&mut self) {
        self.0 = None;
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn create() -> Result<Self, String> {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let base = std::env::temp_dir();
        for _ in 0..64 {
            let candidate = base.join(format!(
                "chess-whisper-{}-{:x}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.subsec_nanos())
                    .unwrap_or(0),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&candidate) {
                Ok(()) => return Ok(Self(candidate)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("failed to create whisper temp dir: {e}")),
            }
        }
        Err("could not allocate temporary directory for transcription".into())
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs `whisper-cli` against `wav_path` with cancellation, timeout, and automatic
/// temp-file cleanup.
pub fn transcribe(
    config: &WhisperConfig,
    wav_path: &Path,
    duration_secs: f64,
    cancel: &AtomicBool,
) -> Result<Transcript, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Transcription cancelled.".into());
    }
    if !is_executable(&config.executable) {
        return Err(format!(
            "Whisper executable not found or not executable: {}",
            config.executable.display()
        ));
    }
    if !config.model.is_file() {
        return Err(format!(
            "Whisper model file not found: {}",
            config.model.display()
        ));
    }
    if !wav_path.is_file() {
        return Err(format!("Audio file not found: {}", wav_path.display()));
    }
    let language = config.language.trim();
    if !is_valid_language(language) {
        return Err(format!("Invalid Whisper language code '{language}'."));
    }

    let wav_sha256 = hash_wav_bounded(wav_path)?;
    let safe_model = safe_cli_path(&config.model);
    let safe_wav = safe_cli_path(wav_path);

    let work = TempDirGuard::create()?;
    let stem = work.0.join("out");
    let txt_path = work.0.join("out.txt");
    let stderr_path = work.0.join("stderr.log");
    let stderr_file =
        File::create(&stderr_path).map_err(|e| format!("failed to open stderr log: {e}"))?;

    let threads = config.threads.clamp(1, 16).to_string();
    let started = Instant::now();
    let timeout = config
        .timeout_override
        .unwrap_or_else(|| compute_timeout(duration_secs));

    let child = Command::new(&config.executable)
        .arg("-m")
        .arg(&safe_model)
        .arg("-f")
        .arg(&safe_wav)
        .arg("-l")
        .arg(language)
        .arg("-otxt")
        .arg("-nt")
        .arg("-t")
        .arg(&threads)
        .arg("-ng")
        .arg("-of")
        .arg(&stem)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .map_err(|e| format!("failed to launch whisper-cli: {e}"))?;

    let mut guard = ChildGuard(Some(child));
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Transcription cancelled.".into());
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "Transcription timed out after {} seconds.",
                timeout.as_secs()
            ));
        }
        match guard.as_mut().try_wait() {
            Ok(Some(status)) => {
                guard.disarm();
                break status;
            }
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(format!("failed waiting for whisper-cli: {e}")),
        }
    };

    if !status.success() {
        let stderr_tail = read_tail_lossy(&stderr_path, 8 * 1024, 400);
        let code = status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".into());
        return if stderr_tail.is_empty() {
            Err(format!("whisper-cli exited with status {code}."))
        } else {
            Err(format!(
                "whisper-cli exited with status {code}: {stderr_tail}"
            ))
        };
    }

    let text = read_bounded_utf8(&txt_path, 4 * 1024 * 1024)?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    Ok(Transcript {
        text,
        language: language.to_string(),
        elapsed_ms: started.elapsed().as_millis() as u64,
        wav_sha256,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::wav;
    use std::os::unix::fs::PermissionsExt;

    fn temp_fixture(label: &str, script_body: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "chess-whisper-test-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("mock-whisper.sh");
        fs::write(&script, format!("#!/bin/sh\n{script_body}\n")).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let model = dir.join("ggml-tiny.en.bin");
        fs::write(&model, b"mock-model").unwrap();
        let audio = dir.join("note.wav");
        wav::write_wav_atomic(&audio, 16_000, 1, &[0, 100, -100, 0]).unwrap();
        (dir, script, model, audio)
    }

    #[test]
    fn compute_timeout_clamps_expected_bounds() {
        assert_eq!(compute_timeout(0.0), Duration::from_secs(180));
        assert_eq!(compute_timeout(5.0), Duration::from_secs(180));
        assert_eq!(compute_timeout(60.0), Duration::from_secs(480));
        assert_eq!(compute_timeout(100_000.0), Duration::from_secs(86_400));
        assert_eq!(compute_timeout(f64::NAN), Duration::from_secs(180));
    }

    #[test]
    fn mock_whisper_success_and_whitespace_normalization() {
        let (dir, script, model, audio) = temp_fixture(
            "ok",
            r#"
out=""
while [ "$#" -gt 0 ]; do
  if [ "$1" = "-of" ]; then
    out="$2"
    shift 2
  else
    shift
  fi
done
printf "  Knight to f3 pressures e5.  \n\n  Castle next move. \n" > "${out}.txt"
"#,
        );
        let cfg = WhisperConfig::new(script, model, "en");
        let cancel = AtomicBool::new(false);
        let res = transcribe(&cfg, &audio, 3.0, &cancel).unwrap();
        assert_eq!(res.text, "Knight to f3 pressures e5. Castle next move.");
        assert_eq!(res.language, "en");
        assert_eq!(res.wav_sha256.len(), 64);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mock_whisper_reports_failure_stderr() {
        let (dir, script, model, audio) =
            temp_fixture("fail", "echo 'invalid ggml header' >&2\nexit 2");
        let cfg = WhisperConfig::new(script, model, "en");
        let err = transcribe(&cfg, &audio, 1.0, &AtomicBool::new(false)).unwrap_err();
        assert!(err.contains("status 2"));
        assert!(err.contains("invalid ggml header"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mock_whisper_cancels_promptly() {
        let (dir, script, model, audio) = temp_fixture("cancel", "sleep 10");
        let cfg = WhisperConfig::new(script, model, "en");
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let trigger = std::sync::Arc::clone(&cancel);
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            trigger.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        let err = transcribe(&cfg, &audio, 1.0, &cancel).unwrap_err();
        handle.join().unwrap();
        assert!(err.contains("cancelled"));
        assert!(started.elapsed() < Duration::from_secs(3));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mock_whisper_enforces_timeout() {
        let (dir, script, model, audio) = temp_fixture("timeout", "sleep 10");
        let mut cfg = WhisperConfig::new(script, model, "en");
        cfg.timeout_override = Some(Duration::from_millis(120));
        let started = Instant::now();
        let err = transcribe(&cfg, &audio, 1.0, &AtomicBool::new(false)).unwrap_err();
        assert!(err.contains("timed out"));
        assert!(started.elapsed() < Duration::from_secs(3));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn language_validator_rejects_option_injection_and_trailing_dash() {
        assert!(is_valid_language("en"));
        assert!(is_valid_language("pt-BR"));
        assert!(is_valid_language("auto"));
        assert!(!is_valid_language("-l"));
        assert!(!is_valid_language("--model"));
        assert!(!is_valid_language("en-"));
        assert!(!is_valid_language(""));
    }
}
