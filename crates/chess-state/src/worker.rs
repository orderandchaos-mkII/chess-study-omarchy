//! Isolated warm-UCI background engine channels.
//!
//! Keeps interactive MultiPV analysis (`analyze`), vertical eval-bar updates
//! (`rail`), and Play-vs-Engine replies on independent warm `EngineSession`
//! workers with independent `AtomicBool` cancel flags and monotonic generation
//! IDs — eliminating cross-feature cancellation collisions.

use chess_core::engine::{self, EngineRequest, EngineResult, EngineSession};
use std::{
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread::{self, JoinHandle},
};

#[derive(Clone, Debug)]
pub enum EngineEvent {
    AnalyzeDone {
        generation: u64,
        result: Result<EngineResult, String>,
    },
    RailDone {
        generation: u64,
        turn: String,
        result: Result<EngineResult, String>,
    },
    PlayMoveDone {
        generation: u64,
        result: Result<EngineResult, String>,
    },
}

#[derive(Clone, Debug)]
struct Job {
    generation: u64,
    executable: PathBuf,
    request: EngineRequest,
    multipv: usize,
    turn: String,
}

struct Slot {
    pending: Option<Job>,
    active_cancel: Arc<AtomicBool>,
    shutdown: bool,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            pending: None,
            active_cancel: Arc::new(AtomicBool::new(false)),
            shutdown: false,
        }
    }
}

/// Single latest-wins background thread retaining a warm `EngineSession`.
struct EngineChannel {
    slot: Arc<(Mutex<Slot>, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

impl EngineChannel {
    fn spawn<F>(name: &str, emit: F) -> Self
    where
        F: Fn(Job, Result<EngineResult, String>) + Send + 'static,
    {
        let slot = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
        let slot_bg = Arc::clone(&slot);

        let handle = thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut session: Option<EngineSession> = None;
                let mut last_exe: Option<PathBuf> = None;
                loop {
                    let (job, cancel) = {
                        let (lock, cv) = &*slot_bg;
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        while guard.pending.is_none() && !guard.shutdown {
                            guard = match cv.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.shutdown {
                            break;
                        }
                        let Some(job) = guard.pending.take() else {
                            continue;
                        };
                        let cancel = Arc::new(AtomicBool::new(false));
                        guard.active_cancel = Arc::clone(&cancel);
                        (job, cancel)
                    };
                    if last_exe.as_ref() != Some(&job.executable) {
                        session = None;
                        last_exe = Some(job.executable.clone());
                    }
                    if cancel.load(Ordering::Acquire) {
                        continue;
                    }
                    let res = engine::analyze_with_session(
                        &mut session,
                        &job.executable,
                        &job.request,
                        &cancel,
                        job.multipv,
                        false,
                    );
                    if !cancel.load(Ordering::Acquire) {
                        emit(job, res);
                    }
                }
            })
            .ok();

        Self { slot, handle }
    }

    fn submit(&self, job: Job) {
        let (lock, cv) = &*self.slot;
        if let Ok(mut guard) = lock.lock() {
            guard.active_cancel.store(true, Ordering::Release);
            guard.pending = Some(job);
            cv.notify_one();
        }
    }

    fn cancel(&self) {
        let (lock, _) = &*self.slot;
        if let Ok(mut guard) = lock.lock() {
            guard.active_cancel.store(true, Ordering::Release);
            guard.pending = None;
        }
    }

    fn request_shutdown(&self) {
        let (lock, cv) = &*self.slot;
        if let Ok(mut guard) = lock.lock() {
            guard.active_cancel.store(true, Ordering::Release);
            guard.pending = None;
            guard.shutdown = true;
            cv.notify_one();
        }
    }
}

impl Drop for EngineChannel {
    fn drop(&mut self) {
        self.request_shutdown();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Owns the three isolated warm engine channels used by the Study hub.
pub struct EngineService {
    analyze: EngineChannel,
    rail: EngineChannel,
    play: EngineChannel,
}

impl Drop for EngineService {
    fn drop(&mut self) {
        // Signal all three channels to stop in parallel before field drops join them.
        self.analyze.request_shutdown();
        self.rail.request_shutdown();
        self.play.request_shutdown();
    }
}

impl EngineService {
    pub fn new(tx: Sender<EngineEvent>) -> Self {
        let tx_a = tx.clone();
        let analyze = EngineChannel::spawn("chess-uci-analyze", move |job, result| {
            let _ = tx_a.send(EngineEvent::AnalyzeDone {
                generation: job.generation,
                result,
            });
        });

        let tx_r = tx.clone();
        let rail = EngineChannel::spawn("chess-uci-rail", move |job, result| {
            let _ = tx_r.send(EngineEvent::RailDone {
                generation: job.generation,
                turn: job.turn,
                result,
            });
        });

        let play = EngineChannel::spawn("chess-uci-play", move |job, result| {
            let _ = tx.send(EngineEvent::PlayMoveDone {
                generation: job.generation,
                result,
            });
        });

        Self {
            analyze,
            rail,
            play,
        }
    }

    pub fn submit_analyze(
        &self,
        generation: u64,
        executable: PathBuf,
        request: EngineRequest,
        multipv: usize,
    ) {
        self.analyze.submit(Job {
            generation,
            executable,
            request,
            multipv: multipv.clamp(1, 3),
            turn: String::new(),
        });
    }

    pub fn cancel_analyze(&self) {
        self.analyze.cancel();
    }

    pub fn submit_rail(
        &self,
        generation: u64,
        executable: PathBuf,
        request: EngineRequest,
        turn: String,
    ) {
        self.rail.submit(Job {
            generation,
            executable,
            request,
            multipv: 1,
            turn,
        });
    }

    pub fn cancel_rail(&self) {
        self.rail.cancel();
    }

    pub fn submit_play(&self, generation: u64, executable: PathBuf, request: EngineRequest) {
        self.play.submit(Job {
            generation,
            executable,
            request,
            multipv: 1,
            turn: String::new(),
        });
    }

    pub fn cancel_play(&self) {
        self.play.cancel();
    }

    pub fn cancel_all(&self) {
        self.analyze.cancel();
        self.rail.cancel();
        self.play.cancel();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, sync::mpsc, time::Duration};

    #[test]
    fn analyze_and_rail_channels_run_independently_on_mock_uci() {
        let dir = std::env::temp_dir().join(format!("chess-state-uci-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("mock-uci.sh");
        fs::write(
            &script,
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    uci) echo "id name MockSF"; echo "option name MultiPV type spin default 1 min 1 max 5"; echo "uciok" ;;
    isready) echo "readyok" ;;
    go*) echo "info depth 10 multipv 1 score cp 42 pv e2e4 e7e5"; echo "bestmove e2e4" ;;
    quit) exit 0 ;;
  esac
done
"#,
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let (tx, rx) = mpsc::channel();
        let svc = EngineService::new(tx);
        let req = EngineRequest {
            initial_fen: chess_core::chess::START_FEN.into(),
            moves: vec![],
            nodes: Some(10_000),
            elo: None,
        };
        svc.submit_analyze(1, script.clone(), req.clone(), 1);
        svc.submit_rail(1, script, req, "white".into());

        let mut got_analyze = false;
        let mut got_rail = false;
        for _ in 0..2 {
            match rx
                .recv_timeout(Duration::from_secs(5))
                .expect("engine event")
            {
                EngineEvent::AnalyzeDone {
                    generation: 1,
                    result,
                } => {
                    assert_eq!(result.unwrap().best_move, "e2e4");
                    got_analyze = true;
                }
                EngineEvent::RailDone {
                    generation: 1,
                    result,
                    ..
                } => {
                    assert_eq!(result.unwrap().score_cp, Some(42));
                    got_rail = true;
                }
                other => panic!("unexpected event: {other:?}"),
            }
        }
        assert!(got_analyze && got_rail);
        drop(svc);
        fs::remove_dir_all(&dir).unwrap();
    }
}
