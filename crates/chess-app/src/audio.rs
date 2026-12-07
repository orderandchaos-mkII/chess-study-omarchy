//! Live Linux audio playback & 16 kHz mono microphone capture backed by native
//! PipeWire (`pw-play`/`pw-record`), falling back cleanly to PulseAudio
//! (`paplay`/`parecord`) or ALSA (`aplay`/`arecord`) with zero extra Cargo
//! dependencies and automatic process cleanup on stop/drop.

use chess_audio::{
    AudioRecorder, CaptureBackend, CaptureHandle, ChunkCallback, RecorderState, TARGET_SAMPLE_RATE,
    synthesize_capture_tap, synthesize_move_tap, write_wav_atomic,
};
use std::{
    env, fs,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlayTool {
    PwPlay,
    Paplay,
    Aplay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecordTool {
    PwRecord,
    Parecord,
    Arecord,
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    for dir in [
        Path::new("/usr/bin"),
        Path::new("/usr/local/bin"),
        Path::new("/bin"),
    ] {
        let p = dir.join(name);
        if is_exec(&p) {
            return Some(p);
        }
    }
    let path_var = env::var_os("PATH")?;
    for seg in env::split_paths(&path_var) {
        if !seg.is_absolute() {
            continue;
        }
        let p = seg.join(name);
        if is_exec(&p) {
            return Some(p);
        }
    }
    None
}

fn is_exec(p: &Path) -> bool {
    fs::metadata(p)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
}

fn detect_play_tool() -> Option<(PlayTool, PathBuf)> {
    if let Some(p) = find_in_path("pw-play") {
        return Some((PlayTool::PwPlay, p));
    }
    if let Some(p) = find_in_path("paplay") {
        return Some((PlayTool::Paplay, p));
    }
    if let Some(p) = find_in_path("aplay") {
        return Some((PlayTool::Aplay, p));
    }
    None
}

fn detect_record_tool() -> Option<(RecordTool, PathBuf)> {
    if let Some(p) = find_in_path("pw-record") {
        return Some((RecordTool::PwRecord, p));
    }
    if let Some(p) = find_in_path("parecord") {
        return Some((RecordTool::Parecord, p));
    }
    if let Some(p) = find_in_path("arecord") {
        return Some((RecordTool::Arecord, p));
    }
    None
}

/// Human-readable status string shown in Preferences → Audio.
pub fn audio_backend_summary() -> String {
    let out = match detect_play_tool().map(|(t, _)| t) {
        Some(PlayTool::PwPlay) => "PipeWire (pw-play)",
        Some(PlayTool::Paplay) => "PulseAudio (paplay)",
        Some(PlayTool::Aplay) => "ALSA (aplay)",
        None => "No player found",
    };
    let inp = match detect_record_tool().map(|(t, _)| t) {
        Some(RecordTool::PwRecord) => "PipeWire (pw-record)",
        Some(RecordTool::Parecord) => "PulseAudio (parecord)",
        Some(RecordTool::Arecord) => "ALSA (arecord)",
        None => "No recorder found",
    };
    format!("Output: {out} · Input: {inp}")
}

/// Non-blocking move tap & WAV voice-note player.
pub struct AudioPlayer {
    tool: Option<(PlayTool, PathBuf)>,
    move_tap_wav: Option<PathBuf>,
    capture_tap_wav: Option<PathBuf>,
    active_voice: Arc<Mutex<Option<Child>>>,
    active_tap: Arc<Mutex<Option<Child>>>,
}

impl AudioPlayer {
    pub fn new(audio_dir: &Path) -> Self {
        let tool = detect_play_tool();
        let cache_dir = env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
            .map(|d| d.join("chess-study"))
            .unwrap_or_else(|| audio_dir.join(".taps"));
        let _ = fs::create_dir_all(&cache_dir);
        let move_path = cache_dir.join("move-tap.wav");
        let cap_path = cache_dir.join("capture-tap.wav");

        let ensure_wav = |path: PathBuf, samples: Vec<i16>| -> Option<PathBuf> {
            if path.is_file() {
                return Some(path);
            }
            write_wav_atomic(&path, 44_100, 1, &samples).ok()?;
            Some(path)
        };
        let move_tap_wav = ensure_wav(move_path, synthesize_move_tap(44_100));
        let capture_tap_wav = ensure_wav(cap_path, synthesize_capture_tap(44_100));

        Self {
            tool,
            move_tap_wav,
            capture_tap_wav,
            active_voice: Arc::new(Mutex::new(None)),
            active_tap: Arc::new(Mutex::new(None)),
        }
    }

    /// Plays the soft synthesized muted-wood move or capture tap asynchronously.
    pub fn play_move_tap(&self, is_capture: bool) {
        let Some((tool, ref exe)) = self.tool else {
            return;
        };
        let path = if is_capture {
            self.capture_tap_wav.as_ref()
        } else {
            self.move_tap_wav.as_ref()
        };
        let Some(path) = path.cloned() else {
            return;
        };
        spawn_play(tool, exe.clone(), path, Arc::clone(&self.active_tap));
    }

    /// Plays a saved WAV voice note asynchronously (replacing any prior voice playback).
    pub fn play_wav(&self, path: &Path) -> Result<(), String> {
        let Some((tool, ref exe)) = self.tool else {
            return Err(
                "No PipeWire/PulseAudio/ALSA player found (install pipewire-audio).".into(),
            );
        };
        if !path.is_file() {
            return Err(format!("Recording not found: {}", path.display()));
        }
        spawn_play(
            tool,
            exe.clone(),
            path.to_path_buf(),
            Arc::clone(&self.active_voice),
        );
        Ok(())
    }

    pub fn stop_all(&self) {
        kill_slot(&self.active_voice);
        kill_slot(&self.active_tap);
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop_all();
    }
}

fn spawn_play(tool: PlayTool, exe: PathBuf, path: PathBuf, slot: Arc<Mutex<Option<Child>>>) {
    kill_slot(&slot);
    let mut cmd = Command::new(exe);
    match tool {
        PlayTool::PwPlay => {
            cmd.arg("--").arg(&path);
        }
        PlayTool::Paplay => {
            cmd.arg("--").arg(&path);
        }
        PlayTool::Aplay => {
            cmd.arg("-q").arg("--").arg(&path);
        }
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Ok(child) = cmd.spawn() {
        let child_id = child.id();
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(child);
        }
        // Reap finished child without blocking the GTK main loop.
        thread::spawn(move || {
            loop {
                let done = {
                    let Ok(mut guard) = slot.lock() else {
                        break;
                    };
                    match guard.as_mut() {
                        Some(c) if c.id() == child_id => match c.try_wait() {
                            Ok(Some(_)) | Err(_) => {
                                *guard = None;
                                true
                            }
                            Ok(None) => false,
                        },
                        _ => true,
                    }
                };
                if done {
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(60));
            }
        });
    }
}

fn kill_slot(slot: &Arc<Mutex<Option<Child>>>) {
    if let Ok(mut guard) = slot.lock()
        && let Some(mut c) = guard.take()
    {
        let _ = c.kill();
        let _ = c.wait();
    }
}

// ── PipeWire / PulseAudio / ALSA CaptureBackend ──────────────────────────────

pub struct LinuxCaptureBackend;

struct ProcessCaptureHandle {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    reader: Option<JoinHandle<()>>,
}

impl CaptureHandle for ProcessCaptureHandle {
    fn stop(mut self: Box<Self>) {
        self.stop.store(true, Ordering::Relaxed);
        kill_slot(&self.child);
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ProcessCaptureHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        kill_slot(&self.child);
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
    }
}

impl CaptureBackend for LinuxCaptureBackend {
    fn list_input_devices(&self) -> Result<Vec<String>, String> {
        Ok(vec!["System default input".into()])
    }

    fn start_capture(
        &mut self,
        _device_name: Option<&str>,
        mut on_chunk: ChunkCallback,
    ) -> Result<Box<dyn CaptureHandle>, String> {
        let Some((tool, exe)) = detect_record_tool() else {
            return Err(
                "No microphone capture tool found (need pw-record, parecord, or arecord).".into(),
            );
        };
        let mut cmd = Command::new(exe);
        match tool {
            RecordTool::PwRecord => {
                cmd.args(["--raw", "--format=s16", "--rate=16000", "--channels=1", "-"]);
            }
            RecordTool::Parecord => {
                cmd.args(["--raw", "--format=s16le", "--rate=16000", "--channels=1"]);
            }
            RecordTool::Arecord => {
                cmd.args(["-q", "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1"]);
            }
        }
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed starting audio recorder: {e}"))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Recorder stdout unavailable".to_string())?;
        let child_slot = Arc::new(Mutex::new(Some(child)));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_r = Arc::clone(&stop);

        // ~20 Hz chunk reads (800 s16le samples = 1600 bytes = 50 ms at 16 kHz).
        let reader = thread::Builder::new()
            .name("chess-audio-cap".into())
            .spawn(move || {
                let mut raw = [0u8; 1600];
                let mut carry: Option<u8> = None;
                let mut f32_buf = Vec::with_capacity(800);
                while !stop_r.load(Ordering::Relaxed) {
                    let Ok(n) = stdout.read(&mut raw) else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    f32_buf.clear();
                    let mut idx = 0;
                    if let Some(lo) = carry.take() {
                        let s = i16::from_le_bytes([lo, raw[0]]);
                        f32_buf.push(f32::from(s) / f32::from(i16::MAX));
                        idx = 1;
                    }
                    while idx + 1 < n {
                        let s = i16::from_le_bytes([raw[idx], raw[idx + 1]]);
                        f32_buf.push(f32::from(s) / f32::from(i16::MAX));
                        idx += 2;
                    }
                    if idx < n {
                        carry = Some(raw[idx]);
                    }
                    if !f32_buf.is_empty() {
                        on_chunk(&f32_buf, TARGET_SAMPLE_RATE, 1);
                    }
                }
            })
            .map_err(|e| format!("Failed spawning capture thread: {e}"))?;

        Ok(Box::new(ProcessCaptureHandle {
            stop,
            child: child_slot,
            reader: Some(reader),
        }))
    }
}

/// High-level controller wrapping `AudioRecorder` + `LinuxCaptureBackend` for the GTK loop.
pub struct VoiceRecorderController {
    recorder: Arc<Mutex<AudioRecorder>>,
    backend: LinuxCaptureBackend,
    handle: Option<Box<dyn CaptureHandle>>,
}

impl VoiceRecorderController {
    pub fn new(audio_dir: PathBuf) -> Self {
        Self {
            recorder: Arc::new(Mutex::new(AudioRecorder::new(audio_dir))),
            backend: LinuxCaptureBackend,
            handle: None,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.handle.is_some()
    }

    pub fn start(&mut self, recording_id: &str) -> Result<PathBuf, String> {
        if self.handle.is_some() {
            return Err("A recording is already active.".into());
        }
        let path = {
            let mut rec = self
                .recorder
                .lock()
                .map_err(|_| "Recorder lock poisoned".to_string())?;
            rec.start(recording_id)?
        };
        let rec_cb = Arc::clone(&self.recorder);
        match self.backend.start_capture(
            None,
            Box::new(move |chunk, sr, ch| {
                if let Ok(mut rec) = rec_cb.lock() {
                    let _ = rec.push_f32(chunk, sr, ch);
                }
            }),
        ) {
            Ok(h) => {
                self.handle = Some(h);
                Ok(path)
            }
            Err(err) => {
                if let Ok(mut rec) = self.recorder.lock() {
                    rec.cancel();
                }
                Err(err)
            }
        }
    }

    pub fn stop(&mut self) -> Result<RecorderState, String> {
        if let Some(h) = self.handle.take() {
            h.stop();
        }
        let mut rec = self
            .recorder
            .lock()
            .map_err(|_| "Recorder lock poisoned".to_string())?;
        rec.stop()
    }

    pub fn cancel(&mut self) {
        if let Some(h) = self.handle.take() {
            h.stop();
        }
        if let Ok(mut rec) = self.recorder.lock() {
            rec.cancel();
        }
    }

    pub fn commit_revealed(&mut self) {
        if let Ok(mut rec) = self.recorder.lock() {
            rec.commit_revealed();
        }
    }

    pub fn discard_unrevealed(&mut self) {
        if let Ok(mut rec) = self.recorder.lock() {
            rec.discard_unrevealed();
        }
    }

    /// Snapshot of live `(is_recording, rms_level, elapsed_secs)` for the UI meter.
    pub fn poll_meter(&self) -> (bool, f32, f64) {
        let Ok(rec) = self.recorder.lock() else {
            return (false, 0.0, 0.0);
        };
        match rec.state() {
            RecorderState::Recording {
                sample_count,
                level,
                ..
            } => (
                true,
                *level,
                *sample_count as f64 / f64::from(TARGET_SAMPLE_RATE),
            ),
            _ => (false, 0.0, 0.0),
        }
    }
}

impl Drop for VoiceRecorderController {
    fn drop(&mut self) {
        self.cancel();
    }
}
