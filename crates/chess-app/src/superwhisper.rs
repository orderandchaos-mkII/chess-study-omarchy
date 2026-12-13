//! Integration with Omarchy's Superwhisper voice-to-text service (`superwhisper` CLI).
//!
//! Works seamlessly alongside Superwhisper's global hotkey & fcitx5 text commit:
//! - Detects whether `superwhisper` is installed on the host.
//! - Starts/stops/cancels dictation from inline microphone buttons on comment textareas.
//! - Waits asynchronously for transcription and avoids duplicating text when
//!   Superwhisper's own auto-paste / fcitx5 text commit already landed in the buffer.
//! - Provides a zero-config `superwhisper transcribe <wav>` fallback for saved voice notes.

use serde_json::Value as Json;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SuperwhisperStatus {
    pub ready: bool,
    pub phase: String,
    pub session_id: u64,
    pub toggle_shortcut: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DictationOutcome {
    pub text: Option<String>,
    pub cancelled: bool,
    pub error: Option<String>,
}

/// Locates the `superwhisper` CLI binary on Omarchy / Linux.
pub fn detect_superwhisper() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let local = home.join(".local/bin/superwhisper");
        if is_executable(&local) {
            return Some(local);
        }
    }
    for fixed in [
        "/opt/superwhisper/bin/superwhisper",
        "/usr/bin/superwhisper",
    ] {
        let p = PathBuf::from(fixed);
        if is_executable(&p) {
            return Some(p);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("superwhisper");
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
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

/// Queries `superwhisper status` without starting a recording.
pub fn query_status(exe: &Path) -> Result<SuperwhisperStatus, String> {
    let out = run_cmd(exe, &["status"], Duration::from_secs(4))?;
    parse_status_json(&out)
}

/// Starts a Superwhisper dictation session and returns the assigned `session_id`.
pub fn start_dictation(exe: &Path) -> Result<u64, String> {
    let out = run_cmd(exe, &["start"], Duration::from_secs(6))?;
    let st = parse_status_json(&out)?;
    if let Some(err) = st.last_error
        && (st.phase == "failed" || !st.ready)
    {
        return Err(err);
    }
    Ok(st.session_id)
}

/// Signals Superwhisper to stop recording and begin transcribing.
pub fn stop_dictation(exe: &Path) -> Result<(), String> {
    let _ = run_cmd(exe, &["stop"], Duration::from_secs(5))?;
    Ok(())
}

/// Cancels any active Superwhisper dictation cleanly.
pub fn cancel_dictation(exe: &Path) {
    let _ = run_cmd(exe, &["cancel"], Duration::from_secs(3));
}

/// Polls `superwhisper status` until the active session transitions out of recording
/// and finishes transcribing, then reads the resulting text via `superwhisper read`.
///
/// Works whether the user stopped dictation by clicking our Stop button OR by pressing
/// Superwhisper's global toggle shortcut.
pub fn watch_until_done(
    exe: &Path,
    mut session_id: u64,
    cancel: &AtomicBool,
    mut on_phase: impl FnMut(&str),
) -> Result<DictationOutcome, String> {
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut saw_transcribing = false;
    let mut last_phase = String::new();

    loop {
        if cancel.load(Ordering::Relaxed) {
            cancel_dictation(exe);
            return Ok(DictationOutcome {
                cancelled: true,
                ..Default::default()
            });
        }
        if Instant::now() >= deadline {
            return Err("Superwhisper timed out waiting for transcription.".into());
        }
        thread::sleep(Duration::from_millis(180));
        if cancel.load(Ordering::Relaxed) {
            cancel_dictation(exe);
            return Ok(DictationOutcome {
                cancelled: true,
                ..Default::default()
            });
        }

        let Ok(st) = query_status(exe) else {
            continue;
        };

        if session_id == 0 && st.session_id > 0 {
            session_id = st.session_id;
        }

        if st.phase != last_phase {
            last_phase = st.phase.clone();
            on_phase(&st.phase);
        }

        // Wait while still recording or processing our session.
        let active_phase = matches!(
            st.phase.as_str(),
            "recording" | "starting" | "warming" | "preparing" | "transcribing" | "processing"
        );
        if st.phase == "transcribing" || st.phase == "processing" {
            saw_transcribing = true;
        }
        if active_phase && (session_id == 0 || st.session_id == session_id) {
            continue;
        }

        if st.phase == "cancelled" {
            return Ok(DictationOutcome {
                cancelled: true,
                ..Default::default()
            });
        }
        if st.phase == "failed" {
            return Ok(DictationOutcome {
                error: st
                    .last_error
                    .or_else(|| Some("Superwhisper dictation failed.".into())),
                ..Default::default()
            });
        }

        // Transcription completed (phase == "idle" or "done" or session moved on).
        // Read the text via `superwhisper read`, falling back to the latest history item.
        if let Ok(raw_read) = run_cmd(exe, &["read"], Duration::from_secs(4))
            && let Some(outcome) = parse_read_json(&raw_read, session_id)
            && (outcome.text.is_some() || outcome.cancelled || outcome.error.is_some())
        {
            return Ok(outcome);
        }
        if saw_transcribing
            && let Ok(raw_hist) = run_cmd(
                exe,
                &["history", "list", "--limit", "1"],
                Duration::from_secs(4),
            )
            && let Some(text) = parse_latest_history_text(&raw_hist)
        {
            return Ok(DictationOutcome {
                text: Some(text),
                ..Default::default()
            });
        }
        return Ok(DictationOutcome::default());
    }
}

/// Transcribes an existing WAV file via `superwhisper transcribe <file>` without
/// auto-pasting into any focused window.
pub fn transcribe_file(exe: &Path, wav_path: &Path, cancel: &AtomicBool) -> Result<String, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Transcription cancelled".into());
    }
    let wav_str = wav_path
        .to_str()
        .ok_or_else(|| "Recording path is not valid UTF-8.".to_string())?;
    let mut child = Command::new(exe)
        .args(["transcribe", wav_str])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to start superwhisper: {e}"))?;

    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Transcription cancelled".into());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Superwhisper transcription timed out.".into());
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => thread::sleep(Duration::from_millis(80)),
            Err(e) => return Err(format!("Failed waiting for superwhisper: {e}")),
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("Failed reading superwhisper output: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !output.status.success() {
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        return Err(if msg.is_empty() {
            "Superwhisper transcription failed.".into()
        } else {
            msg
        });
    }
    extract_transcribe_text(&stdout)
        .ok_or_else(|| "Superwhisper returned an empty transcript.".into())
}

/// Returns `true` if `current_text` already appears to contain `dictated` compared to
/// `baseline` (for example, when Superwhisper's fcitx5 text commit or auto-paste
/// already inserted the dictated text into the focused textarea).
pub fn text_already_landed(baseline: &str, current_text: &str, dictated: &str) -> bool {
    let clean = normalize_ws(dictated);
    if clean.is_empty() {
        return true;
    }
    let cur = normalize_ws(current_text);
    let base = normalize_ws(baseline);
    if cur == base {
        return false;
    }
    if cur.matches(&clean).count() > base.matches(&clean).count() {
        return true;
    }
    // Strip trailing sentence punctuation in case cleanup differs slightly between live commit & read.
    let stripped = clean
        .trim_end_matches(['.', '!', '?', ',', ';', ':'])
        .trim();
    !stripped.is_empty() && cur.matches(stripped).count() > base.matches(stripped).count()
}

/// Formats `dictated` for insertion into a textarea at a given cursor prefix/suffix,
/// adding a clean separator space when adjacent text isn't whitespace.
pub fn format_insertion(before_cursor: &str, after_cursor: &str, dictated: &str) -> String {
    let trimmed = dictated.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let need_leading_space = before_cursor
        .chars()
        .last()
        .is_some_and(|c| !c.is_whitespace());
    let need_trailing_space = after_cursor
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace());
    let mut out = String::with_capacity(trimmed.len() + 2);
    if need_leading_space {
        out.push(' ');
    }
    out.push_str(trimmed);
    if need_trailing_space {
        out.push(' ');
    }
    out
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn run_cmd(exe: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to invoke superwhisper: {e}"))?;

    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Superwhisper command timed out.".into());
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => thread::sleep(Duration::from_millis(30)),
            Err(e) => return Err(format!("Failed waiting for superwhisper: {e}")),
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("Failed reading superwhisper output: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if !stderr.is_empty() {
            stderr
        } else {
            format!("superwhisper exited with status {}", out.status)
        });
    }
    Ok(stdout)
}

pub fn parse_status_json(raw: &str) -> Result<SuperwhisperStatus, String> {
    let v: Json = serde_json::from_str(raw.trim())
        .map_err(|e| format!("Invalid superwhisper status JSON: {e}"))?;
    let toggle_shortcut = v["shortcuts"]["toggle"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let last_error = v["error"]
        .as_str()
        .or_else(|| v["last"]["error"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let ready = v["ready"]
        .as_bool()
        .or_else(|| v["ok"].as_bool())
        .unwrap_or(false);
    Ok(SuperwhisperStatus {
        ready,
        phase: v["phase"].as_str().unwrap_or("idle").to_string(),
        session_id: v["session_id"].as_u64().unwrap_or(0),
        toggle_shortcut,
        last_error,
    })
}

pub fn parse_read_json(raw: &str, expected_session: u64) -> Option<DictationOutcome> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return None;
    }
    let Ok(v) = serde_json::from_str::<Json>(trimmed) else {
        return Some(DictationOutcome {
            text: Some(trimmed.to_string()),
            ..Default::default()
        });
    };
    if v.is_null() {
        return None;
    }
    if expected_session > 0
        && let Some(sid) = v["session_id"].as_u64()
        && sid != expected_session
    {
        return None;
    }
    if v["cancelled"].as_bool() == Some(true) {
        return Some(DictationOutcome {
            cancelled: true,
            ..Default::default()
        });
    }
    if let Some(err) = v["error"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(DictationOutcome {
            error: Some(err.to_string()),
            ..Default::default()
        });
    }
    let text = extract_text_from_json(&v);
    Some(DictationOutcome {
        text,
        ..Default::default()
    })
}

fn parse_latest_history_text(raw: &str) -> Option<String> {
    let v: Json = serde_json::from_str(raw.trim()).ok()?;
    let first = v["items"].as_array()?.first()?;
    extract_text_from_json(&first["metadata"]).or_else(|| extract_text_from_json(first))
}

fn extract_transcribe_text(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Json>(trimmed) {
        return extract_text_from_json(&v);
    }
    Some(trimmed.to_string())
}

fn extract_text_from_json(v: &Json) -> Option<String> {
    for key in ["result", "text", "llmResult", "rawResult", "transcript"] {
        if let Some(s) = v[key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
    }
    if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(s.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_and_read_payloads() {
        let st = parse_status_json(
            r#"{"ready":true,"phase":"recording","session_id":14,"shortcuts":{"toggle":"Ctrl+Alt+Space"},"last":null}"#,
        )
        .unwrap();
        assert!(st.ready);
        assert_eq!(st.phase, "recording");
        assert_eq!(st.session_id, 14);
        assert_eq!(st.toggle_shortcut.as_deref(), Some("Ctrl+Alt+Space"));

        let ok = parse_read_json(
            r#"{"session_id":14,"result":"Knight to f5 threatens g7."}"#,
            14,
        )
        .unwrap();
        assert_eq!(ok.text.as_deref(), Some("Knight to f5 threatens g7."));
        assert!(!ok.cancelled);

        let cancelled = parse_read_json(r#"{"cancelled":true,"session_id":14}"#, 14).unwrap();
        assert!(cancelled.cancelled);

        // Stale session is ignored.
        assert!(parse_read_json(r#"{"session_id":12,"result":"Old text"}"#, 14).is_none());
    }

    #[test]
    fn deduplicates_auto_pasted_text_and_formats_spacing() {
        assert!(text_already_landed(
            "Controls the center.",
            "Controls the center. Prepares Nf5.",
            "Prepares Nf5."
        ));
        assert!(text_already_landed(
            "Prepares Nf5.",
            "Prepares Nf5. Prepares Nf5.",
            "Prepares Nf5."
        ));
        assert!(!text_already_landed(
            "Controls the center.",
            "Controls the center.",
            "Prepares Nf5."
        ));
        assert_eq!(
            format_insertion("Controls d5.", "", "Targets f7."),
            " Targets f7."
        );
        assert_eq!(
            format_insertion("Controls d5. ", "", "Targets f7."),
            "Targets f7."
        );
        assert_eq!(
            format_insertion("", "Next idea", "First idea."),
            "First idea. "
        );
    }
}
