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

fn valid_language(lang: &str) -> bool {
    !lang.is_empty()
        && lang.len() <= 16
        && lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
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
        for _ in 0..16 {
            let candidate = base.join(format!(
                "chess-whisper-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = fs::set_permissions(&candidate, fs::Permissions::from_mode(0o700));
                    }
                    return Ok(Self(candidate));
                }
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
    if !valid_language(language) {
        return Err(format!("Invalid Whisper language code '{language}'."));
    }

    let wav_bytes =
        fs::read(wav_path).map_err(|e| format!("failed to read audio for hashing: {e}"))?;
    let digest = Sha256::digest(&wav_bytes);
    let wav_sha256 = digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();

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
        .arg(&config.model)
        .arg("-f")
        .arg(wav_path)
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
        let stderr_tail = fs::read_to_string(&stderr_path)
            .unwrap_or_default()
            .trim()
            .chars()
            .take(400)
            .collect::<String>();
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

    let text = fs::read_to_string(&txt_path)
        .map_err(|e| format!("whisper-cli did not produce transcript output: {e}"))?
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
}
