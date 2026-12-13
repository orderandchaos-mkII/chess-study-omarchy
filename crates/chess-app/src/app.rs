//! Root `AdwApplicationWindow`, slim 5-hub header bar, responsive Hyprland
//! breakpoints, `Ctrl+K` command palette, dismissible job banner, global
//! keyboard shortcuts, and main-thread async event pump.

use crate::{
    assets::AssetCache,
    audio::{AudioPlayer, VoiceRecorderController},
    superwhisper,
    theme::ThemeController,
    views::{
        games::{
            AccountDialogAction, GamesAction, GamesSyncFlags, GamesView, show_accounts_dialog,
        },
        repertoire::{RepertoireAction, RepertoireView, show_chapter_editor_dialog},
        settings,
        studies::{StudiesAction, StudiesView},
        study::{StudyAction, StudyView, SyncFlags},
        train::{TrainAction, TrainView},
    },
    widgets::palette,
};
use adw::prelude::*;
use chess_audio::{RecorderState, WhisperConfig};
use chess_core::{
    chess, chesscom,
    engine::{EngineRequest, EngineSession},
    gym,
    insights::{self, Insights},
    lichess::{self, MasterExplorerResult, MastersSyncProgress},
    personal_analysis,
    puzzles::{self, Puzzle, PuzzleImportProgress},
    scouting,
    store::{self, Filters, SearchResult},
};
use chess_state::{
    BackLink, DatabaseJob, EngineWorkerState, ExplorerScope, ExplorerSource, GenCounter, Hub,
    StudyTab,
    board::{Orientation, parse_uci_squares},
    config::{AppConfig, AppPaths},
    eval::EvalScore,
    games::{
        GAMES_PAGE_SIZE, GamesState, GamesTab, MAX_BATCH_SELECT, ScoutListItem, parse_accounts,
        parse_scout_list,
    },
    palette::CommandId,
    repertoire::{DrillStepOutcome, RepertoireState},
    studies::{StudiesState, default_draft_title, default_study_title_for_game},
    study::{StudySource, StudyState},
    train::{
        ActiveMasterSession, ActivePuzzle, MasterAudioNote, MasterPhase, PickerPositionState,
        PuzzleMode, PuzzleSource, PuzzleStepResult, TrainState, TrainTab, export_review_pgn,
        format_game_title, gym_study_game, parse_saved_reviews,
    },
    worker::{EngineEvent, EngineService},
};
use gtk4::{self as gtk, gdk, gio, glib};
use libadwaita as adw;
use serde_json::Value as Json;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

enum AppEvent {
    Engine(EngineEvent),
    ExplorerDone {
        generation: u64,
        result: Result<SearchResult, String>,
    },
    MasterExplorerDone {
        generation: u64,
        key: Vec<u8>,
        result: Result<MasterExplorerResult, String>,
    },
    MasterGameLoaded {
        target_key: Vec<u8>,
        result: Result<(i64, chess::Game), String>,
    },
    ExplorerGuessMasterGameLoaded {
        target_fen: String,
        fallback_side: String,
        result: Result<(i64, chess::Game), String>,
    },
    MastersPullProgress {
        generation: u64,
        progress: MastersSyncProgress,
        target: usize,
    },
    MastersPullDone {
        generation: u64,
        result: Result<MastersSyncProgress, String>,
    },
    MastersResetDone {
        result: Result<u64, String>,
    },
    PickerGamesDone {
        generation: u64,
        games: Vec<store::GameSummary>,
        total: u64,
    },
    RecordDone {
        generation: u64,
        headline: Option<String>,
    },
    ImportProgress {
        generation: u64,
        collection: String,
        read: u64,
        imported: u64,
    },
    ImportDone {
        generation: u64,
        collection: String,
        result: Result<(u64, bool), String>,
    },
    ReviewProgress {
        generation: u64,
        game_id: i64,
        done: usize,
        total: usize,
    },
    ReviewDone {
        generation: u64,
        game_id: i64,
        result: Result<Json, String>,
    },
    GamesListDone {
        generation: u64,
        result: Result<SearchResult, String>,
    },
    GamesStatsDone {
        generation: u64,
        result: Result<Json, String>,
    },
    GamesInsightsDone {
        generation: u64,
        result: Result<Insights, String>,
    },
    ScoutListDone {
        generation: u64,
        result: Result<Vec<ScoutListItem>, String>,
    },
    ScoutLoadDone {
        generation: u64,
        report_id: i64,
        result: Result<Json, String>,
    },
    ChesscomConnectDone {
        generation: u64,
        username: String,
        result: Result<(i64, String, u64), String>,
    },
    ChesscomSyncProgress {
        generation: u64,
        account: String,
        done: usize,
        total: usize,
    },
    ChesscomSyncDone {
        generation: u64,
        account: String,
        result: Result<chesscom::SyncProgress, String>,
    },
    BatchReviewProgress {
        generation: u64,
        done: usize,
        total: usize,
    },
    BatchReviewDone {
        generation: u64,
        reviewed: usize,
        total: usize,
        failed: usize,
        cancelled: bool,
    },
    ScoutAnalyzeProgress {
        generation: u64,
        done: usize,
        total: usize,
    },
    ScoutAnalyzeDone {
        generation: u64,
        report_id: i64,
        result: Result<Json, String>,
    },
    GymCheckDone {
        owner: i64,
        attempt_id: i64,
        result: Result<gym::Feedback, String>,
    },
    GymDiscoveryProgress {
        generation: u64,
        done: usize,
        total: usize,
        saved: usize,
    },
    GymDiscoveryDone {
        generation: u64,
        saved: usize,
        error: Option<String>,
    },
    MasterEvalDone {
        session_id: String,
        cursor: usize,
        eval_note: String,
    },
    TranscriptDone {
        recording_id: String,
        in_history: bool,
        result: Result<String, String>,
    },
    PuzzleLoaded {
        generation: u64,
        is_daily: bool,
        rated: bool,
        result: Result<Puzzle, String>,
    },
    PuzzlePackProgress {
        generation: u64,
        progress: PuzzleImportProgress,
    },
    PuzzlePackDone {
        generation: u64,
        result: Result<PuzzleImportProgress, String>,
    },
    PuzzlePackResetDone {
        result: Result<u64, String>,
    },
    SuperwhisperReady {
        shortcut: Option<String>,
    },
    DictationPhase {
        generation: u64,
        phase: String,
    },
    DictationDone {
        generation: u64,
        outcome: Result<superwhisper::DictationOutcome, String>,
    },
}

#[derive(Clone, Debug)]
enum DictationTarget {
    StudyComment {
        node: usize,
        baseline: String,
    },
    MasterNote {
        session_id: String,
        cursor: usize,
        baseline: String,
    },
}

impl DictationTarget {
    fn is_study(&self) -> bool {
        matches!(self, Self::StudyComment { .. })
    }

    fn is_master(&self) -> bool {
        matches!(self, Self::MasterNote { .. })
    }

    fn same_slot(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::StudyComment { .. }, Self::StudyComment { .. }) => true,
            (
                Self::MasterNote {
                    session_id: a,
                    cursor: ca,
                    ..
                },
                Self::MasterNote {
                    session_id: b,
                    cursor: cb,
                    ..
                },
            ) => a == b && ca == cb,
            _ => false,
        }
    }
}

struct AppRuntime {
    paths: AppPaths,
    quiet: bool,
    recent_toasts: RefCell<Vec<String>>,
    config: Rc<RefCell<AppConfig>>,
    theme: Option<ThemeController>,
    audio_player: AudioPlayer,
    voice_recorder: VoiceRecorderController,
    study: StudyState,
    studies: StudiesState,
    studies_loaded: bool,
    games: GamesState,
    games_loaded: bool,
    train: TrainState,
    train_loaded: bool,
    repertoire: RepertoireState,
    repertoire_loaded: bool,
    job: DatabaseJob,
    job_gen: GenCounter,
    job_cancel: Option<Arc<AtomicBool>>,
    gym_check_cancel: Arc<AtomicBool>,
    whisper_cancel: Arc<AtomicBool>,
    superwhisper_exe: Option<PathBuf>,
    superwhisper_shortcut: Option<String>,
    dictation_gen: GenCounter,
    dictation_cancel: Arc<AtomicBool>,
    dictation_active: Option<(DictationTarget, String)>,
    pending_dictation_insert: Option<(Instant, DictationTarget, String)>,
    record_gen: GenCounter,
    picker_gen: GenCounter,
    picker_cancel: Arc<AtomicBool>,
    puzzle_gen: GenCounter,
    puzzle_cancel: Arc<AtomicBool>,
    puzzles_source_initialized: bool,
    explorer_cancel: Arc<AtomicBool>,
    master_explorer_cache: HashMap<Vec<u8>, MasterExplorerResult>,
    games_list_cancel: Arc<AtomicBool>,
    engine_svc: Option<EngineService>,
    tx: Sender<AppEvent>,
    pending_rail_at: Option<Instant>,
    pending_explorer_at: Option<Instant>,
    pending_games_search_at: Option<Instant>,
    pending_config_save_at: Option<Instant>,
    pending_game_save_at: Option<Instant>,
    last_master_tick: Instant,

    // UI handles
    window: adw::ApplicationWindow,
    toast_overlay: adw::ToastOverlay,
    view_stack: adw::ViewStack,
    engine_pill: gtk::Button,
    banner_box: gtk::Box,
    banner_label: gtk::Label,
    study_view: Option<Rc<StudyView>>,
    studies_view: Option<Rc<StudiesView>>,
    games_view: Option<Rc<GamesView>>,
    train_view: Option<Rc<TrainView>>,
    repertoire_view: Option<Rc<RepertoireView>>,
}

impl AppRuntime {
    fn show_toast(&self, msg: &str) {
        {
            let mut log = self.recent_toasts.borrow_mut();
            log.push(msg.to_string());
            if log.len() > 32 {
                log.remove(0);
            }
        }
        let toast = adw::Toast::builder().title(msg).use_markup(false).build();
        self.toast_overlay.add_toast(toast);
    }

    fn save_config_now(&mut self) {
        self.pending_config_save_at = None;
        let _ = self.config.borrow().save(&self.paths.config_file);
    }

    fn schedule_config_save(&mut self) {
        self.pending_config_save_at = Some(Instant::now() + Duration::from_millis(300));
    }

    fn flush_game_save(&mut self) {
        self.pending_game_save_at = None;
        if let Some(gid) = self.study.game_id {
            let _ = store::update_game_pgn(&self.paths.database, gid, &self.study.game);
        } else if let Some(ch) = self.study.chapter_source.clone() {
            let pgn = self.study.game.to_pgn();
            if store::save_chapter(&self.paths.database, Some(ch.id), &ch.title, &ch.side, &pgn)
                .is_ok()
            {
                self.refresh_repertoire();
            }
        } else if let Some(mut src) = self.study.study_source.clone() {
            let mut title_changed = false;
            if src.is_draft && src.title.starts_with("Draft") {
                let next_title = default_draft_title(&self.study.game);
                if next_title != src.title {
                    src.title = next_title;
                    title_changed = true;
                }
            }
            let pgn = self.study.game.to_pgn();
            if store::save_study(
                &self.paths.database,
                Some(src.id),
                &src.title,
                src.source_game_id,
                src.is_draft,
                &pgn,
            )
            .is_ok()
            {
                self.study.study_source = Some(src);
                if title_changed && let Some(ref sv) = self.study_view {
                    sv.sync_context_bar(&self.study);
                }
                if self.studies_loaded || self.current_hub() == Hub::Studies {
                    self.refresh_studies();
                }
            }
        }
    }

    fn schedule_game_save(&mut self) {
        if self.study.game_id.is_some()
            || self.study.chapter_source.is_some()
            || self.study.study_source.is_some()
        {
            self.pending_game_save_at = Some(Instant::now() + Duration::from_millis(350));
        }
    }

    fn record_study_edit(&mut self, is_move_exploration: bool) {
        if self.study.study_source.is_some() || self.study.chapter_source.is_some() {
            self.schedule_game_save();
        } else if self.study.game_id.is_some() {
            if !is_move_exploration {
                self.schedule_game_save();
            }
        } else {
            let title = default_draft_title(&self.study.game);
            let pgn = self.study.game.to_pgn();
            if let Ok(id) = store::save_study(&self.paths.database, None, &title, None, true, &pgn)
            {
                self.study.study_source = Some(StudySource {
                    id,
                    title,
                    source_game_id: None,
                    is_draft: true,
                });
                if let Some(ref sv) = self.study_view {
                    sv.sync_context_bar(&self.study);
                }
                if self.studies_loaded || self.current_hub() == Hub::Studies {
                    self.refresh_studies();
                }
            }
        }
    }

    fn lookup_linked_study(&self, game_id: i64) -> Option<(i64, String)> {
        store::study_for_game(&self.paths.database, game_id)
            .ok()
            .flatten()
            .map(|s| (s.id, s.title))
    }

    fn sync_studies(&self) {
        if let Some(ref view) = self.studies_view {
            view.sync(&self.studies);
        }
    }

    fn refresh_studies(&mut self) {
        self.studies_loaded = true;
        let saved = store::studies(&self.paths.database).unwrap_or_default();
        self.studies.set_studies(&saved);
        self.sync_studies();
    }

    fn shutdown(&mut self) {
        if self.pending_config_save_at.is_some() {
            self.save_config_now();
        }
        if self.pending_game_save_at.is_some() {
            self.flush_game_save();
        }
        self.pending_rail_at = None;
        self.pending_explorer_at = None;
        self.pending_games_search_at = None;
        self.explorer_cancel.store(true, Ordering::Relaxed);
        self.picker_cancel.store(true, Ordering::Relaxed);
        self.games_list_cancel.store(true, Ordering::Relaxed);
        self.gym_check_cancel.store(true, Ordering::Relaxed);
        self.whisper_cancel.store(true, Ordering::Relaxed);
        self.cancel_active_dictation();
        self.voice_recorder.cancel();
        self.audio_player.stop_all();
        if let Some(flag) = self.job_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.job_gen.bump();
        if let Some(ref svc) = self.engine_svc {
            svc.cancel_all();
        }
        // Break Rc cycles (rt -> views -> on_action -> rt) and join worker threads cleanly.
        self.study_view = None;
        self.studies_view = None;
        self.games_view = None;
        self.train_view = None;
        self.repertoire_view = None;
        drop(self.engine_svc.take());
        drop(self.theme.take());
    }

    fn effective_engine(&self) -> Option<PathBuf> {
        self.config.borrow().effective_engine_path()
    }

    fn refresh_engine_pill(&self) {
        self.engine_pill.remove_css_class("searching");
        self.engine_pill.remove_css_class("unset");
        match &self.study.engine_state {
            EngineWorkerState::Unset => {
                self.engine_pill.set_label("○ SF");
                self.engine_pill.add_css_class("unset");
                self.engine_pill
                    .set_tooltip_text(Some("Stockfish not found — click to configure"));
            }
            EngineWorkerState::Analyzing { .. } => {
                self.engine_pill.set_label("● SF…");
                self.engine_pill.add_css_class("searching");
                self.engine_pill
                    .set_tooltip_text(Some("Stockfish analyzing — click for Engine settings"));
            }
            EngineWorkerState::Stopping { .. } => {
                self.engine_pill.set_label("○ SF…");
                self.engine_pill.set_tooltip_text(Some("Stopping engine"));
            }
            EngineWorkerState::Idle => {
                self.engine_pill.set_label("● SF");
                self.engine_pill
                    .set_tooltip_text(Some("Stockfish ready — click for Engine settings"));
            }
            EngineWorkerState::Error { message } => {
                self.engine_pill.set_label("! SF");
                self.engine_pill.set_tooltip_text(Some(message));
            }
        }
    }

    fn refresh_banner(&self) {
        if let Some(text) = self.job.banner_text() {
            self.banner_label.set_label(&text);
            self.banner_box.set_visible(true);
        } else {
            self.banner_box.set_visible(false);
        }
    }

    fn is_review_running_for_current(&self) -> bool {
        matches!(
            self.job,
            DatabaseJob::ReviewingGame { game_id, .. } if self.study.game_id == Some(game_id)
        )
    }

    fn sync_study(&self, flags: SyncFlags) {
        self.refresh_engine_pill();
        self.refresh_banner();
        if let (Some(view), Some(theme)) = (&self.study_view, &self.theme) {
            view.sync(
                &self.study,
                &self.config.borrow(),
                theme.palette(),
                self.is_review_running_for_current(),
                flags,
            );
        }
    }

    fn play_move_sound(&self, is_capture: bool) {
        if !self.quiet
            && self.config.borrow().move_sound
            && std::env::var_os("OMARCHY_LOOK_SCREENSHOT").is_none()
        {
            self.audio_player.play_move_tap(is_capture);
        }
    }

    fn effective_whisper(&self) -> Option<WhisperConfig> {
        let cfg = self.config.borrow();
        let model = cfg.whisper_model.clone()?;
        if !model.is_file() {
            return None;
        }
        let exe = cfg
            .whisper_path
            .clone()
            .filter(|p| p.is_file())
            .or_else(chess_audio::detect_whisper)?;
        Some(WhisperConfig::new(exe, model, cfg.whisper_language.clone()))
    }

    fn has_transcriber(&self) -> bool {
        self.effective_whisper().is_some() || self.superwhisper_exe.is_some()
    }

    fn sync_dictation_ui(&self) {
        let available = self.superwhisper_exe.is_some();
        let shortcut = self.superwhisper_shortcut.as_deref();
        let (study_phase, master_phase) = match &self.dictation_active {
            Some((target, phase)) if target.is_study() => (phase.as_str(), "idle"),
            Some((target, phase)) if target.is_master() => ("idle", phase.as_str()),
            _ => ("idle", "idle"),
        };
        if let Some(ref sv) = self.study_view {
            sv.set_dictation_ui(available, study_phase, shortcut);
        }
        if let Some(ref tv) = self.train_view {
            tv.set_dictation_ui(available, master_phase, shortcut);
        }
    }

    fn cancel_active_dictation(&mut self) {
        self.pending_dictation_insert = None;
        self.dictation_cancel.store(true, Ordering::Relaxed);
        self.dictation_gen.bump();
        if self.dictation_active.take().is_some()
            && let Some(exe) = self.superwhisper_exe.clone()
        {
            thread::spawn(move || {
                superwhisper::cancel_dictation(&exe);
            });
        }
        self.sync_dictation_ui();
    }

    fn toggle_dictation(&mut self, target: DictationTarget) {
        let Some(exe) = self.superwhisper_exe.clone() else {
            self.show_toast("Superwhisper is not installed on this system.");
            return;
        };

        // Clicking Stop on the currently recording textarea finishes recording and triggers transcription.
        if let Some((active_target, phase)) = &mut self.dictation_active {
            if active_target.same_slot(&target) {
                if phase == "recording" {
                    *phase = "transcribing".into();
                    self.sync_dictation_ui();
                    thread::spawn(move || {
                        let _ = superwhisper::stop_dictation(&exe);
                    });
                }
                return;
            }
            // Switching dictation to a different textarea cancels the previous session first.
            self.cancel_active_dictation();
        }

        // Keep keyboard focus in the target GtkTextView so Superwhisper's native
        // Wayland/fcitx5 text commit and AT-SPI cursor context target the right field.
        match &target {
            DictationTarget::StudyComment { .. } => {
                if let Some(ref sv) = self.study_view {
                    sv.focus_comment();
                }
            }
            DictationTarget::MasterNote { .. } => {
                if let Some(ref tv) = self.train_view {
                    tv.focus_master_note();
                }
            }
        }

        self.pending_dictation_insert = None;
        let generation = self.dictation_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.dictation_cancel = Arc::clone(&cancel);
        self.dictation_active = Some((target, "recording".into()));
        self.sync_dictation_ui();

        let tx = self.tx.clone();
        thread::spawn(move || {
            let outcome = match superwhisper::start_dictation(&exe) {
                Ok(session_id) => {
                    let tx_phase = tx.clone();
                    superwhisper::watch_until_done(&exe, session_id, &cancel, move |phase| {
                        let ui_phase = match phase {
                            "transcribing" | "processing" => "transcribing",
                            _ => "recording",
                        };
                        let _ = tx_phase.send(AppEvent::DictationPhase {
                            generation,
                            phase: ui_phase.to_string(),
                        });
                    })
                }
                Err(err) => Err(err),
            };
            let _ = tx.send(AppEvent::DictationDone {
                generation,
                outcome,
            });
        });
    }

    fn sync_repertoire(&self) {
        if let (Some(view), Some(theme)) = (&self.repertoire_view, &self.theme) {
            view.sync(&self.repertoire, &self.config.borrow(), theme.palette());
        }
    }

    fn refresh_repertoire(&mut self) {
        self.repertoire_loaded = true;
        let chapters = store::chapters(&self.paths.database).unwrap_or_default();
        let mut progress = BTreeMap::new();
        for ch in &chapters {
            let rev = ch.revision.max(0) as u64;
            if let Ok(rows) = store::chapter_progress(&self.paths.database, ch.id, Some(rev)) {
                progress.insert(ch.id, rows);
            }
        }
        self.repertoire.load_all(chapters, progress);
        self.sync_repertoire();
    }

    fn sync_train(&self) {
        self.refresh_banner();
        if let (Some(view), Some(theme)) = (&self.train_view, &self.theme) {
            view.sync(
                &self.train,
                &self.games.accounts,
                &self.games.databases,
                &self.config.borrow(),
                theme.palette(),
                self.effective_engine().is_some(),
                self.has_transcriber(),
                self.job.is_active(),
            );
        }
    }

    fn refresh_train(&mut self) {
        self.train_loaded = true;
        // Gym account default & stats
        let still_valid = self
            .train
            .gym_owner_id
            .is_some_and(|oid| self.games.accounts.iter().any(|a| a.id == oid));
        if !still_valid {
            self.train.gym_owner_id = self.games.preferred_account().map(|a| a.id);
        }
        if let Some(oid) = self.train.gym_owner_id
            && let Ok(conn) = store::pooled(&self.paths.database)
        {
            self.train.gym_stats = gym::stats(&conn, oid).unwrap_or_default();
            self.train.discovery = gym::discovery::status(&conn, oid).ok().flatten();
        } else {
            self.train.gym_stats.clear();
            self.train.discovery = None;
        }

        // Guess the Move resumable session & picker DB
        self.train.resumable_session = store::latest_master_session(&self.paths.database)
            .ok()
            .flatten()
            .map(|rec| {
                let title = store::load_game(&self.paths.database, rec.game_id)
                    .map(|g| format_game_title(&g))
                    .unwrap_or_else(|_| format!("Game #{}", rec.game_id));
                (rec, title)
            });
        let db_ok = self
            .train
            .picker_db
            .as_deref()
            .is_some_and(|cur| self.games.databases.iter().any(|(n, _)| n == cur));
        if !db_ok {
            self.train.picker_db = self
                .games
                .filters
                .database
                .clone()
                .or_else(|| self.games.databases.first().map(|(n, _)| n.clone()));
        }
        self.reload_picker_games();

        // History saved sessions
        let raw_reviews = store::reviews(&self.paths.database).unwrap_or_default();
        self.train.reviews = parse_saved_reviews(raw_reviews);
        let sel_ok = self
            .train
            .selected_review_id
            .as_deref()
            .is_some_and(|id| self.train.reviews.iter().any(|r| r.id == id));
        if !sel_ok {
            self.train.selected_review_id = self.train.reviews.first().map(|r| r.id.clone());
        }

        // Lichess Puzzles profile & offline pack stats
        self.train.puzzle_profile = puzzles::load_profile(&self.paths.database).unwrap_or_default();
        self.train.puzzle_pack = puzzles::pack_stats(&self.paths.database).unwrap_or_default();
        if !self.puzzles_source_initialized {
            self.puzzles_source_initialized = true;
            if self.train.puzzle_pack.total >= 50 {
                self.train.puzzle_source = PuzzleSource::Offline;
            }
        } else if self.train.puzzle_source == PuzzleSource::Offline
            && self.train.puzzle_pack.total == 0
        {
            self.train.puzzle_source = PuzzleSource::LiveApi;
        }
        self.sync_train();
    }

    fn reload_picker_games(&mut self) {
        self.picker_cancel.store(true, Ordering::Relaxed);
        let Some(ref col) = self.train.picker_db else {
            self.train.picker_games.clear();
            self.train.picker_total = 0;
            self.train.picker_loading = false;
            return;
        };
        let generation = self.picker_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.picker_cancel = Arc::clone(&cancel);
        self.train.picker_loading = true;
        let q = self.train.picker_query.trim();
        let fen = self
            .train
            .picker_position
            .is_filtered()
            .then(|| self.train.picker_position.current_fen().to_string());
        let (eco_from, eco_to) = self
            .train
            .picker_opening
            .as_ref()
            .map(|o| (Some(o.eco_from.clone()), Some(o.eco_to.clone())))
            .unwrap_or((None, None));
        let filters = Filters {
            collection: col.clone(),
            fen,
            games_only: true,
            query: (!q.is_empty()).then(|| q.to_string()),
            eco_from,
            eco_to,
            min_plies: Some(12),
            ..Default::default()
        };
        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let (games, total) = store::search(&db_path, &filters, cancel)
                .map(|r| (r.games, r.total))
                .unwrap_or_else(|_| (Vec::new(), 0));
            let _ = tx.send(AppEvent::PickerGamesDone {
                generation,
                games,
                total,
            });
        });
    }

    fn launch_guess_the_move(
        &mut self,
        game_id: i64,
        game: chess::Game,
        target_node: Option<usize>,
        target_fen: Option<&str>,
        side_pref: &str,
        fallback_side: &str,
    ) -> Result<(), String> {
        self.cancel_active_dictation();
        self.voice_recorder.cancel();
        let now = chesscom::now();
        let id = format!("gtm-{now}-{game_id}");
        let secs = self.train.picker_seconds;
        let start_m = self.train.picker_start_move;
        let sess = if target_node.is_some_and(|n| n > 0) || target_fen.is_some() {
            let ply =
                ActiveMasterSession::find_position_ply(&game, target_node, target_fen).unwrap_or(0);
            ActiveMasterSession::start_new_at_ply(
                id,
                game_id,
                game,
                side_pref,
                fallback_side,
                ply,
                secs,
                now,
            )?
        } else {
            ActiveMasterSession::start_new(id, game_id, game, side_pref, start_m, secs, now)?
        };
        let rec = sess.to_record(now);
        let _ = store::save_master_session(&self.paths.database, &rec);
        self.train.active_master = Some(sess);
        self.train.active_tab = TrainTab::GuessMove;
        self.last_master_tick = Instant::now();
        if !self.train_loaded {
            self.refresh_train();
        } else {
            self.sync_train();
        }
        self.switch_hub(Hub::Train);
        Ok(())
    }

    fn persist_active_master(&self) {
        if let Some(ref s) = self.train.active_master {
            let rec = s.to_record(chesscom::now());
            let _ = store::save_master_session(&self.paths.database, &rec);
        }
    }

    fn start_gym_engine_check(&mut self, owner: i64, attempt_id: i64) {
        let Some(exe) = self.effective_engine() else {
            self.show_toast(
                "Stockfish not found — configure it in Preferences to verify alternatives.",
            );
            if let Ok(conn) = store::pooled(&self.paths.database) {
                let _ = gym::fail(
                    &conn,
                    owner,
                    attempt_id,
                    "Stockfish executable not configured.",
                );
                if let Ok(a) = gym::load(&conn, owner, attempt_id)
                    && let Ok(v) = gym::view(&a)
                {
                    self.train.active_attempt = Some(v);
                }
            }
            self.sync_train();
            return;
        };
        self.gym_check_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.gym_check_cancel = Arc::clone(&cancel);
        self.train.gym_checking = true;
        self.sync_train();

        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = store::pooled(&db_path)
                .and_then(|conn| gym::load(&conn, owner, attempt_id))
                .and_then(|att| gym::check(&att, &exe, &cancel));
            let _ = tx.send(AppEvent::GymCheckDone {
                owner,
                attempt_id,
                result: res,
            });
        });
    }

    fn start_gym_discovery(&mut self, owner: i64) {
        if self.job.is_active() {
            self.show_toast("Another background job is already running.");
            return;
        }
        let Some(exe) = self.effective_engine() else {
            self.show_toast("Stockfish not found — configure it in Preferences (Ctrl+,).");
            return;
        };
        let generation = self.job_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job_cancel = Some(Arc::clone(&cancel));
        self.job = DatabaseJob::DiscoveringTactics {
            done: 0,
            total: 0,
            saved: 0,
        };
        self.sync_train();

        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        let gen_tag = format!("gen-{}-{}", chesscom::now(), generation);
        thread::spawn(move || {
            let run = || -> Result<usize, String> {
                let identity = gym::discovery::engine_identity(&exe)?;
                let sources = {
                    let conn = store::pooled(&db_path)?;
                    gym::personal::recent(&conn, owner)?
                };
                let total = sources.len();
                {
                    let conn = store::pooled(&db_path)?;
                    gym::discovery::start(&conn, owner, &sources, &gen_tag)?;
                }
                let mut session: Option<EngineSession> = None;
                let mut saved_total = 0usize;
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        if let Ok(conn) = store::pooled(&db_path) {
                            let _ = gym::discovery::fail(&conn, owner, "Cancelled by user.");
                        }
                        return Err("Cancelled by user.".into());
                    }
                    let next_work = {
                        let conn = store::pooled(&db_path)?;
                        gym::discovery::next(&conn, owner, &identity)?
                    };
                    let Some(work) = next_work else {
                        break;
                    };
                    let idx = work.index;
                    let output =
                        gym::discovery::search_with_session(work, &exe, &mut session, &cancel)?;
                    let newly = output.exercises.len();
                    let still_searching = {
                        let conn = store::pooled(&db_path)?;
                        gym::discovery::commit(&conn, output)?
                    };
                    saved_total += newly;
                    let _ = tx.send(AppEvent::GymDiscoveryProgress {
                        generation,
                        done: idx + 1,
                        total,
                        saved: saved_total,
                    });
                    if !still_searching {
                        break;
                    }
                }
                drop(session);
                Ok(saved_total)
            };
            match run() {
                Ok(saved) => {
                    let _ = tx.send(AppEvent::GymDiscoveryDone {
                        generation,
                        saved,
                        error: None,
                    });
                }
                Err(msg) => {
                    if let Ok(conn) = store::pooled(&db_path) {
                        let _ = gym::discovery::fail(&conn, owner, &msg);
                    }
                    let _ = tx.send(AppEvent::GymDiscoveryDone {
                        generation,
                        saved: 0,
                        error: Some(msg),
                    });
                }
            }
        });
    }

    fn start_whisper_transcription(
        &mut self,
        recording_id: String,
        duration_secs: f64,
        in_history: bool,
    ) {
        let whisper_cfg = self.effective_whisper();
        let sw_exe = self.superwhisper_exe.clone();
        if whisper_cfg.is_none() && sw_exe.is_none() {
            self.show_toast(
                "Install Omarchy Superwhisper or configure whisper-cli in Preferences → Audio.",
            );
            return;
        }
        if !chess_audio::is_valid_recording_id(&recording_id) {
            self.show_toast("Invalid recording filename.");
            return;
        }
        let wav_path = self.paths.audio_dir.join(&recording_id);
        self.whisper_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.whisper_cancel = Arc::clone(&cancel);
        self.train.transcribing_id = Some(recording_id.clone());
        self.sync_train();

        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = if let Some(cfg) = whisper_cfg {
                chess_audio::transcribe(&cfg, &wav_path, duration_secs, &cancel)
                    .map(|t| t.text.trim().to_string())
            } else if let Some(exe) = sw_exe {
                superwhisper::transcribe_file(&exe, &wav_path, &cancel)
            } else {
                Err("No transcription backend available.".into())
            };
            let _ = tx.send(AppEvent::TranscriptDone {
                recording_id,
                in_history,
                result: res,
            });
        });
    }

    fn sync_games(&self, flags: GamesSyncFlags) {
        self.refresh_banner();
        let scout_progress = match self.job {
            DatabaseJob::Scouting { done, total } => Some((done as u64, total as u64)),
            _ => None,
        };
        if let (Some(view), Some(theme)) = (&self.games_view, &self.theme) {
            view.sync(
                &self.games,
                theme.palette(),
                self.effective_engine().is_some(),
                self.job.is_active(),
                scout_progress,
                flags,
            );
        }
    }

    fn refresh_databases(&mut self) {
        let dbs = store::collections(&self.paths.database).unwrap_or_default();
        let accts = chesscom::accounts(&self.paths.database)
            .map(|rows| parse_accounts(&rows))
            .unwrap_or_default();
        let preferred = self.config.borrow().default_database.clone();
        if self.study.explorer_db.is_none()
            || !dbs
                .iter()
                .any(|(n, _)| Some(n.as_str()) == self.study.explorer_db.as_deref())
        {
            self.study.explorer_db = preferred
                .clone()
                .filter(|p| dbs.iter().any(|(n, _)| n == p))
                .or_else(|| dbs.first().map(|(n, _)| n.clone()));
        }
        if let Some(ref view) = self.study_view {
            view.set_databases(&dbs, self.study.explorer_db.as_deref());
        }
        self.games.sync_databases(dbs, accts, preferred.as_deref());
        self.sync_games(GamesSyncFlags {
            filters: true,
            ..GamesSyncFlags::CHROME_ONLY
        });
    }

    fn trigger_games_list(&mut self) {
        self.pending_games_search_at = None;
        self.games_list_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.games_list_cancel = Arc::clone(&cancel);
        let generation = self.games.list_gen.bump();
        let acct_id = self.games.active_account().map(|a| a.id);
        let Some(filters) = self
            .games
            .filters
            .to_store_filters(acct_id, self.games.page_offset)
        else {
            self.games.search_result = None;
            self.games.search_error = None;
            self.sync_games(GamesSyncFlags {
                list: true,
                overview: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            return;
        };
        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = store::search(&db_path, &filters, cancel);
            let _ = tx.send(AppEvent::GamesListDone {
                generation,
                result: res,
            });
        });
    }

    fn trigger_games_stats(&mut self) {
        let generation = self.games.stats_gen.bump();
        let Some(acct) = self.games.active_account() else {
            self.games.stats_json = None;
            self.games.stats_error = None;
            self.sync_games(GamesSyncFlags {
                overview: true,
                openings: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            return;
        };
        let filter = self.games.filters.to_stats_filter(acct.id);
        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = chesscom::statistics(&db_path, &filter);
            let _ = tx.send(AppEvent::GamesStatsDone {
                generation,
                result: res,
            });
        });
    }

    fn trigger_games_insights(&mut self) {
        let generation = self.games.insights_gen.bump();
        let Some(acct) = self.games.active_account() else {
            self.games.insights = None;
            self.games.insights_error = None;
            self.sync_games(GamesSyncFlags {
                insights: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            return;
        };
        let filter = self.games.filters.to_stats_filter(acct.id);
        let by_line = self.games.insights_by_line;
        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = insights::compute(&db_path, &filter, by_line);
            let _ = tx.send(AppEvent::GamesInsightsDone {
                generation,
                result: res,
            });
        });
    }

    fn trigger_scout_list(&mut self) {
        let generation = self.games.scout_gen.bump();
        let Some(acct) = self.games.active_account() else {
            self.games.scout_reports.clear();
            self.games.active_scout_id = None;
            self.games.scout_report = None;
            self.games.scout_error = None;
            self.sync_games(GamesSyncFlags {
                scout: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            return;
        };
        let aid = acct.id;
        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = scouting::list(&db_path, aid, 0).map(|v| parse_scout_list(&v));
            let _ = tx.send(AppEvent::ScoutListDone {
                generation,
                result: res,
            });
        });
    }

    fn trigger_scout_load(&mut self, report_id: i64) {
        let generation = self.games.scout_gen.bump();
        self.games.active_scout_id = Some(report_id);
        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = scouting::load(&db_path, report_id);
            let _ = tx.send(AppEvent::ScoutLoadDone {
                generation,
                report_id,
                result: res,
            });
        });
    }

    fn refresh_active_games_tab(&mut self) {
        self.games_loaded = true;
        match self.games.active_tab {
            GamesTab::Games => self.trigger_games_list(),
            GamesTab::Overview | GamesTab::Openings => {
                if self.games.active_account().is_some() {
                    self.trigger_games_stats();
                } else {
                    self.trigger_games_list();
                }
            }
            GamesTab::Insights => self.trigger_games_insights(),
            GamesTab::Scout => self.trigger_scout_list(),
        }
    }

    fn invalidate_games_caches(&mut self) {
        self.games.search_result = None;
        self.games.search_error = None;
        self.games.stats_json = None;
        self.games.stats_error = None;
        self.games.insights = None;
        self.games.insights_error = None;
    }

    fn start_review_game_id(&mut self, game_id: i64) {
        if self.job.is_active() {
            self.show_toast("Another background job is already running.");
            return;
        }
        let Some(exe) = self.effective_engine() else {
            self.show_toast("Stockfish not found — configure it in Preferences (Ctrl+,).");
            return;
        };
        let generation = self.job_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job_cancel = Some(Arc::clone(&cancel));
        self.job = DatabaseJob::ReviewingGame {
            game_id,
            done: 0,
            total: 0,
        };
        self.sync_study(SyncFlags {
            review: true,
            ..SyncFlags::BOARD_ONLY
        });
        self.sync_games(GamesSyncFlags {
            list: true,
            ..GamesSyncFlags::CHROME_ONLY
        });

        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let tx_prog = tx.clone();
            let res =
                personal_analysis::analyze_game(&db_path, game_id, &exe, &cancel, |done, total| {
                    let _ = tx_prog.send(AppEvent::ReviewProgress {
                        generation,
                        game_id,
                        done,
                        total,
                    });
                });
            let _ = tx.send(AppEvent::ReviewDone {
                generation,
                game_id,
                result: res,
            });
        });
    }

    fn start_batch_review(&mut self, ids: Vec<i64>) {
        if self.job.is_active() {
            self.show_toast("Another background job is already running.");
            return;
        }
        if ids.is_empty() {
            self.show_toast("No unreviewed games to analyze.");
            return;
        }
        let Some(exe) = self.effective_engine() else {
            self.show_toast("Stockfish not found — configure it in Preferences (Ctrl+,).");
            return;
        };
        let total = ids.len();
        let generation = self.job_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job_cancel = Some(Arc::clone(&cancel));
        self.job = DatabaseJob::ReviewingBatch { done: 0, total };
        self.sync_games(GamesSyncFlags::ALL);

        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut session: Option<EngineSession> = None;
            let mut reviewed = 0usize;
            let mut failed = 0usize;
            for (idx, gid) in ids.iter().copied().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let _ = tx.send(AppEvent::BatchReviewProgress {
                    generation,
                    done: idx,
                    total,
                });
                match personal_analysis::analyze_game_with_session(
                    &db_path,
                    gid,
                    &exe,
                    &mut session,
                    &cancel,
                    |_, _| {},
                ) {
                    Ok(_) => reviewed += 1,
                    Err(_) if cancel.load(Ordering::Relaxed) => break,
                    Err(_) => failed += 1,
                }
            }
            drop(session);
            let _ = tx.send(AppEvent::BatchReviewDone {
                generation,
                reviewed,
                total,
                failed,
                cancelled: cancel.load(Ordering::Relaxed),
            });
        });
    }

    fn start_chesscom_connect(&mut self, username: String) {
        if self.job.is_active() {
            self.show_toast("Another background job is already running.");
            return;
        }
        let generation = self.job_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job_cancel = Some(Arc::clone(&cancel));
        self.job = DatabaseJob::Syncing {
            account: username.clone(),
            done: 0,
            total: 0,
        };
        self.sync_games(GamesSyncFlags::CHROME_ONLY);

        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut api = chesscom::CurlApi;
            let res = chesscom::connect(&db_path, &username, &mut api, &cancel).and_then(|acct| {
                let id = acct["id"]
                    .as_i64()
                    .ok_or_else(|| "Missing account id from connect".to_string())?;
                let col = acct["collection"].as_str().unwrap_or(&username).to_string();
                let u_prog = acct["username"].as_str().unwrap_or(&username).to_string();
                let tx_prog = tx.clone();
                let sync_res = chesscom::sync(&db_path, id, false, &mut api, &cancel, |p| {
                    let _ = tx_prog.send(AppEvent::ChesscomSyncProgress {
                        generation,
                        account: u_prog.clone(),
                        done: p.months,
                        total: p.total_months,
                    });
                })?;
                Ok((id, col, sync_res.imported))
            });
            let _ = tx.send(AppEvent::ChesscomConnectDone {
                generation,
                username,
                result: res,
            });
        });
    }

    fn start_chesscom_sync(&mut self, account_id: i64, full: bool) {
        if self.job.is_active() {
            self.show_toast("Another background job is already running.");
            return;
        }
        let label = self
            .games
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .map(|a| a.username.clone())
            .unwrap_or_else(|| format!("#{account_id}"));
        let generation = self.job_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job_cancel = Some(Arc::clone(&cancel));
        self.job = DatabaseJob::Syncing {
            account: label.clone(),
            done: 0,
            total: 0,
        };
        self.sync_games(GamesSyncFlags::CHROME_ONLY);

        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut api = chesscom::CurlApi;
            let acct_prog = label.clone();
            let tx_prog = tx.clone();
            let res = chesscom::sync(&db_path, account_id, full, &mut api, &cancel, |p| {
                let _ = tx_prog.send(AppEvent::ChesscomSyncProgress {
                    generation,
                    account: acct_prog.clone(),
                    done: p.months,
                    total: p.total_months,
                });
            });
            let _ = tx.send(AppEvent::ChesscomSyncDone {
                generation,
                account: label,
                result: res,
            });
        });
    }

    fn start_scout_analyze(&mut self, report_id: i64) {
        if self.job.is_active() {
            self.show_toast("Another background job is already running.");
            return;
        }
        let Some(exe) = self.effective_engine() else {
            self.show_toast("Stockfish not found — configure it in Preferences (Ctrl+,).");
            return;
        };
        let generation = self.job_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job_cancel = Some(Arc::clone(&cancel));
        self.job = DatabaseJob::Scouting { done: 0, total: 0 };
        self.sync_games(GamesSyncFlags {
            scout: true,
            ..GamesSyncFlags::CHROME_ONLY
        });

        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let tx_prog = tx.clone();
            let res =
                scouting::analyze(&db_path, report_id, &exe, &cancel, |g_idx, g_tot, _, _| {
                    let _ = tx_prog.send(AppEvent::ScoutAnalyzeProgress {
                        generation,
                        done: g_idx + 1,
                        total: g_tot,
                    });
                });
            let _ = tx.send(AppEvent::ScoutAnalyzeDone {
                generation,
                report_id,
                result: res,
            });
        });
    }

    fn open_game_in_study(
        &mut self,
        game_id: i64,
        target_node: Option<usize>,
        ply_jump: Option<(usize, bool)>,
        open_review: bool,
        back_to_games: bool,
    ) {
        let db_path = self.paths.database.clone();
        match store::load_game(&db_path, game_id) {
            Ok(game) => {
                let node = if let Some(n) = target_node {
                    n.min(game.nodes.len().saturating_sub(1))
                } else if let Some((ply, before)) = ply_jump {
                    let main = game.mainline();
                    let idx = if before { ply.saturating_sub(1) } else { ply };
                    main.get(idx).copied().unwrap_or(0)
                } else {
                    0
                };
                let saved_review = personal_analysis::load(&db_path, game_id).ok().flatten();
                let col = self
                    .games
                    .filters
                    .database
                    .clone()
                    .or_else(|| self.study.explorer_db.clone());
                let active_user = self.games.active_account().map(|a| {
                    let mut names = vec![a.username.clone()];
                    names.extend(a.aliases.iter().cloned());
                    names
                });
                let played_black = active_user.as_ref().is_some_and(|names| {
                    let black = game.headers.get("Black").map(String::as_str).unwrap_or("");
                    let white = game.headers.get("White").map(String::as_str).unwrap_or("");
                    names.iter().any(|n| n.eq_ignore_ascii_case(black))
                        && !names.iter().any(|n| n.eq_ignore_ascii_case(white))
                });
                let back_link = back_to_games.then(|| BackLink {
                    label: "Back to Games".into(),
                    hub: Hub::Games,
                });
                if self.pending_game_save_at.is_some() {
                    self.flush_game_save();
                }
                self.study
                    .load_game(Some(game_id), col, game, node, saved_review, back_link);
                self.study.linked_study = self.lookup_linked_study(game_id);
                self.study.orientation = if played_black {
                    Orientation::Black
                } else {
                    Orientation::White
                };
                self.study.active_tab = if open_review && self.study.review_summary.is_some() {
                    StudyTab::Review
                } else {
                    StudyTab::Moves
                };
                self.switch_hub(Hub::Study);
                self.on_position_changed(true, false);
            }
            Err(err) => self.show_toast(&format!("Could not load game: {err}")),
        }
    }

    fn open_study_in_study(&mut self, study_id: i64, back_to_studies: bool) {
        let db_path = self.paths.database.clone();
        match store::load_study(&db_path, study_id) {
            Ok(saved) => {
                if self.pending_game_save_at.is_some() {
                    self.flush_game_save();
                }
                let game = chess::parse_games(saved.pgn.as_bytes())
                    .ok()
                    .and_then(|mut gs| gs.drain(..).next())
                    .unwrap_or_else(|| {
                        chess::Game::new(chess::START_FEN).expect("valid start FEN")
                    });
                let saved_review = saved
                    .source_game_id
                    .and_then(|gid| personal_analysis::load(&db_path, gid).ok().flatten())
                    .filter(|rev| review_matches_game(&game, rev));
                let played_black = saved.source_game_id.is_some()
                    && self.games.active_account().is_some_and(|a| {
                        let mut names = vec![a.username.clone()];
                        names.extend(a.aliases.iter().cloned());
                        let black = game.headers.get("Black").map(String::as_str).unwrap_or("");
                        let white = game.headers.get("White").map(String::as_str).unwrap_or("");
                        names.iter().any(|n| n.eq_ignore_ascii_case(black))
                            && !names.iter().any(|n| n.eq_ignore_ascii_case(white))
                    });
                let back_link = back_to_studies.then(|| BackLink {
                    label: "Back to Studies".into(),
                    hub: Hub::Studies,
                });
                let source = StudySource {
                    id: saved.id,
                    title: saved.title,
                    source_game_id: saved.source_game_id,
                    is_draft: saved.is_draft,
                };
                self.study
                    .load_study(source, game, 0, saved_review, back_link);
                self.study.orientation = if played_black {
                    Orientation::Black
                } else {
                    Orientation::White
                };
                self.study.active_tab = StudyTab::Moves;
                self.switch_hub(Hub::Study);
                self.on_position_changed(true, false);
            }
            Err(err) => self.show_toast(&format!("Could not load study: {err}")),
        }
    }

    fn on_position_changed(&mut self, rebuild_moves: bool, allow_engine_reply: bool) {
        // Cancel in-flight interactive engine & explorer work immediately.
        if let Some(ref svc) = self.engine_svc {
            svc.cancel_analyze();
            svc.cancel_rail();
            svc.cancel_play();
        }
        self.explorer_cancel.store(true, Ordering::Relaxed);
        self.pending_rail_at = None;
        self.pending_explorer_at = None;
        self.study.engine_gen.bump();
        self.study.eval_gen.bump();
        self.study.explorer_gen.bump();
        self.study.play_gen.bump();
        self.study.personal_record = None;

        // Query personal Chess.com record asynchronously so arrow-key stepping never blocks UI.
        let rec_gen = self.record_gen.bump();
        if let Some(gid) = self.study.game_id {
            let db_path = self.paths.database.clone();
            let fen = self.study.current_fen().to_string();
            let tx = self.tx.clone();
            thread::spawn(move || {
                let headline = chesscom::position_record(&db_path, gid, &fen)
                    .ok()
                    .flatten()
                    .and_then(|v| v["headline"].as_str().map(ToOwned::to_owned));
                let _ = tx.send(AppEvent::RecordDone {
                    generation: rec_gen,
                    headline,
                });
            });
        }

        if self.study.engine_enabled {
            self.trigger_analyze();
        } else if self.effective_engine().is_some() {
            self.study.engine_state = EngineWorkerState::Idle;
            if self.study.show_eval_bar
                && self
                    .study
                    .review_summary
                    .as_ref()
                    .and_then(|s| s.evals_by_node.get(&self.study.current_node))
                    .is_none()
            {
                // 220 ms debounce so fast arrow-key stepping stays buttery smooth.
                self.pending_rail_at = Some(Instant::now() + Duration::from_millis(220));
            }
        } else {
            self.study.engine_state = EngineWorkerState::Unset;
        }

        let mut sync_explorer = false;
        if self.study.active_tab == StudyTab::Explorer {
            match self.study.explorer_source {
                ExplorerSource::Local => {
                    if self.study.explorer_db.is_some() {
                        // Debounce rapid arrow-key navigation instead of spawning a thread per keystroke.
                        self.pending_explorer_at =
                            Some(Instant::now() + Duration::from_millis(120));
                    }
                }
                ExplorerSource::LichessMasters => {
                    let fen = self.study.current_fen();
                    let key = chess::position_key(fen).unwrap_or_else(|_| fen.as_bytes().to_vec());
                    if let Some(cached) = self.master_explorer_cache.get(&key).cloned() {
                        self.study.master_explorer_result = Some(cached);
                        self.study.explorer_error = None;
                    } else {
                        self.study.master_explorer_result = None;
                        self.study.explorer_error = None;
                        self.pending_explorer_at =
                            Some(Instant::now() + Duration::from_millis(220));
                    }
                    sync_explorer = true;
                }
            }
        }

        if allow_engine_reply && self.study.is_engine_turn_to_play() {
            self.trigger_play_reply();
        }

        self.sync_study(SyncFlags {
            rebuild_moves,
            explorer: sync_explorer,
            engine: true,
            review: rebuild_moves,
        });
    }

    fn trigger_analyze(&mut self) {
        let Some(exe) = self.effective_engine() else {
            self.study.engine_state = EngineWorkerState::Unset;
            self.study.engine_enabled = false;
            self.study.engine_result = None;
            return;
        };
        self.study.engine_result = None;
        if self.study.board_state.legal_moves.is_empty() {
            self.study.engine_state = EngineWorkerState::Idle;
            return;
        }
        let Some(ref svc) = self.engine_svc else {
            return;
        };
        let generation = self.study.engine_gen.bump();
        let (initial_fen, moves) = self.study.uci_history();
        let nodes = self.config.borrow().engine_nodes;
        self.study.engine_state = EngineWorkerState::Analyzing { generation };
        svc.submit_analyze(
            generation,
            exe,
            EngineRequest {
                initial_fen,
                moves,
                nodes: Some(nodes),
                elo: None,
            },
            self.study.multipv,
        );
    }

    fn trigger_rail_now(&mut self) {
        self.pending_rail_at = None;
        if !self.study.show_eval_bar || self.study.engine_enabled {
            return;
        }
        let Some(exe) = self.effective_engine() else {
            return;
        };
        if self.study.board_state.legal_moves.is_empty() {
            return;
        }
        let Some(ref svc) = self.engine_svc else {
            return;
        };
        let generation = self.study.eval_gen.bump();
        let (initial_fen, moves) = self.study.uci_history();
        let turn = self.study.board_state.turn.clone();
        svc.submit_rail(
            generation,
            exe,
            EngineRequest {
                initial_fen,
                moves,
                nodes: Some(35_000),
                elo: None,
            },
            turn,
        );
    }

    fn trigger_play_reply(&mut self) {
        let Some(mode) = self.study.play_vs_engine else {
            return;
        };
        if self.study.board_state.legal_moves.is_empty() {
            self.study.play_vs_engine = None;
            return;
        }
        let Some(exe) = self.effective_engine() else {
            self.study.play_vs_engine = None;
            self.show_toast("Configure Stockfish in Preferences to play vs engine.");
            return;
        };
        let Some(ref svc) = self.engine_svc else {
            return;
        };
        let generation = self.study.play_gen.bump();
        let (initial_fen, moves) = self.study.uci_history();
        svc.submit_play(
            generation,
            exe,
            EngineRequest {
                initial_fen,
                moves,
                nodes: Some(60_000),
                elo: mode.elo,
            },
        );
    }

    fn trigger_explorer(&mut self) {
        self.pending_explorer_at = None;
        self.explorer_cancel.store(true, Ordering::Relaxed);
        match self.study.explorer_source {
            ExplorerSource::LichessMasters => {
                let fen = self.study.current_fen().to_string();
                let key = chess::position_key(&fen).unwrap_or_else(|_| fen.as_bytes().to_vec());
                if let Some(cached) = self.master_explorer_cache.get(&key).cloned() {
                    self.study.master_explorer_result = Some(cached);
                    self.study.explorer_error = None;
                    self.sync_study(SyncFlags {
                        explorer: true,
                        ..SyncFlags::BOARD_ONLY
                    });
                    return;
                }
                let cancel = Arc::new(AtomicBool::new(false));
                self.explorer_cancel = Arc::clone(&cancel);
                let generation = self.study.explorer_gen.bump();
                self.study.master_explorer_result = None;
                self.study.explorer_error = None;
                let token = self.config.borrow().lichess_token.clone();
                let tx = self.tx.clone();
                thread::spawn(move || {
                    let result = lichess::explorer_masters(&fen, token.as_deref(), &cancel);
                    let _ = tx.send(AppEvent::MasterExplorerDone {
                        generation,
                        key,
                        result,
                    });
                });
            }
            ExplorerSource::Local => {
                let Some(collection) = self.study.explorer_db.clone() else {
                    self.study.explorer_result = None;
                    self.study.explorer_error = None;
                    return;
                };
                let cancel = Arc::new(AtomicBool::new(false));
                self.explorer_cancel = Arc::clone(&cancel);
                let generation = self.study.explorer_gen.bump();
                let mut filters = Filters {
                    collection,
                    variations: self.study.explorer_variations,
                    ..Default::default()
                };
                match self.study.explorer_scope {
                    ExplorerScope::Position => {
                        filters.fen = Some(self.study.current_fen().to_string());
                    }
                    ExplorerScope::OpeningEco => {
                        let eco = self
                            .study
                            .current_opening()
                            .map(|o| o.eco.to_string())
                            .or_else(|| self.study.game.headers.get("ECO").cloned())
                            .filter(|s| !s.trim().is_empty());
                        if let Some(code) = eco {
                            filters.eco_from = Some(code.clone());
                            filters.eco_to = Some(code);
                        } else {
                            filters.fen = Some(self.study.current_fen().to_string());
                        }
                    }
                }
                let db_path = self.paths.database.clone();
                let tx = self.tx.clone();
                thread::spawn(move || {
                    let result = store::search(&db_path, &filters, cancel);
                    let _ = tx.send(AppEvent::ExplorerDone { generation, result });
                });
            }
        }
    }

    fn start_masters_pull(
        &mut self,
        min_elo: i64,
        allowed_speeds: Vec<String>,
        max_new_games: usize,
    ) {
        if self.job.is_active() {
            self.show_toast("Another background job is running — stop it first.");
            return;
        }
        let generation = self.job_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job_cancel = Some(Arc::clone(&cancel));
        self.job = DatabaseJob::PullingMasters {
            month: String::new(),
            imported: 0,
            target: max_new_games,
            indexing: false,
        };
        self.sync_games(GamesSyncFlags::CHROME_ONLY);

        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let tx_prog = tx.clone();
            let result = lichess::sync_broadcast_masters(
                &db_path,
                min_elo,
                &allowed_speeds,
                max_new_games,
                &cancel,
                |p| {
                    let _ = tx_prog.send(AppEvent::MastersPullProgress {
                        generation,
                        progress: p.clone(),
                        target: max_new_games,
                    });
                },
            );
            let _ = tx.send(AppEvent::MastersPullDone { generation, result });
        });
    }

    fn start_masters_reset(&mut self) {
        if self.job.is_active() {
            self.show_toast("Stop the running background job before resetting Lichess Masters.");
            return;
        }
        self.show_toast("Resetting Lichess Masters database…");
        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = store::clear_collection(&db_path, lichess::MASTERS_COLLECTION).and_then(
                |deleted| {
                    store::clear_lichess_broadcast_archives(&db_path)?;
                    Ok(deleted)
                },
            );
            let _ = tx.send(AppEvent::MastersResetDone { result });
        });
    }

    fn start_puzzle_load(&mut self, daily: bool) {
        self.puzzle_cancel.store(true, Ordering::Relaxed);
        let generation = self.puzzle_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.puzzle_cancel = Arc::clone(&cancel);
        self.train.puzzle_loading = true;
        self.train.puzzle_error = None;
        self.train.puzzle_live_seed = self.train.puzzle_live_seed.wrapping_add(1);
        let seed = self.train.puzzle_live_seed;
        let rated = daily || self.train.puzzle_mode == PuzzleMode::Adaptive;
        let source = self.train.puzzle_source;
        let query = self.train.puzzle_query();
        let profile = self.train.puzzle_profile.clone();
        let target_rating = self.train.puzzle_target_rating();
        let token = self.config.borrow().lichess_token.clone();
        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        self.sync_train();

        thread::spawn(move || {
            let result = if daily {
                let today = puzzles::today_utc();
                match puzzles::cached_daily_puzzle(&db_path, &today) {
                    Ok(Some(cached)) => Ok(cached),
                    _ => puzzles::fetch_daily_puzzle(token.as_deref(), &cancel).inspect(|p| {
                        let _ = puzzles::save_puzzle(&db_path, p);
                    }),
                }
            } else if source == PuzzleSource::Offline {
                match puzzles::next_local_puzzle(&db_path, &query, &profile) {
                    Ok(Some(p)) => Ok(p),
                    Ok(None) => Err(
                        "No offline puzzles match this rating range and theme filter — widen the filters, switch to Live API, or download more puzzles."
                            .into(),
                    ),
                    Err(e) => Err(e),
                }
            } else {
                let base_rating = if token.as_deref().is_some_and(|t| !t.trim().is_empty()) {
                    profile.rounded_rating()
                } else {
                    1500
                };
                puzzles::fetch_live_puzzle(
                    &query.themes,
                    target_rating,
                    base_rating,
                    seed,
                    token.as_deref(),
                    &cancel,
                )
            };
            let _ = tx.send(AppEvent::PuzzleLoaded {
                generation,
                is_daily: daily,
                rated,
                result,
            });
        });
    }

    fn start_puzzle_pack_pull(
        &mut self,
        min_rating: i64,
        max_rating: i64,
        min_popularity: i64,
        max_new: usize,
    ) {
        if self.job.is_active() {
            self.show_toast("Another background job is running — stop it first.");
            return;
        }
        let generation = self.job_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job_cancel = Some(Arc::clone(&cancel));
        self.job = DatabaseJob::PullingPuzzles {
            imported: 0,
            target: max_new,
            scanned: 0,
        };
        self.sync_train();

        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let tx_prog = tx.clone();
            let result = puzzles::import_puzzle_pack(
                &db_path,
                min_rating,
                max_rating,
                min_popularity,
                max_new,
                &cancel,
                |p| {
                    let _ = tx_prog.send(AppEvent::PuzzlePackProgress {
                        generation,
                        progress: p.clone(),
                    });
                },
            );
            let _ = tx.send(AppEvent::PuzzlePackDone { generation, result });
        });
    }

    fn start_puzzle_pack_reset(&mut self) {
        if self.job.is_active() {
            self.show_toast("Stop the running background job before resetting the puzzle pack.");
            return;
        }
        self.show_toast("Clearing offline Lichess puzzles…");
        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = puzzles::clear_puzzle_pack(&db_path);
            let _ = tx.send(AppEvent::PuzzlePackResetDone { result });
        });
    }

    fn start_pgn_import(&mut self, pgn_path: PathBuf, collection: String) {
        if self.job.is_active() {
            self.show_toast("Another background job is running — stop it first.");
            return;
        }
        let generation = self.job_gen.bump();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job_cancel = Some(Arc::clone(&cancel));
        self.job = DatabaseJob::ImportingPgn {
            collection: collection.clone(),
            read: 0,
            imported: 0,
        };
        self.refresh_banner();

        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = store::create_database(&db_path, &collection);
            let col_prog = collection.clone();
            let tx_prog = tx.clone();
            let res = store::import(&db_path, &pgn_path, &collection, &cancel, |p| {
                let _ = tx_prog.send(AppEvent::ImportProgress {
                    generation,
                    collection: col_prog.clone(),
                    read: p.read,
                    imported: p.imported,
                });
            })
            .map(|summary| (summary.imported, summary.cancelled));
            let _ = tx.send(AppEvent::ImportDone {
                generation,
                collection,
                result: res,
            });
        });
    }

    fn start_game_review(&mut self) {
        let Some(game_id) = self.study.game_id else {
            self.show_toast("Open a saved database game first to run a review.");
            return;
        };
        self.start_review_game_id(game_id);
    }

    fn stop_active_job(&mut self) {
        self.job_gen.bump();
        if let Some(flag) = self.job_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        let was_review = matches!(self.job, DatabaseJob::ReviewingGame { .. });
        self.job = DatabaseJob::Idle;
        if was_review {
            self.sync_study(SyncFlags {
                review: true,
                ..SyncFlags::BOARD_ONLY
            });
        } else {
            self.refresh_banner();
        }
        self.sync_games(GamesSyncFlags::ALL);
        if self.train_loaded {
            self.sync_train();
        }
        self.show_toast("Stopped background task.");
    }

    fn switch_hub(&self, hub: Hub) {
        self.view_stack.set_visible_child_name(hub.id());
    }

    fn current_hub(&self) -> Hub {
        self.view_stack
            .visible_child_name()
            .and_then(|s| Hub::from_id(s.as_str()))
            .unwrap_or(Hub::Study)
    }

    fn handle_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::Engine(EngineEvent::AnalyzeDone { generation, result }) => {
                if !self.study.engine_gen.is_current(generation) {
                    return;
                }
                match result {
                    Ok(res) => {
                        self.study.apply_engine_result(generation, res);
                    }
                    Err(msg) => {
                        self.study.engine_state = EngineWorkerState::Error { message: msg };
                    }
                }
                self.sync_study(SyncFlags {
                    engine: true,
                    ..SyncFlags::BOARD_ONLY
                });
            }
            AppEvent::Engine(EngineEvent::RailDone {
                generation,
                turn,
                result,
            }) => {
                if let Ok(res) = result {
                    let score = EvalScore::from_turn_score(res.score_cp, res.mate, &turn);
                    if self.study.apply_rail_eval(generation, score) {
                        self.sync_study(SyncFlags::BOARD_ONLY);
                    }
                }
            }
            AppEvent::Engine(EngineEvent::PlayMoveDone { generation, result }) => {
                if !self.study.play_gen.is_current(generation)
                    || !self.study.is_engine_turn_to_play()
                {
                    return;
                }
                match result {
                    Ok(res) => {
                        let prev_len = self.study.game.nodes.len();
                        if self.study.play_uci(&res.best_move).is_ok() {
                            if self.study.game.nodes.len() != prev_len {
                                self.record_study_edit(true);
                            }
                            self.on_position_changed(true, false);
                        }
                    }
                    Err(msg) => {
                        self.study.play_vs_engine = None;
                        self.show_toast(&format!("Engine play stopped: {msg}"));
                        self.sync_study(SyncFlags {
                            engine: true,
                            ..SyncFlags::BOARD_ONLY
                        });
                    }
                }
            }
            AppEvent::ExplorerDone { generation, result } => {
                if self.study.apply_explorer_result(generation, result) {
                    self.sync_study(SyncFlags {
                        explorer: true,
                        ..SyncFlags::BOARD_ONLY
                    });
                }
            }
            AppEvent::MasterExplorerDone {
                generation,
                key,
                result,
            } => {
                if let Ok(ref data) = result {
                    if self.master_explorer_cache.len() >= 512 {
                        self.master_explorer_cache.clear();
                    }
                    self.master_explorer_cache.insert(key, data.clone());
                }
                if self.study.apply_master_explorer_result(generation, result) {
                    self.sync_study(SyncFlags {
                        explorer: true,
                        ..SyncFlags::BOARD_ONLY
                    });
                }
            }
            AppEvent::MasterGameLoaded { target_key, result } => match result {
                Ok((game_id, game)) => {
                    if self.pending_game_save_at.is_some() {
                        self.flush_game_save();
                    }
                    let target_node = game
                        .nodes
                        .iter()
                        .position(|n| {
                            chess::position_key(&n.fen).ok().as_deref()
                                == Some(target_key.as_slice())
                        })
                        .unwrap_or(0);
                    self.refresh_databases();
                    self.study.load_game(
                        Some(game_id),
                        Some(lichess::MASTERS_COLLECTION.to_string()),
                        game,
                        target_node,
                        None,
                        None,
                    );
                    self.study.linked_study = self.lookup_linked_study(game_id);
                    self.study.orientation = Orientation::White;
                    self.study.active_tab = StudyTab::Moves;
                    self.on_position_changed(true, false);
                    self.show_toast("Loaded master game (saved to Lichess Masters).");
                }
                Err(err) => self.show_toast(&format!("Could not load master game: {err}")),
            },
            AppEvent::ExplorerGuessMasterGameLoaded {
                target_fen,
                fallback_side,
                result,
            } => match result {
                Ok((game_id, game)) => {
                    self.refresh_databases();
                    if let Err(err) = self.launch_guess_the_move(
                        game_id,
                        game,
                        None,
                        Some(&target_fen),
                        "winner",
                        &fallback_side,
                    ) {
                        self.show_toast(&err);
                    }
                }
                Err(err) => self.show_toast(&format!("Could not load master game: {err}")),
            },
            AppEvent::MastersPullProgress {
                generation,
                progress,
                target,
            } => {
                if self.job_gen.is_current(generation)
                    && matches!(self.job, DatabaseJob::PullingMasters { .. })
                {
                    self.job = DatabaseJob::PullingMasters {
                        month: progress.month_label,
                        imported: progress.imported,
                        target,
                        indexing: progress.indexing,
                    };
                    self.refresh_banner();
                }
            }
            AppEvent::PickerGamesDone {
                generation,
                games,
                total,
            } => {
                if self.picker_gen.is_current(generation) {
                    self.train.picker_games = games;
                    self.train.picker_total = total;
                    self.train.picker_loading = false;
                    if self.train_loaded {
                        self.sync_train();
                    }
                }
            }
            AppEvent::PuzzleLoaded {
                generation,
                is_daily,
                rated,
                result,
            } => {
                if !self.puzzle_gen.is_current(generation) {
                    return;
                }
                self.train.puzzle_loading = false;
                match result {
                    Ok(p) => match ActivePuzzle::from_puzzle(p, is_daily, rated) {
                        Ok(ap) => {
                            self.train.record_recent_puzzle(ap.puzzle.id.clone());
                            self.train.active_puzzle = Some(ap);
                            self.train.puzzle_error = None;
                            if is_daily {
                                self.train.puzzle_pack =
                                    puzzles::pack_stats(&self.paths.database).unwrap_or_default();
                            }
                        }
                        Err(err) => {
                            self.train.puzzle_error = Some(err);
                        }
                    },
                    Err(err) => {
                        if err.to_lowercase().contains("cancel") {
                            return;
                        }
                        self.train.puzzle_error = Some(err);
                    }
                }
                self.sync_train();
            }
            AppEvent::PuzzlePackProgress {
                generation,
                progress,
            } => {
                if self.job_gen.is_current(generation)
                    && matches!(self.job, DatabaseJob::PullingPuzzles { .. })
                {
                    self.job = DatabaseJob::PullingPuzzles {
                        imported: progress.imported,
                        target: progress.target,
                        scanned: progress.scanned,
                    };
                    self.refresh_banner();
                }
            }
            AppEvent::PuzzlePackDone { generation, result } => {
                let is_current = self.job_gen.is_current(generation);
                if is_current {
                    self.job = DatabaseJob::Idle;
                    self.job_cancel = None;
                    self.refresh_banner();
                }
                match result {
                    Ok(stats) => {
                        self.train.puzzle_pack =
                            puzzles::pack_stats(&self.paths.database).unwrap_or_default();
                        if self.train.puzzle_pack.total > 0 {
                            self.train.puzzle_source = PuzzleSource::Offline;
                        }
                        self.sync_train();
                        if is_current {
                            if stats.cancelled {
                                self.show_toast(&format!(
                                    "Puzzle pack download stopped ({} saved).",
                                    stats.imported
                                ));
                            } else {
                                self.show_toast(&format!(
                                    "Offline Lichess Puzzle Pack ready ({} added, {} total).",
                                    stats.imported, self.train.puzzle_pack.total
                                ));
                            }
                        }
                        if self.train.active_tab == TrainTab::Puzzles
                            && self.train.active_puzzle.is_none()
                            && !self.train.puzzle_loading
                            && self.train.puzzle_pack.total > 0
                        {
                            self.start_puzzle_load(false);
                        }
                    }
                    Err(err) => {
                        self.sync_train();
                        if is_current {
                            self.show_toast(&format!("Puzzle pack download failed: {err}"));
                        }
                    }
                }
            }
            AppEvent::PuzzlePackResetDone { result } => match result {
                Ok(deleted) => {
                    self.train.puzzle_pack =
                        puzzles::pack_stats(&self.paths.database).unwrap_or_default();
                    if self.train.puzzle_pack.total == 0 {
                        self.train.puzzle_source = PuzzleSource::LiveApi;
                    }
                    self.sync_train();
                    self.show_toast(&format!(
                        "Cleared offline puzzle pack ({deleted} puzzles removed)."
                    ));
                }
                Err(err) => self.show_toast(&format!("Could not clear puzzle pack: {err}")),
            },
            AppEvent::MastersResetDone { result } => match result {
                Ok(deleted) => {
                    if self.study.collection.as_deref() == Some(lichess::MASTERS_COLLECTION) {
                        self.study.game_id = None;
                        self.study.collection = None;
                    }
                    if self.config.borrow().default_database.as_deref()
                        == Some(lichess::MASTERS_COLLECTION)
                    {
                        self.config.borrow_mut().default_database = None;
                        self.schedule_config_save();
                    }
                    self.refresh_databases();
                    if self.games.filters.database.as_deref() == Some(lichess::MASTERS_COLLECTION) {
                        self.games.filters.database = self
                            .games
                            .preferred_account()
                            .map(|a| a.collection.clone())
                            .or_else(|| self.games.databases.first().map(|(n, _)| n.clone()));
                    }
                    self.games.reset_page_and_selection();
                    self.invalidate_games_caches();
                    if self.games_loaded || self.current_hub() == Hub::Games {
                        self.refresh_active_games_tab();
                    }
                    self.sync_games(GamesSyncFlags {
                        filters: true,
                        ..GamesSyncFlags::ALL
                    });
                    if self.train_loaded {
                        self.refresh_train();
                    }
                    if self.study.active_tab == StudyTab::Explorer
                        && self.study.explorer_source == ExplorerSource::Local
                    {
                        self.trigger_explorer();
                    }
                    self.show_toast(&format!("Reset Lichess Masters ({deleted} games removed)."));
                }
                Err(err) => self.show_toast(&format!("Could not reset Lichess Masters: {err}")),
            },
            AppEvent::MastersPullDone { generation, result } => {
                let is_current = self.job_gen.is_current(generation);
                if is_current {
                    self.job = DatabaseJob::Idle;
                    self.job_cancel = None;
                    self.refresh_banner();
                }
                match result {
                    Ok(stats) => {
                        self.refresh_databases();
                        if self.train_loaded {
                            self.refresh_train();
                        }
                        if stats.imported > 0
                            || self
                                .games
                                .databases
                                .iter()
                                .any(|(n, _)| n == lichess::MASTERS_COLLECTION)
                        {
                            if self.current_hub() == Hub::Games {
                                self.games.filters.database =
                                    Some(lichess::MASTERS_COLLECTION.to_string());
                                self.games.active_tab = GamesTab::Games;
                                self.games.reset_page_and_selection();
                            }
                            self.invalidate_games_caches();
                            if self.games_loaded || self.current_hub() == Hub::Games {
                                self.refresh_active_games_tab();
                            }
                            self.sync_games(GamesSyncFlags {
                                filters: true,
                                ..GamesSyncFlags::ALL
                            });
                        } else {
                            self.sync_games(GamesSyncFlags::CHROME_ONLY);
                        }
                        if is_current {
                            if stats.cancelled {
                                self.show_toast(&format!(
                                    "Masters pull stopped ({} new games added).",
                                    stats.imported
                                ));
                            } else if stats.imported == 0 {
                                self.show_toast(
                                    "Lichess Masters is already up to date (no more new games found).",
                                );
                            } else {
                                self.show_toast(&format!(
                                    "Added {} new master games to Lichess Masters (search index ready).",
                                    stats.imported
                                ));
                            }
                        }
                    }
                    Err(err) => {
                        self.sync_games(GamesSyncFlags::CHROME_ONLY);
                        if is_current {
                            self.show_toast(&format!("Lichess Masters pull failed: {err}"));
                        }
                    }
                }
            }
            AppEvent::RecordDone {
                generation,
                headline,
            } => {
                if self.record_gen.is_current(generation) && self.study.personal_record != headline
                {
                    self.study.personal_record = headline;
                    self.sync_study(SyncFlags::BOARD_ONLY);
                }
            }
            AppEvent::ImportProgress {
                generation,
                collection,
                read,
                imported,
            } => {
                if self.job_gen.is_current(generation)
                    && matches!(self.job, DatabaseJob::ImportingPgn { .. })
                {
                    self.job = DatabaseJob::ImportingPgn {
                        collection,
                        read,
                        imported,
                    };
                    self.refresh_banner();
                }
            }
            AppEvent::ImportDone {
                generation,
                collection,
                result,
            } => {
                let is_current = self.job_gen.is_current(generation);
                if is_current {
                    self.job = DatabaseJob::Idle;
                    self.job_cancel = None;
                    self.refresh_banner();
                }
                match result {
                    Ok((count, cancelled)) => {
                        self.refresh_databases();
                        if !is_current || cancelled {
                            if count > 0 {
                                self.show_toast(&format!(
                                    "Import stopped ({count} games saved in {collection})."
                                ));
                            }
                            return;
                        }
                        self.study.explorer_db = Some(collection.clone());
                        self.games.filters.database = Some(collection.clone());
                        self.games.reset_page_and_selection();
                        self.invalidate_games_caches();
                        self.config.borrow_mut().default_database = Some(collection.clone());
                        self.save_config_now();
                        self.refresh_databases();
                        self.show_toast(&format!("Imported {count} games into {collection}."));
                        if self.study.active_tab == StudyTab::Explorer {
                            self.trigger_explorer();
                        }
                        if self.games_loaded || self.current_hub() == Hub::Games {
                            self.refresh_active_games_tab();
                        }
                        self.sync_study(SyncFlags {
                            explorer: true,
                            ..SyncFlags::BOARD_ONLY
                        });
                    }
                    Err(err) => {
                        if is_current {
                            self.show_toast(&format!("Import finished with error: {err}"));
                        }
                    }
                }
            }
            AppEvent::ReviewProgress {
                generation,
                game_id,
                done,
                total,
            } => {
                if self.job_gen.is_current(generation)
                    && matches!(self.job, DatabaseJob::ReviewingGame { .. })
                {
                    self.job = DatabaseJob::ReviewingGame {
                        game_id,
                        done,
                        total,
                    };
                    self.refresh_banner();
                }
            }
            AppEvent::ReviewDone {
                generation,
                game_id,
                result,
            } => {
                let is_current = self.job_gen.is_current(generation);
                if is_current {
                    self.job = DatabaseJob::Idle;
                    self.job_cancel = None;
                    self.refresh_banner();
                }
                match result {
                    Ok(data) => {
                        if !is_current {
                            return;
                        }
                        let applied = self.study.apply_review(game_id, data);
                        if applied {
                            self.study.active_tab = StudyTab::Review;
                            self.sync_study(SyncFlags {
                                rebuild_moves: true,
                                review: true,
                                ..SyncFlags::BOARD_ONLY
                            });
                        }
                        self.invalidate_games_caches();
                        if self.games_loaded {
                            self.refresh_active_games_tab();
                        }
                        self.show_toast("Game review complete.");
                    }
                    Err(err) => {
                        if is_current {
                            self.sync_study(SyncFlags {
                                review: true,
                                ..SyncFlags::BOARD_ONLY
                            });
                            self.sync_games(GamesSyncFlags {
                                list: true,
                                ..GamesSyncFlags::CHROME_ONLY
                            });
                            self.show_toast(&format!("Review error: {err}"));
                        }
                    }
                }
            }
            AppEvent::GamesListDone { generation, result } => {
                if !self.games.list_gen.is_current(generation) {
                    return;
                }
                match result {
                    Ok(res) => {
                        self.games.search_result = Some(res);
                        self.games.search_error = None;
                    }
                    Err(err) => {
                        if err.to_lowercase().contains("cancel") {
                            return;
                        }
                        self.games.search_result = None;
                        self.games.search_error = Some(err);
                    }
                }
                self.sync_games(GamesSyncFlags {
                    list: true,
                    overview: self.games.active_account().is_none(),
                    ..GamesSyncFlags::CHROME_ONLY
                });
            }
            AppEvent::GamesStatsDone { generation, result } => {
                if !self.games.stats_gen.is_current(generation) {
                    return;
                }
                match result {
                    Ok(val) => {
                        self.games.stats_json = Some(val);
                        self.games.stats_error = None;
                    }
                    Err(err) => {
                        self.games.stats_json = None;
                        self.games.stats_error = Some(err);
                    }
                }
                self.sync_games(GamesSyncFlags {
                    overview: true,
                    openings: true,
                    ..GamesSyncFlags::CHROME_ONLY
                });
            }
            AppEvent::GamesInsightsDone { generation, result } => {
                if !self.games.insights_gen.is_current(generation) {
                    return;
                }
                match result {
                    Ok(ins) => {
                        self.games.insights = Some(ins);
                        self.games.insights_error = None;
                    }
                    Err(err) => {
                        self.games.insights = None;
                        self.games.insights_error = Some(err);
                    }
                }
                self.sync_games(GamesSyncFlags {
                    insights: true,
                    ..GamesSyncFlags::CHROME_ONLY
                });
            }
            AppEvent::ScoutListDone { generation, result } => {
                if !self.games.scout_gen.is_current(generation) {
                    return;
                }
                match result {
                    Ok(items) => {
                        self.games.scout_error = None;
                        let target = self
                            .games
                            .active_scout_id
                            .filter(|id| items.iter().any(|r| r.id == *id))
                            .or_else(|| items.first().map(|r| r.id));
                        self.games.scout_reports = items;
                        if let Some(id) = target {
                            self.trigger_scout_load(id);
                        } else {
                            self.games.active_scout_id = None;
                            self.games.scout_report = None;
                            self.sync_games(GamesSyncFlags {
                                scout: true,
                                ..GamesSyncFlags::CHROME_ONLY
                            });
                        }
                    }
                    Err(err) => {
                        self.games.scout_reports.clear();
                        self.games.scout_report = None;
                        self.games.scout_error = Some(err);
                        self.sync_games(GamesSyncFlags {
                            scout: true,
                            ..GamesSyncFlags::CHROME_ONLY
                        });
                    }
                }
            }
            AppEvent::ScoutLoadDone {
                generation,
                report_id,
                result,
            } => {
                if !self.games.scout_gen.is_current(generation) {
                    return;
                }
                match result {
                    Ok(val) => {
                        self.games.active_scout_id = Some(report_id);
                        self.games.scout_report = Some(val);
                        self.games.scout_error = None;
                    }
                    Err(err) => {
                        self.games.scout_report = None;
                        self.games.scout_error = Some(err);
                    }
                }
                self.sync_games(GamesSyncFlags {
                    scout: true,
                    ..GamesSyncFlags::CHROME_ONLY
                });
            }
            AppEvent::ChesscomSyncProgress {
                generation,
                account,
                done,
                total,
            } => {
                if self.job_gen.is_current(generation)
                    && matches!(self.job, DatabaseJob::Syncing { .. })
                {
                    self.job = DatabaseJob::Syncing {
                        account,
                        done,
                        total,
                    };
                    self.refresh_banner();
                }
            }
            AppEvent::ChesscomConnectDone {
                generation,
                username,
                result,
            } => {
                let is_current = self.job_gen.is_current(generation);
                if is_current {
                    self.job = DatabaseJob::Idle;
                    self.job_cancel = None;
                }
                match result {
                    Ok((_, collection, imported)) => {
                        self.games.filters.database = Some(collection.clone());
                        self.games.reset_page_and_selection();
                        self.invalidate_games_caches();
                        self.config.borrow_mut().default_database = Some(collection.clone());
                        self.save_config_now();
                        self.refresh_databases();
                        self.refresh_active_games_tab();
                        if is_current {
                            self.show_toast(&format!(
                                "Connected {username} · imported {imported} games."
                            ));
                        }
                    }
                    Err(err) => {
                        self.refresh_databases();
                        if is_current {
                            self.show_toast(&format!("Chess.com connect failed: {err}"));
                        }
                    }
                }
            }
            AppEvent::ChesscomSyncDone {
                generation,
                account,
                result,
            } => {
                let is_current = self.job_gen.is_current(generation);
                if is_current {
                    self.job = DatabaseJob::Idle;
                    self.job_cancel = None;
                }
                self.invalidate_games_caches();
                self.refresh_databases();
                if self.games_loaded {
                    self.refresh_active_games_tab();
                }
                match result {
                    Ok(p) if is_current => {
                        self.show_toast(&format!(
                            "Synced {account}: {} imported, {} existing.",
                            p.imported, p.existing
                        ));
                    }
                    Err(err) if is_current => {
                        self.show_toast(&format!("Sync failed for {account}: {err}"));
                    }
                    _ => {}
                }
            }
            AppEvent::BatchReviewProgress {
                generation,
                done,
                total,
            } => {
                if self.job_gen.is_current(generation)
                    && matches!(self.job, DatabaseJob::ReviewingBatch { .. })
                {
                    self.job = DatabaseJob::ReviewingBatch { done, total };
                    self.refresh_banner();
                    if done > 0 && self.games_loaded && self.games.active_tab == GamesTab::Games {
                        self.trigger_games_list();
                    }
                }
            }
            AppEvent::BatchReviewDone {
                generation,
                reviewed,
                total,
                failed,
                cancelled,
            } => {
                let is_current = self.job_gen.is_current(generation);
                if is_current {
                    self.job = DatabaseJob::Idle;
                    self.job_cancel = None;
                }
                self.games.selected_ids.clear();
                self.invalidate_games_caches();
                if self.games_loaded {
                    self.refresh_active_games_tab();
                }
                self.sync_games(GamesSyncFlags::ALL);
                if is_current {
                    if cancelled {
                        self.show_toast(&format!(
                            "Batch review stopped ({reviewed}/{total} games saved)."
                        ));
                    } else if failed > 0 {
                        self.show_toast(&format!(
                            "Reviewed {reviewed}/{total} games ({failed} failed)."
                        ));
                    } else {
                        self.show_toast(&format!("Reviewed {reviewed} games with Stockfish."));
                    }
                }
            }
            AppEvent::ScoutAnalyzeProgress {
                generation,
                done,
                total,
            } => {
                if self.job_gen.is_current(generation)
                    && matches!(self.job, DatabaseJob::Scouting { .. })
                {
                    self.job = DatabaseJob::Scouting { done, total };
                    self.sync_games(GamesSyncFlags {
                        scout: true,
                        ..GamesSyncFlags::CHROME_ONLY
                    });
                }
            }
            AppEvent::ScoutAnalyzeDone {
                generation,
                report_id,
                result,
            } => {
                let is_current = self.job_gen.is_current(generation);
                if is_current {
                    self.job = DatabaseJob::Idle;
                    self.job_cancel = None;
                }
                match result {
                    Ok(report) => {
                        self.games.active_scout_id = Some(report_id);
                        self.games.scout_report = Some(report);
                        self.invalidate_games_caches();
                        self.trigger_scout_list();
                        if is_current {
                            self.show_toast("Scout report analysis updated.");
                        }
                    }
                    Err(err) => {
                        self.sync_games(GamesSyncFlags {
                            scout: true,
                            ..GamesSyncFlags::CHROME_ONLY
                        });
                        if is_current {
                            self.show_toast(&format!("Scout analysis error: {err}"));
                        }
                    }
                }
            }
            AppEvent::GymCheckDone {
                owner,
                attempt_id,
                result,
            } => {
                self.train.gym_checking = false;
                if let Ok(conn) = store::pooled(&self.paths.database) {
                    match result {
                        Ok(fb) => {
                            let _ = gym::finish(&conn, owner, attempt_id, &fb, chesscom::now());
                        }
                        Err(msg) => {
                            let _ = gym::fail(&conn, owner, attempt_id, &msg);
                        }
                    }
                    if let Ok(a) = gym::load(&conn, owner, attempt_id)
                        && let Ok(v) = gym::view(&a)
                        && self.train.active_attempt.as_ref().map(|x| x.id) == Some(attempt_id)
                    {
                        self.train.gym_interaction.last_move = parse_uci_squares(&v.played);
                        self.train.active_attempt = Some(v);
                    }
                    self.train.gym_stats = gym::stats(&conn, owner).unwrap_or_default();
                }
                self.sync_train();
            }
            AppEvent::GymDiscoveryProgress {
                generation,
                done,
                total,
                saved,
            } => {
                if self.job_gen.is_current(generation)
                    && matches!(self.job, DatabaseJob::DiscoveringTactics { .. })
                {
                    self.job = DatabaseJob::DiscoveringTactics { done, total, saved };
                    self.refresh_banner();
                }
            }
            AppEvent::GymDiscoveryDone {
                generation,
                saved,
                error,
            } => {
                let is_current = self.job_gen.is_current(generation);
                if is_current {
                    self.job = DatabaseJob::Idle;
                    self.job_cancel = None;
                }
                self.refresh_train();
                if is_current {
                    match error {
                        None => self.show_toast(&format!(
                            "Tactics discovery complete ({saved} verified tactics saved)."
                        )),
                        Some(msg) => self.show_toast(&format!("Tactics discovery: {msg}")),
                    }
                }
            }
            AppEvent::MasterEvalDone {
                session_id,
                cursor,
                eval_note,
            } => {
                let matched = self.train.active_master.as_ref().is_some_and(|s| {
                    s.id == session_id
                        && s.cursor == cursor
                        && matches!(s.phase, MasterPhase::Explaining { .. })
                });
                if matched {
                    self.voice_recorder.commit_revealed();
                    let is_cap = self
                        .train
                        .active_master
                        .as_mut()
                        .and_then(|s| s.reveal(eval_note))
                        .is_some_and(|e| e.master_san.contains('x'));
                    self.persist_active_master();
                    self.play_move_sound(is_cap);
                    self.sync_train();
                }
            }
            AppEvent::TranscriptDone {
                recording_id,
                in_history,
                result,
            } => {
                if self.train.transcribing_id.as_deref() == Some(recording_id.as_str()) {
                    self.train.transcribing_id = None;
                }
                match result {
                    Ok(text) => {
                        if let Some(ref mut s) = self.train.active_master
                            && let Some(ref mut a) = s.pending_audio
                            && a.recording_id == recording_id
                        {
                            a.transcript = Some(text.clone());
                            self.persist_active_master();
                        }
                        if in_history {
                            let _ = store::update_review_transcript(
                                &self.paths.database,
                                &recording_id,
                                &text,
                            );
                            let raw = store::reviews(&self.paths.database).unwrap_or_default();
                            self.train.reviews = parse_saved_reviews(raw);
                        }
                        self.show_toast("Voice note transcribed.");
                    }
                    Err(err) => self.show_toast(&format!("Transcription failed: {err}")),
                }
                self.sync_train();
            }
            AppEvent::SuperwhisperReady { shortcut } => {
                self.superwhisper_shortcut = shortcut;
                self.sync_dictation_ui();
            }
            AppEvent::DictationPhase { generation, phase } => {
                if !self.dictation_gen.is_current(generation) {
                    return;
                }
                if let Some((_, ref mut cur)) = self.dictation_active
                    && *cur != phase
                {
                    *cur = phase;
                    self.sync_dictation_ui();
                }
            }
            AppEvent::DictationDone {
                generation,
                outcome,
            } => {
                if !self.dictation_gen.is_current(generation) {
                    return;
                }
                let active = self.dictation_active.take();
                self.sync_dictation_ui();
                match outcome {
                    Ok(res) if res.cancelled => {}
                    Ok(res) if res.error.is_some() => {
                        if let Some(err) = res.error {
                            self.show_toast(&format!("Superwhisper: {err}"));
                        }
                    }
                    Ok(res) => {
                        if let (Some((target, _)), Some(text)) = (active, res.text) {
                            // Give Superwhisper's native Wayland/fcitx5 commit or auto-paste
                            // a brief moment to land before falling back to direct buffer insert.
                            self.pending_dictation_insert =
                                Some((Instant::now() + Duration::from_millis(240), target, text));
                        }
                    }
                    Err(err) => self.show_toast(&format!("Superwhisper: {err}")),
                }
            }
        }
    }
}

/// Live handle to a built `chess-study` GTK 4 / Libadwaita window, used by
/// in-app user-flow integration tests to inspect real widget/app state, drive
/// keyboard/board interactions, and shut down cleanly without leaking threads.
pub struct AppHandle {
    window: adw::ApplicationWindow,
    rt: Rc<RefCell<AppRuntime>>,
    closed: Rc<Cell<bool>>,
}

impl AppHandle {
    pub fn window(&self) -> &adw::ApplicationWindow {
        &self.window
    }

    pub fn press_key(&self, key: gdk::Key, mods: gdk::ModifierType) -> glib::Propagation {
        handle_window_key(&self.rt, &self.window, key, mods)
    }

    pub fn current_hub(&self) -> Hub {
        self.rt.borrow().current_hub()
    }

    pub fn switch_hub(&self, hub: Hub) {
        self.rt.borrow().switch_hub(hub);
    }

    pub fn study_fen(&self) -> String {
        self.rt.borrow().study.current_fen().to_string()
    }

    pub fn study_node(&self) -> usize {
        self.rt.borrow().study.current_node
    }

    pub fn study_nodes_len(&self) -> usize {
        self.rt.borrow().study.game.nodes.len()
    }

    pub fn study_san(&self) -> String {
        let r = self.rt.borrow();
        r.study
            .game
            .nodes
            .get(r.study.current_node)
            .map(|n| n.san.clone())
            .unwrap_or_default()
    }

    pub fn study_tab(&self) -> StudyTab {
        self.rt.borrow().study.active_tab
    }

    pub fn study_orientation(&self) -> Orientation {
        self.rt.borrow().study.orientation
    }

    pub fn study_comment(&self) -> String {
        self.rt.borrow().study.current_comment().to_string()
    }

    pub fn study_eval_bar(&self) -> bool {
        self.rt.borrow().study.show_eval_bar
    }

    pub fn study_draw_mode(&self) -> bool {
        self.rt.borrow().study.draw_mode
    }

    pub fn study_inline_comments(&self) -> bool {
        self.rt.borrow().study.show_inline_comments
    }

    pub fn study_game_id(&self) -> Option<i64> {
        self.rt.borrow().study.game_id
    }

    pub fn study_source(&self) -> Option<(i64, String, bool)> {
        self.rt
            .borrow()
            .study
            .study_source
            .as_ref()
            .map(|s| (s.id, s.title.clone(), s.is_draft))
    }

    pub fn study_linked_study(&self) -> Option<(i64, String)> {
        self.rt.borrow().study.linked_study.clone()
    }

    pub fn study_back_label(&self) -> Option<String> {
        self.rt
            .borrow()
            .study
            .back_link
            .as_ref()
            .map(|b| b.label.clone())
    }

    pub fn study_nags(&self) -> Vec<u8> {
        let r = self.rt.borrow();
        r.study
            .game
            .nodes
            .get(r.study.current_node)
            .map(|n| n.nags.clone())
            .unwrap_or_default()
    }

    pub fn study_annotations(
        &self,
    ) -> (
        Vec<chess_state::board::Highlight>,
        Vec<chess_state::board::Arrow>,
    ) {
        let r = self.rt.borrow();
        (
            r.study.interaction.highlights.clone(),
            r.study.interaction.arrows.clone(),
        )
    }

    pub fn study_engine_enabled(&self) -> bool {
        self.rt.borrow().study.engine_enabled
    }

    pub fn study_engine_best(&self) -> Option<String> {
        self.rt
            .borrow()
            .study
            .engine_result
            .as_ref()
            .map(|res| res.best_move.clone())
    }

    pub fn study_engine_lines_len(&self) -> usize {
        self.rt
            .borrow()
            .study
            .engine_result
            .as_ref()
            .map(|res| {
                res.variations
                    .len()
                    .max(usize::from(!res.best_move.is_empty()))
            })
            .unwrap_or(0)
    }

    pub fn study_play_vs_engine_active(&self) -> bool {
        self.rt.borrow().study.play_vs_engine.is_some()
    }

    pub fn study_review_moments_len(&self) -> usize {
        self.rt
            .borrow()
            .study
            .review_summary
            .as_ref()
            .map(|s| s.key_moments.len())
            .unwrap_or(0)
    }

    pub fn study_explorer_total(&self) -> Option<u64> {
        self.rt
            .borrow()
            .study
            .explorer_result
            .as_ref()
            .map(|res| res.total)
    }

    pub fn study_board_focusable(&self) -> bool {
        self.rt
            .borrow()
            .study_view
            .as_ref()
            .is_some_and(|v| v.board().widget().is_focusable())
    }

    pub fn study_board_is_promotion_open(&self) -> bool {
        self.rt
            .borrow()
            .study_view
            .as_ref()
            .is_some_and(|v| v.board().is_promotion_open())
    }

    pub fn click_study_square(&self, sq: chess_state::board::Square) {
        let view = self.rt.borrow().study_view.clone();
        if let Some(v) = view {
            v.board().click_square(sq);
        }
    }

    pub fn select_study_promotion(&self, role: chess_state::board::PieceRole) -> bool {
        let view = self.rt.borrow().study_view.clone();
        view.is_some_and(|v| v.board().select_promotion(role))
    }

    pub fn right_drag_study_squares(
        &self,
        from: chess_state::board::Square,
        to: chess_state::board::Square,
        color: chess_state::board::AnnotationColor,
    ) {
        let view = self.rt.borrow().study_view.clone();
        if let Some(v) = view {
            v.board().right_drag_squares(from, to, color);
        }
    }

    pub fn trigger_study_action(&self, action: StudyAction) {
        handle_study_action(&self.rt, action);
    }

    pub fn studies_count(&self) -> usize {
        self.rt.borrow().studies.items.len()
    }

    pub fn studies_filtered_count(&self) -> usize {
        self.rt.borrow().studies.filtered().len()
    }

    pub fn games_tab(&self) -> GamesTab {
        self.rt.borrow().games.active_tab
    }

    pub fn games_total(&self) -> u64 {
        self.rt
            .borrow()
            .games
            .search_result
            .as_ref()
            .map(|r| r.total)
            .unwrap_or(0)
    }

    pub fn games_rows_len(&self) -> usize {
        self.rt
            .borrow()
            .games
            .search_result
            .as_ref()
            .map(|r| r.games.len())
            .unwrap_or(0)
    }

    pub fn games_selected_len(&self) -> usize {
        self.rt.borrow().games.selected_ids.len()
    }

    pub fn games_has_stats(&self) -> bool {
        self.rt.borrow().games.stats_json.is_some()
    }

    pub fn games_has_insights(&self) -> bool {
        self.rt.borrow().games.insights.is_some()
    }

    pub fn games_insights_mistakes_len(&self) -> usize {
        self.rt
            .borrow()
            .games
            .insights
            .as_ref()
            .map(|i| i.patterns.len())
            .unwrap_or(0)
    }

    pub fn games_scout_reports_len(&self) -> usize {
        self.rt.borrow().games.scout_reports.len()
    }

    pub fn games_scout_loaded(&self) -> bool {
        self.rt.borrow().games.scout_report.is_some()
    }

    pub fn games_filter_chips_len(&self) -> usize {
        self.rt.borrow().games.filters.active_chips().len()
    }

    pub fn trigger_pgn_import(&self, path: PathBuf, collection: String) {
        self.rt.borrow_mut().start_pgn_import(path, collection);
    }

    pub fn trigger_games_action(&self, action: GamesAction) {
        handle_games_action(&self.rt, action);
    }

    pub fn train_tab(&self) -> TrainTab {
        self.rt.borrow().train.active_tab
    }

    pub fn train_gym_state(&self) -> Option<(String, String, Option<usize>)> {
        let r = self.rt.borrow();
        r.train
            .active_attempt
            .as_ref()
            .map(|a| (a.mode.clone(), a.state.clone(), r.train.gym_solution_node))
    }

    pub fn train_gym_eval_bar_shown(&self) -> bool {
        self.rt
            .borrow()
            .train_view
            .as_ref()
            .is_some_and(|v| v.gym_board().is_eval_bar_shown())
    }

    pub fn click_gym_square(&self, sq: chess_state::board::Square) {
        let view = self.rt.borrow().train_view.clone();
        if let Some(v) = view {
            v.gym_board().click_square(sq);
        }
    }

    pub fn train_puzzle_summary(&self) -> Option<(String, bool, usize, Option<usize>)> {
        let r = self.rt.borrow();
        r.train.active_puzzle.as_ref().map(|ap| {
            (
                ap.puzzle.id.clone(),
                ap.is_complete(),
                ap.step,
                ap.solution_cursor,
            )
        })
    }

    pub fn train_puzzle_next_uci(&self) -> Option<String> {
        let r = self.rt.borrow();
        r.train
            .active_puzzle
            .as_ref()
            .and_then(|ap| ap.puzzle.solution.get(ap.step).cloned())
    }

    pub fn train_puzzle_rating(&self) -> (i64, u64, u64) {
        let r = self.rt.borrow();
        (
            r.train.puzzle_profile.rounded_rating(),
            r.train.puzzle_profile.solved,
            r.train.puzzle_profile.streak,
        )
    }

    pub fn click_puzzle_square(&self, sq: chess_state::board::Square) {
        let view = self.rt.borrow().train_view.clone();
        if let Some(v) = view {
            v.puzzle_board().click_square(sq);
        }
    }

    pub fn train_master_phase(&self) -> Option<(String, usize, usize)> {
        let r = self.rt.borrow();
        r.train.active_master.as_ref().map(|m| {
            let phase = match m.phase {
                MasterPhase::Choosing => "choosing",
                MasterPhase::Explaining { .. } => "explaining",
                MasterPhase::Revealed => "revealed",
                MasterPhase::Complete => "complete",
            };
            (phase.to_string(), m.cursor, m.entries.len())
        })
    }

    pub fn train_master_expected_uci(&self) -> Option<String> {
        let r = self.rt.borrow();
        let ms = r.train.active_master.as_ref()?;
        let nid = *ms.mainline.get(ms.cursor + 1)?;
        ms.game.nodes.get(nid).map(|n| n.uci.clone())
    }

    pub fn train_has_resumable_master(&self) -> bool {
        self.rt.borrow().train.resumable_session.is_some()
    }

    pub fn train_history_len(&self) -> usize {
        self.rt.borrow().train.reviews.len()
    }

    pub fn click_master_square(&self, sq: chess_state::board::Square) {
        let view = self.rt.borrow().train_view.clone();
        if let Some(v) = view {
            v.master_board().click_square(sq);
        }
    }

    pub fn click_picker_square(&self, sq: chess_state::board::Square) {
        let view = self.rt.borrow().train_view.clone();
        if let Some(v) = view {
            v.picker_board().click_square(sq);
        }
    }

    pub fn trigger_train_action(&self, action: TrainAction) {
        handle_train_action(&self.rt, action);
    }

    pub fn repertoire_chapters_len(&self) -> usize {
        self.rt.borrow().repertoire.chapters.len()
    }

    pub fn repertoire_current_node(&self) -> usize {
        self.rt.borrow().repertoire.current_node
    }

    pub fn repertoire_drill_state(&self) -> Option<(usize, usize, bool, Option<String>)> {
        let r = self.rt.borrow();
        r.repertoire.drill.as_ref().map(|d| {
            let expected = d.current().and_then(|p| p.expected_ucis.first().cloned());
            (d.cursor, d.prompts.len(), d.is_complete(), expected)
        })
    }

    pub fn click_repertoire_square(&self, sq: chess_state::board::Square) {
        let view = self.rt.borrow().repertoire_view.clone();
        if let Some(v) = view {
            v.board().click_square(sq);
        }
    }

    pub fn trigger_repertoire_action(&self, action: RepertoireAction) {
        handle_repertoire_action(&self.rt, action);
    }

    pub fn set_layout_for_size(&self, w: i32, h: i32) {
        self.window.set_default_size(w, h);
        self.window.allocate(w, h, -1, None);
        let r = self.rt.borrow();
        if let Some(ref sv) = r.study_view {
            sv.set_layout_width(w <= 760, w <= 1100);
        }
        if let Some(ref stv) = r.studies_view {
            stv.set_narrow(w <= 760);
        }
        if let Some(ref gv) = r.games_view {
            gv.set_narrow(w <= 760);
        }
        if let Some(ref tv) = r.train_view {
            tv.set_layout(w <= 760, w <= 1100);
        }
        if let Some(ref rv) = r.repertoire_view {
            rv.set_layout(w <= 760, w <= 1100);
        }
    }

    pub fn job_is_active(&self) -> bool {
        self.rt.borrow().job.is_active()
    }

    pub fn config_snapshot(&self) -> AppConfig {
        self.rt.borrow().config.borrow().clone()
    }

    pub fn flush_pending_saves(&self) {
        let mut r = self.rt.borrow_mut();
        if r.pending_config_save_at.is_some() {
            r.save_config_now();
        }
        if r.pending_game_save_at.is_some() {
            r.flush_game_save();
        }
    }

    pub fn recent_toasts(&self) -> Vec<String> {
        self.rt.borrow().recent_toasts.borrow().clone()
    }

    pub fn clear_toasts(&self) {
        self.rt.borrow().recent_toasts.borrow_mut().clear();
    }

    pub fn close(&self) {
        if !self.closed.replace(true) {
            self.rt.borrow_mut().shutdown();
        }
        if let Some(dialog) = self.window.visible_dialog() {
            dialog.force_close();
        }
        self.window.close();
    }
}

impl Drop for AppHandle {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn build_window(gtk_app: &adw::Application, paths: AppPaths, startup_warning: Option<String>) {
    let _ = build_window_inner(gtk_app, paths, startup_warning, false);
}

pub fn build_window_handle(
    gtk_app: &adw::Application,
    paths: AppPaths,
    startup_warning: Option<String>,
    quiet: bool,
) -> AppHandle {
    let (window, rt, closed) = build_window_inner(gtk_app, paths, startup_warning, quiet);
    AppHandle { window, rt, closed }
}

fn build_window_inner(
    gtk_app: &adw::Application,
    paths: AppPaths,
    startup_warning: Option<String>,
    quiet: bool,
) -> (
    adw::ApplicationWindow,
    Rc<RefCell<AppRuntime>>,
    Rc<Cell<bool>>,
) {
    let config = Rc::new(RefCell::new(AppConfig::load(&paths.config_file)));
    let theme = ThemeController::install(config.borrow().theme_mode);
    let assets = Rc::new(RefCell::new(AssetCache::new(paths.clone())));

    let (tx, rx) = mpsc::channel::<AppEvent>();
    let (eng_tx, eng_rx) = mpsc::channel::<EngineEvent>();
    let tx_fwd = tx.clone();
    thread::Builder::new()
        .name("chess-engine-fwd".into())
        .spawn(move || {
            while let Ok(ev) = eng_rx.recv() {
                if tx_fwd.send(AppEvent::Engine(ev)).is_err() {
                    break;
                }
            }
        })
        .ok();
    let engine_svc = EngineService::new(eng_tx);

    let mut study = StudyState {
        show_eval_bar: config.borrow().show_eval_bar,
        multipv: config.borrow().engine_multipv,
        ..Default::default()
    };
    study.engine_state = if config.borrow().effective_engine_path().is_some() {
        EngineWorkerState::Idle
    } else {
        EngineWorkerState::Unset
    };

    // Root window — zero rigid minimum width/height so Hyprland narrow splits fit smoothly.
    let window = adw::ApplicationWindow::builder()
        .application(gtk_app)
        .title("Chess Study")
        .default_width(1160)
        .default_height(740)
        .build();

    let view_stack = adw::ViewStack::builder().hhomogeneous(false).build();
    let switcher = adw::ViewSwitcher::builder()
        .stack(&view_stack)
        .policy(adw::ViewSwitcherPolicy::Wide)
        .build();

    let header = adw::HeaderBar::builder()
        .title_widget(&switcher)
        .css_classes(["chess-header"])
        .build();

    let brand_label = gtk::Label::builder()
        .label("Chess Study")
        .margin_start(6)
        .css_classes(["chess-brand", "dim-label"])
        .build();
    header.pack_start(&brand_label);

    let palette_btn = gtk::Button::builder()
        .icon_name("system-search-symbolic")
        .tooltip_text("Command Palette (Ctrl+K)")
        .css_classes(["flat"])
        .build();
    let engine_pill = gtk::Button::builder()
        .label("● SF")
        .css_classes(["flat", "chess-engine-pill"])
        .build();
    let settings_btn = gtk::Button::builder()
        .icon_name("emblem-system-symbolic")
        .tooltip_text("Preferences (Ctrl+,)")
        .css_classes(["flat"])
        .build();
    header.pack_end(&settings_btn);
    header.pack_end(&engine_pill);
    header.pack_end(&palette_btn);

    // Slim dismissible background-job banner
    let banner_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .visible(false)
        .css_classes(["chess-banner"])
        .build();
    let spinner = gtk::Spinner::builder().spinning(true).build();
    let banner_label = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "tabular-nums"])
        .build();
    let banner_stop = gtk::Button::builder()
        .label("Stop")
        .css_classes(["flat", "destructive-action"])
        .build();
    banner_box.append(&spinner);
    banner_box.append(&banner_label);
    banner_box.append(&banner_stop);

    let toast_overlay = adw::ToastOverlay::new();
    let body_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .vexpand(true)
        .hexpand(true)
        .build();
    body_box.append(&banner_box);
    body_box.append(&view_stack);
    toast_overlay.set_child(Some(&body_box));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&toast_overlay));
    window.set_content(Some(&toolbar));

    let audio_player = AudioPlayer::new(&paths.audio_dir);
    let voice_recorder = VoiceRecorderController::new(paths.audio_dir.clone());
    let rt = Rc::new(RefCell::new(AppRuntime {
        paths,
        quiet,
        recent_toasts: RefCell::new(Vec::new()),
        config: Rc::clone(&config),
        theme: Some(theme),
        audio_player,
        voice_recorder,
        study,
        studies: StudiesState::default(),
        studies_loaded: false,
        games: GamesState::default(),
        games_loaded: false,
        train: {
            let mut t = TrainState::new();
            t.picker_seconds = config.borrow().guess_think_seconds;
            t
        },
        train_loaded: false,
        repertoire: RepertoireState::default(),
        repertoire_loaded: false,
        job: DatabaseJob::Idle,
        job_gen: GenCounter::default(),
        job_cancel: None,
        gym_check_cancel: Arc::new(AtomicBool::new(false)),
        whisper_cancel: Arc::new(AtomicBool::new(false)),
        superwhisper_exe: superwhisper::detect_superwhisper(),
        superwhisper_shortcut: None,
        dictation_gen: GenCounter::default(),
        dictation_cancel: Arc::new(AtomicBool::new(false)),
        dictation_active: None,
        pending_dictation_insert: None,
        record_gen: GenCounter::default(),
        picker_gen: GenCounter::default(),
        picker_cancel: Arc::new(AtomicBool::new(false)),
        puzzle_gen: GenCounter::default(),
        puzzle_cancel: Arc::new(AtomicBool::new(false)),
        puzzles_source_initialized: false,
        explorer_cancel: Arc::new(AtomicBool::new(false)),
        master_explorer_cache: HashMap::new(),
        games_list_cancel: Arc::new(AtomicBool::new(false)),
        engine_svc: Some(engine_svc),
        tx,
        pending_rail_at: None,
        pending_explorer_at: None,
        pending_games_search_at: None,
        pending_config_save_at: None,
        pending_game_save_at: None,
        last_master_tick: Instant::now(),
        window: window.clone(),
        toast_overlay,
        view_stack: view_stack.clone(),
        engine_pill: engine_pill.clone(),
        banner_box,
        banner_label,
        study_view: None,
        studies_view: None,
        games_view: None,
        train_view: None,
        repertoire_view: None,
    }));

    // Study hub
    let study_view = {
        let rt_ref = rt.borrow();
        let palette = rt_ref
            .theme
            .as_ref()
            .expect("theme installed")
            .palette()
            .clone();
        let rt_cb = Rc::clone(&rt);
        Rc::new(StudyView::new(
            &rt_ref.study,
            &config.borrow(),
            &palette,
            Rc::clone(&assets),
            move |action| handle_study_action(&rt_cb, action),
        ))
    };
    rt.borrow_mut().study_view = Some(Rc::clone(&study_view));

    let studies_view = {
        let rt_ref = rt.borrow();
        let rt_cb = Rc::clone(&rt);
        Rc::new(StudiesView::new(&rt_ref.studies, move |action| {
            handle_studies_action(&rt_cb, action);
        }))
    };
    rt.borrow_mut().studies_view = Some(Rc::clone(&studies_view));

    let games_view = {
        let rt_ref = rt.borrow();
        let palette = rt_ref
            .theme
            .as_ref()
            .expect("theme installed")
            .palette()
            .clone();
        let rt_cb = Rc::clone(&rt);
        Rc::new(GamesView::new(&rt_ref.games, &palette, move |action| {
            handle_games_action(&rt_cb, action);
        }))
    };
    rt.borrow_mut().games_view = Some(Rc::clone(&games_view));

    let train_view = {
        let rt_ref = rt.borrow();
        let palette = rt_ref
            .theme
            .as_ref()
            .expect("theme installed")
            .palette()
            .clone();
        let rt_cb = Rc::clone(&rt);
        Rc::new(TrainView::new(
            &rt_ref.train,
            &config.borrow(),
            &palette,
            Rc::clone(&assets),
            move |action| handle_train_action(&rt_cb, action),
        ))
    };
    rt.borrow_mut().train_view = Some(Rc::clone(&train_view));

    let repertoire_view = {
        let rt_ref = rt.borrow();
        let palette = rt_ref
            .theme
            .as_ref()
            .expect("theme installed")
            .palette()
            .clone();
        let rt_cb = Rc::clone(&rt);
        Rc::new(RepertoireView::new(
            &config.borrow(),
            &palette,
            assets,
            move |action| handle_repertoire_action(&rt_cb, action),
        ))
    };
    rt.borrow_mut().repertoire_view = Some(Rc::clone(&repertoire_view));

    view_stack.add_titled_with_icon(
        study_view.widget(),
        Some(Hub::Study.id()),
        Hub::Study.title(),
        Hub::Study.icon_name(),
    );
    view_stack.add_titled_with_icon(
        studies_view.widget(),
        Some(Hub::Studies.id()),
        Hub::Studies.title(),
        Hub::Studies.icon_name(),
    );
    view_stack.add_titled_with_icon(
        games_view.widget(),
        Some(Hub::Games.id()),
        Hub::Games.title(),
        Hub::Games.icon_name(),
    );
    view_stack.add_titled_with_icon(
        train_view.widget(),
        Some(Hub::Train.id()),
        Hub::Train.title(),
        Hub::Train.icon_name(),
    );
    view_stack.add_titled_with_icon(
        repertoire_view.widget(),
        Some(Hub::Repertoire.id()),
        Hub::Repertoire.title(),
        Hub::Repertoire.icon_name(),
    );
    // Lazily load each hub the first time the user visits it.
    // Dispatched via idle callback so programmatic `rt.borrow().switch_hub(...)` never re-enters `rt`.
    {
        let rt_hub = Rc::clone(&rt);
        view_stack.connect_visible_child_name_notify(move |stack| {
            let Some(name) = stack.visible_child_name().map(|s| s.to_string()) else {
                return;
            };
            let rt_idle = Rc::clone(&rt_hub);
            glib::idle_add_local_once(move || {
                let Ok(mut r) = rt_idle.try_borrow_mut() else {
                    return;
                };
                match name.as_str() {
                    "studies" if r.studies_view.is_some() => {
                        if r.pending_game_save_at.is_some() {
                            r.flush_game_save();
                        }
                        if !r.studies_loaded {
                            r.refresh_studies();
                        } else {
                            r.sync_studies();
                        }
                    }
                    "games" if r.games_view.is_some() => {
                        if !r.games_loaded {
                            r.refresh_active_games_tab();
                        } else {
                            r.sync_games(GamesSyncFlags::CHROME_ONLY);
                        }
                    }
                    "train" if r.train_view.is_some() => {
                        r.last_master_tick = Instant::now();
                        if !r.train_loaded {
                            r.refresh_train();
                        } else {
                            r.sync_train();
                        }
                    }
                    "repertoire" if r.repertoire_view.is_some() => {
                        if !r.repertoire_loaded {
                            r.refresh_repertoire();
                        } else {
                            r.sync_repertoire();
                        }
                    }
                    _ => {}
                }
            });
        });
    }

    // Responsive Hyprland tiling breakpoints:
    // - `>= 1100px`: wide 420px tool pane + brand wordmark + wide switcher
    // - `760..1099px`: compact 336px tool pane (compact switcher below 960px)
    // - `< 760px`: vertical stack (board on top, tool pane below)
    let is_compact_pane = Rc::new(Cell::new(false));
    let is_stacked = Rc::new(Cell::new(false));

    let bp_wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        1100.0,
        adw::LengthUnit::Px,
    ));
    {
        let sv = Rc::clone(&study_view);
        let tv = Rc::clone(&train_view);
        let rv = Rc::clone(&repertoire_view);
        let compact = Rc::clone(&is_compact_pane);
        let stacked = Rc::clone(&is_stacked);
        bp_wide.connect_apply(move |_| {
            compact.set(true);
            sv.set_layout_width(stacked.get(), true);
            tv.set_layout(stacked.get(), true);
            rv.set_layout(stacked.get(), true);
        });
        let sv = Rc::clone(&study_view);
        let tv = Rc::clone(&train_view);
        let rv = Rc::clone(&repertoire_view);
        let compact = Rc::clone(&is_compact_pane);
        let stacked = Rc::clone(&is_stacked);
        bp_wide.connect_unapply(move |_| {
            compact.set(false);
            sv.set_layout_width(stacked.get(), false);
            tv.set_layout(stacked.get(), false);
            rv.set_layout(stacked.get(), false);
        });
    }
    window.add_breakpoint(bp_wide);

    let bp_medium = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        960.0,
        adw::LengthUnit::Px,
    ));
    {
        let sw = switcher.clone();
        let brand = brand_label.clone();
        bp_medium.connect_apply(move |_| {
            sw.set_policy(adw::ViewSwitcherPolicy::Narrow);
            brand.set_visible(false);
        });
        let sw = switcher.clone();
        let brand = brand_label.clone();
        bp_medium.connect_unapply(move |_| {
            sw.set_policy(adw::ViewSwitcherPolicy::Wide);
            brand.set_visible(true);
        });
    }
    window.add_breakpoint(bp_medium);

    let bp_narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        760.0,
        adw::LengthUnit::Px,
    ));
    {
        let sv = Rc::clone(&study_view);
        let stv = Rc::clone(&studies_view);
        let gv = Rc::clone(&games_view);
        let tv = Rc::clone(&train_view);
        let rv = Rc::clone(&repertoire_view);
        let compact = Rc::clone(&is_compact_pane);
        let stacked = Rc::clone(&is_stacked);
        bp_narrow.connect_apply(move |_| {
            stacked.set(true);
            sv.set_layout_width(true, compact.get());
            stv.set_narrow(true);
            gv.set_narrow(true);
            tv.set_layout(true, compact.get());
            rv.set_layout(true, compact.get());
        });
        let sv = Rc::clone(&study_view);
        let stv = Rc::clone(&studies_view);
        let gv = Rc::clone(&games_view);
        let tv = Rc::clone(&train_view);
        let rv = Rc::clone(&repertoire_view);
        let compact = Rc::clone(&is_compact_pane);
        let stacked = Rc::clone(&is_stacked);
        bp_narrow.connect_unapply(move |_| {
            stacked.set(false);
            sv.set_layout_width(false, compact.get());
            stv.set_narrow(false);
            gv.set_narrow(false);
            tv.set_layout(false, compact.get());
            rv.set_layout(false, compact.get());
        });
    }
    window.add_breakpoint(bp_narrow);

    // Header actions
    {
        let rt = Rc::clone(&rt);
        palette_btn.connect_clicked(move |_| open_palette(&rt));
    }
    {
        let rt = Rc::clone(&rt);
        settings_btn.connect_clicked(move |_| open_settings(&rt));
    }
    {
        let rt = Rc::clone(&rt);
        engine_pill.connect_clicked(move |_| open_settings(&rt));
    }
    {
        let rt = Rc::clone(&rt);
        banner_stop.connect_clicked(move |_| rt.borrow_mut().stop_active_job());
    }

    // Global & Study keyboard shortcuts (Capture phase so move-stepping arrows
    // always navigate moves even when a non-text widget like a button or list
    // holds focus, while still yielding to dialogs, popovers, and text inputs).
    let key_ctrl = gtk::EventControllerKey::new();
    key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let rt = Rc::clone(&rt);
        let win = window.clone();
        key_ctrl
            .connect_key_pressed(move |_, key, _, mods| handle_window_key(&rt, &win, key, mods));
    }
    window.add_controller(key_ctrl);

    // Drag-and-drop external `.pgn` files (supports both Wayland `FileList` and single `gio::File`)
    let pgn_drop = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
    pgn_drop.set_types(&[gdk::FileList::static_type(), gio::File::static_type()]);
    {
        let rt = Rc::clone(&rt);
        pgn_drop.connect_drop(move |_, value, _, _| {
            let files: Vec<gio::File> = if let Ok(list) = value.get::<gdk::FileList>() {
                list.files()
            } else if let Ok(file) = value.get::<gio::File>() {
                vec![file]
            } else {
                return false;
            };
            let pgn_paths: Vec<PathBuf> = files
                .into_iter()
                .filter_map(|f| f.path())
                .filter(|p| {
                    p.extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("pgn"))
                })
                .collect();
            let Some(path) = pgn_paths.first().cloned() else {
                rt.borrow()
                    .show_toast("Drop a .pgn file to import games into a database.");
                return false;
            };
            if pgn_paths.len() > 1 {
                rt.borrow()
                    .show_toast("Importing first dropped .pgn file (import one file at a time).");
            }
            let collection = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Imported")
                .to_string();
            rt.borrow_mut().start_pgn_import(path, collection);
            true
        });
    }
    window.add_controller(pgn_drop);

    // Tear down timer, warm Stockfish workers, theme watcher, and Rc cycles cleanly on close
    let closed = Rc::new(Cell::new(false));
    {
        let rt = Rc::clone(&rt);
        let closed = Rc::clone(&closed);
        window.connect_close_request(move |_| {
            closed.set(true);
            rt.borrow_mut().shutdown();
            glib::Propagation::Proceed
        });
    }

    // Initial database list, gentle rail eval warmup, Superwhisper detection, & UI render
    {
        let mut r = rt.borrow_mut();
        r.refresh_databases();
        if r.study.show_eval_bar && !r.study.engine_enabled && r.effective_engine().is_some() {
            r.pending_rail_at = Some(Instant::now() + Duration::from_millis(120));
        }
        r.sync_study(SyncFlags::ALL);
        r.sync_dictation_ui();
        if !r.quiet
            && std::env::var_os("OMARCHY_LOOK_SCREENSHOT").is_none()
            && let Some(exe) = r.superwhisper_exe.clone()
        {
            let tx = r.tx.clone();
            thread::spawn(move || {
                if let Ok(st) = superwhisper::query_status(&exe) {
                    let _ = tx.send(AppEvent::SuperwhisperReady {
                        shortcut: st.toggle_shortcut,
                    });
                }
            });
        }
    }

    // Main-thread event pump (async worker messages, live Omarchy theme reload, debounces)
    {
        let rt = Rc::clone(&rt);
        let closed = Rc::clone(&closed);
        glib::timeout_add_local(Duration::from_millis(33), move || {
            if closed.get() {
                return glib::ControlFlow::Break;
            }
            let mut deferred_dictation: Option<(DictationTarget, String)> = None;
            {
                let mut r = rt.borrow_mut();
                let theme_changed = r.theme.as_mut().is_some_and(ThemeController::poll_update);
                if theme_changed {
                    r.sync_study(SyncFlags::THEME);
                    r.sync_games(GamesSyncFlags::ALL);
                    if r.train_loaded {
                        r.sync_train();
                    }
                    if r.repertoire_loaded {
                        r.sync_repertoire();
                    }
                }
                let now = Instant::now();
                // Live ~30 Hz voice recorder RMS peak meter update
                if r.voice_recorder.is_recording() {
                    let (active, lvl, secs) = r.voice_recorder.poll_meter();
                    r.train.recording_active = active;
                    r.train.recording_level = lvl;
                    r.train.recording_secs = secs;
                    if let (Some(tv), Some(theme)) = (&r.train_view, &r.theme) {
                        tv.update_meter(active, lvl, secs, theme.palette());
                    }
                }
                // 1 Hz Guess-the-Move thinking countdown timer (only ticks while actively viewing Guess the Move)
                if now.duration_since(r.last_master_tick) >= Duration::from_secs(1) {
                    r.last_master_tick = now;
                    let viewing_guess =
                        r.current_hub() == Hub::Train && r.train.active_tab == TrainTab::GuessMove;
                    let unlocked_now = if viewing_guess
                        && let Some(ref mut ms) = r.train.active_master
                        && matches!(ms.phase, MasterPhase::Choosing)
                        && ms.seconds_left > 0
                    {
                        ms.seconds_left -= 1;
                        let left = ms.seconds_left;
                        if let Some(ref tv) = r.train_view {
                            tv.update_timer_label(left);
                        }
                        left == 0
                    } else {
                        false
                    };
                    if unlocked_now {
                        r.play_move_sound(false);
                        r.sync_train();
                    }
                }
                if let Some(deadline) = r.pending_rail_at
                    && now >= deadline
                {
                    r.trigger_rail_now();
                }
                if let Some(deadline) = r.pending_explorer_at
                    && now >= deadline
                {
                    r.trigger_explorer();
                }
                if let Some(deadline) = r.pending_games_search_at
                    && now >= deadline
                {
                    r.pending_games_search_at = None;
                    match r.games.active_tab {
                        GamesTab::Games => r.trigger_games_list(),
                        GamesTab::Openings => r.sync_games(GamesSyncFlags {
                            openings: true,
                            filters: true,
                            ..GamesSyncFlags::CHROME_ONLY
                        }),
                        _ => {}
                    }
                }
                if let Some(deadline) = r.pending_config_save_at
                    && now >= deadline
                {
                    r.save_config_now();
                }
                if let Some(deadline) = r.pending_game_save_at
                    && now >= deadline
                {
                    r.flush_game_save();
                }
                if let Some((deadline, _, _)) = &r.pending_dictation_insert
                    && now >= *deadline
                    && let Some((_, target, text)) = r.pending_dictation_insert.take()
                {
                    deferred_dictation = Some((target, text));
                }
                let mut drained = Vec::new();
                while let Ok(ev) = rx.try_recv() {
                    drained.push(ev);
                }
                for ev in drained {
                    r.handle_event(ev);
                }
            }
            if let Some((target, text)) = deferred_dictation {
                apply_dictated_fallback(&rt, target, &text);
            }
            glib::ControlFlow::Continue
        });
    }

    window.present();
    // Keep keyboard arrows stepping moves immediately rather than showing an
    // unintended focus rectangle on e2 until the user presses Tab.
    gtk::prelude::GtkWindowExt::set_focus(&window, gtk::Widget::NONE);
    if let Some(warning) = startup_warning {
        rt.borrow().show_toast(&warning);
    }

    maybe_schedule_look_screenshot(
        &rt,
        &window,
        &switcher,
        &brand_label,
        &study_view,
        &studies_view,
        &games_view,
        &train_view,
        &repertoire_view,
    );

    (window, rt, closed)
}

/// Supports Omarchy's `omarchy agent look app` offscreen screenshot protocol
/// when `OMARCHY_LOOK_SCREENSHOT` names an output PNG path.
#[allow(clippy::too_many_arguments)]
fn maybe_schedule_look_screenshot(
    rt: &Rc<RefCell<AppRuntime>>,
    window: &adw::ApplicationWindow,
    switcher: &adw::ViewSwitcher,
    brand_label: &gtk::Label,
    study_view: &Rc<StudyView>,
    studies_view: &Rc<StudiesView>,
    games_view: &Rc<GamesView>,
    train_view: &Rc<TrainView>,
    repertoire_view: &Rc<RepertoireView>,
) {
    let Some(out_path) = std::env::var_os("OMARCHY_LOOK_SCREENSHOT").map(PathBuf::from) else {
        return;
    };
    let (w, h) = std::env::var("OMARCHY_LOOK_SIZE")
        .ok()
        .and_then(|s| {
            let (ws, hs) = s.split_once('x')?;
            Some((ws.parse::<i32>().ok()?, hs.parse::<i32>().ok()?))
        })
        .map(|(w, h)| (w.clamp(320, 3840), h.clamp(320, 2160)))
        .unwrap_or((1280, 800));
    let delay_ms = std::env::var("OMARCHY_LOOK_DELAY_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(400)
        .clamp(100, 20_000);
    let keys = std::env::var("OMARCHY_LOOK_KEYS").unwrap_or_default();

    window.set_default_size(w, h);
    window.set_size_request(w, h);
    // Apply exact breakpoint state deterministically when rendering offscreen without frame ticks.
    if w <= 960 {
        switcher.set_policy(adw::ViewSwitcherPolicy::Narrow);
        brand_label.set_visible(false);
    }
    study_view.disable_transitions_for_capture();
    study_view.set_layout_width(w <= 760, w <= 1100);
    studies_view.disable_transitions_for_capture();
    studies_view.set_narrow(w <= 760);
    games_view.disable_transitions_for_capture();
    games_view.set_narrow(w <= 760);
    train_view.disable_transitions_for_capture();
    train_view.set_layout(w <= 760, w <= 1100);
    repertoire_view.set_layout(w <= 760, w <= 1100);

    // Apply optional scripted actions early so async engine/explorer jobs can settle before capture.
    if !keys.trim().is_empty() {
        let rt_keys = Rc::clone(rt);
        let win_keys = window.clone();
        glib::timeout_add_local_once(Duration::from_millis(80), move || {
            apply_look_actions(&rt_keys, &win_keys, &keys);
        });
    }

    let rt_cap = Rc::clone(rt);
    let win_cap = window.clone();
    glib::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
        use gtk::prelude::GskRendererExt;
        // Allocate twice so idle stage-inset alignment callbacks settle into exact layout.
        for _ in 0..3 {
            win_cap.allocate(w, h, -1, None);
            while glib::MainContext::default().pending() {
                glib::MainContext::default().iteration(false);
            }
        }
        win_cap.allocate(w, h, -1, None);

        let snap = gtk::Snapshot::new();
        let bounds = gtk::graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
        let (r, g, b) = rt_cap
            .borrow()
            .theme
            .as_ref()
            .map(|t| t.palette().background.to_floats())
            .unwrap_or((0.15, 0.15, 0.16));
        snap.append_color(&gdk::RGBA::new(r as f32, g as f32, b as f32, 1.0), &bounds);

        let mut child = win_cap.first_child();
        while let Some(c) = child {
            if c.is_visible() {
                win_cap.snapshot_child(&c, &snap);
            }
            child = c.next_sibling();
        }
        if let Some(node) = snap.to_node() {
            let renderer = gtk::gsk::CairoRenderer::new();
            if renderer.realize(gdk::Surface::NONE).is_ok() {
                let tex = renderer.render_texture(&node, Some(&bounds));
                if let Err(err) = tex.save_to_png(&out_path) {
                    eprintln!("chess-study: failed saving screenshot: {err}");
                }
                renderer.unrealize();
            }
        }
        rt_cap.borrow_mut().shutdown();
        if let Some(dialog) = win_cap.visible_dialog() {
            dialog.force_close();
        }
        win_cap.close();
        if let Some(app) = win_cap.application() {
            app.quit();
        }
    });
}

fn apply_look_actions(rt: &Rc<RefCell<AppRuntime>>, win: &adw::ApplicationWindow, spec: &str) {
    for tok in spec.split_whitespace() {
        match tok {
            "Ctrl+K" => open_palette(rt),
            "Ctrl+," => open_settings(rt),
            "?" => palette::show_shortcuts_dialog(win),
            "Ctrl+1" => rt.borrow().switch_hub(Hub::Study),
            "Ctrl+2" => {
                rt.borrow_mut().refresh_studies();
                rt.borrow().switch_hub(Hub::Studies);
            }
            "Ctrl+3" => rt.borrow().switch_hub(Hub::Games),
            "Ctrl+4" => rt.borrow().switch_hub(Hub::Train),
            "Ctrl+5" => rt.borrow().switch_hub(Hub::Repertoire),
            "studies" => {
                rt.borrow_mut().refresh_studies();
                rt.borrow().switch_hub(Hub::Studies);
            }
            "study:save_copy" => handle_study_action(rt, StudyAction::SaveCopyAsStudy),
            "f" | "F" => handle_study_action(rt, StudyAction::FlipBoard),
            "e" | "E" => {
                let next = !rt.borrow().study.engine_enabled;
                handle_study_action(rt, StudyAction::EngineToggle(next));
            }
            "ArrowLeft" | "Left" | "h" => handle_study_action(rt, StudyAction::StepPrev),
            "ArrowRight" | "Right" | "l" => handle_study_action(rt, StudyAction::StepNext),
            "Home" => handle_study_action(rt, StudyAction::StepFirst),
            "End" => handle_study_action(rt, StudyAction::StepLast),
            "tab:moves" => handle_study_action(rt, StudyAction::SwitchTab(StudyTab::Moves)),
            "tab:explorer" => handle_study_action(rt, StudyAction::SwitchTab(StudyTab::Explorer)),
            "explorer:masters" => {
                handle_study_action(rt, StudyAction::SwitchTab(StudyTab::Explorer));
                handle_study_action(
                    rt,
                    StudyAction::ExplorerSetSource(ExplorerSource::LichessMasters),
                );
            }
            "explorer:local" => {
                handle_study_action(rt, StudyAction::SwitchTab(StudyTab::Explorer));
                handle_study_action(rt, StudyAction::ExplorerSetSource(ExplorerSource::Local));
            }
            "tab:engine" => handle_study_action(rt, StudyAction::SwitchTab(StudyTab::Engine)),
            "tab:review" => handle_study_action(rt, StudyAction::SwitchTab(StudyTab::Review)),
            "games:games" => {
                rt.borrow().switch_hub(Hub::Games);
                handle_games_action(rt, GamesAction::SwitchTab(GamesTab::Games));
            }
            "games:overview" => {
                rt.borrow().switch_hub(Hub::Games);
                handle_games_action(rt, GamesAction::SwitchTab(GamesTab::Overview));
            }
            "games:openings" => {
                rt.borrow().switch_hub(Hub::Games);
                handle_games_action(rt, GamesAction::SwitchTab(GamesTab::Openings));
            }
            "games:insights" => {
                rt.borrow().switch_hub(Hub::Games);
                handle_games_action(rt, GamesAction::SwitchTab(GamesTab::Insights));
            }
            "games:scout" => {
                rt.borrow().switch_hub(Hub::Games);
                handle_games_action(rt, GamesAction::SwitchTab(GamesTab::Scout));
            }
            "games:accounts" => {
                rt.borrow().switch_hub(Hub::Games);
                open_accounts_dialog(rt);
            }
            "games:masters_dialog" => {
                rt.borrow().switch_hub(Hub::Games);
                open_masters_dialog(rt);
            }
            "games:multi_speed" => {
                rt.borrow().switch_hub(Hub::Games);
                handle_games_action(
                    rt,
                    GamesAction::ToggleSpeed {
                        speed: "classical".into(),
                        active: true,
                    },
                );
                handle_games_action(
                    rt,
                    GamesAction::ToggleSpeed {
                        speed: "rapid".into(),
                        active: true,
                    },
                );
                if let Some(ref gv) = rt.borrow().games_view {
                    gv.open_speed_popover();
                }
            }
            "rep:home" => {
                rt.borrow_mut().refresh_repertoire();
                rt.borrow().switch_hub(Hub::Repertoire);
            }
            "rep:drill" => {
                rt.borrow_mut().refresh_repertoire();
                rt.borrow().switch_hub(Hub::Repertoire);
                handle_repertoire_action(rt, RepertoireAction::StartDrill { due_only: false });
            }
            "train:gym" => {
                rt.borrow_mut().refresh_train();
                rt.borrow().switch_hub(Hub::Train);
                handle_train_action(rt, TrainAction::SwitchTab(TrainTab::Gym));
            }
            "train:gym_tactics" => {
                rt.borrow_mut().refresh_train();
                rt.borrow().switch_hub(Hub::Train);
                handle_train_action(rt, TrainAction::SwitchTab(TrainTab::Gym));
                handle_train_action(rt, TrainAction::GymStart("tactics".into()));
            }
            "train:gym_reveal" => {
                handle_train_action(rt, TrainAction::GymReveal);
            }
            "train:puzzles" => {
                rt.borrow_mut().refresh_train();
                rt.borrow().switch_hub(Hub::Train);
                handle_train_action(rt, TrainAction::SwitchTab(TrainTab::Puzzles));
            }
            "train:puzzles_daily" => {
                rt.borrow_mut().refresh_train();
                rt.borrow().switch_hub(Hub::Train);
                handle_train_action(rt, TrainAction::SwitchTab(TrainTab::Puzzles));
                handle_train_action(rt, TrainAction::PuzzleLoadDaily);
            }
            "train:puzzles_pack_dialog" => {
                rt.borrow_mut().refresh_train();
                rt.borrow().switch_hub(Hub::Train);
                handle_train_action(rt, TrainAction::SwitchTab(TrainTab::Puzzles));
                open_puzzle_pack_dialog(rt);
            }
            "train:guess" => {
                rt.borrow_mut().refresh_train();
                rt.borrow().switch_hub(Hub::Train);
                handle_train_action(rt, TrainAction::SwitchTab(TrainTab::GuessMove));
            }
            "train:guess_position" => {
                rt.borrow_mut().refresh_train();
                rt.borrow().switch_hub(Hub::Train);
                handle_train_action(rt, TrainAction::SwitchTab(TrainTab::GuessMove));
                handle_train_action(rt, TrainAction::PickerTogglePosition(true));
                for uci in ["e2e4", "c7c5", "g1f3", "d7d6"] {
                    handle_train_action(rt, TrainAction::PickerPositionMove(uci.into()));
                }
            }
            "study:explorer_guess" => {
                rt.borrow().switch_hub(Hub::Study);
                handle_study_action(rt, StudyAction::SwitchTab(StudyTab::Explorer));
                for uci in ["e2e4", "c7c5", "g1f3"] {
                    handle_study_action(rt, StudyAction::PlayUci(uci.into()));
                }
            }
            "train:guess_resume" => {
                rt.borrow_mut().refresh_train();
                rt.borrow().switch_hub(Hub::Train);
                handle_train_action(rt, TrainAction::SwitchTab(TrainTab::GuessMove));
                handle_train_action(rt, TrainAction::MasterResumeSaved);
            }
            "train:guess_locked" => {
                rt.borrow_mut().refresh_train();
                rt.borrow().switch_hub(Hub::Train);
                handle_train_action(rt, TrainAction::SwitchTab(TrainTab::GuessMove));
                let first_gid = {
                    let r = rt.borrow();
                    let db_col = r.train.picker_db.clone();
                    db_col.and_then(|col| {
                        store::search(
                            &r.paths.database,
                            &Filters {
                                collection: col,
                                games_only: true,
                                min_plies: Some(12),
                                ..Default::default()
                            },
                            Arc::new(AtomicBool::new(false)),
                        )
                        .ok()
                        .and_then(|res| res.games.first().map(|g| g.id))
                    })
                };
                if let Some(gid) = first_gid {
                    handle_train_action(
                        rt,
                        TrainAction::MasterStartGame {
                            game_id: gid,
                            node: 0,
                        },
                    );
                }
            }
            "train:guess_explain" => {
                rt.borrow_mut().refresh_train();
                rt.borrow().switch_hub(Hub::Train);
                handle_train_action(rt, TrainAction::SwitchTab(TrainTab::GuessMove));
                handle_train_action(rt, TrainAction::MasterResumeSaved);
                if rt.borrow().train.active_master.is_none() {
                    let first_gid = {
                        let r = rt.borrow();
                        let db_col = r.train.picker_db.clone();
                        db_col.and_then(|col| {
                            store::search(
                                &r.paths.database,
                                &Filters {
                                    collection: col,
                                    games_only: true,
                                    min_plies: Some(12),
                                    ..Default::default()
                                },
                                Arc::new(AtomicBool::new(false)),
                            )
                            .ok()
                            .and_then(|res| res.games.first().map(|g| g.id))
                        })
                    };
                    if let Some(gid) = first_gid {
                        handle_train_action(
                            rt,
                            TrainAction::MasterStartGame {
                                game_id: gid,
                                node: 0,
                            },
                        );
                    }
                }
                let first_uci = {
                    let mut r = rt.borrow_mut();
                    if let Some(ref mut s) = r.train.active_master {
                        s.seconds_left = 0;
                    }
                    r.train
                        .active_master
                        .as_ref()
                        .and_then(|s| s.board_state.legal_moves.first().map(|m| m.uci.clone()))
                };
                if let Some(uci) = first_uci {
                    handle_train_action(rt, TrainAction::MasterGuessMove(uci));
                }
            }
            "train:history" => {
                rt.borrow_mut().refresh_train();
                rt.borrow().switch_hub(Hub::Train);
                handle_train_action(rt, TrainAction::SwitchTab(TrainTab::History));
            }
            "review:run" => handle_study_action(rt, StudyAction::StartGameReview),
            _ if tok.starts_with("open:") => {
                let rest = &tok[5..];
                let (id_s, node_s) = rest.split_once('@').unwrap_or((rest, "0"));
                if let (Ok(id), Ok(node)) = (id_s.parse::<i64>(), node_s.parse::<usize>()) {
                    handle_study_action(rt, StudyAction::ExplorerOpenGame(id, node));
                }
            }
            _ if tok.starts_with("move:") => {
                handle_study_action(rt, StudyAction::PlayUci(tok[5..].to_string()));
            }
            _ => {}
        }
    }
}

fn apply_dictated_fallback(rt: &Rc<RefCell<AppRuntime>>, target: DictationTarget, text: &str) {
    match target {
        DictationTarget::StudyComment { node, baseline } => {
            let sv_opt = {
                let r = rt.borrow();
                if r.study.current_node == node {
                    r.study_view.clone()
                } else {
                    None
                }
            };
            if let Some(sv) = sv_opt {
                let current = sv.current_comment_text();
                if !superwhisper::text_already_landed(&baseline, &current, text) {
                    sv.insert_dictated_comment(text);
                }
            }
        }
        DictationTarget::MasterNote {
            session_id,
            cursor,
            baseline,
        } => {
            let tv_opt = {
                let r = rt.borrow();
                let same = r.train.active_master.as_ref().is_some_and(|s| {
                    s.id == session_id
                        && s.cursor == cursor
                        && matches!(s.phase, MasterPhase::Explaining { .. })
                });
                if same { r.train_view.clone() } else { None }
            };
            if let Some(tv) = tv_opt {
                let current = tv.current_master_note_text();
                if !superwhisper::text_already_landed(&baseline, &current, text) {
                    tv.insert_dictated_master_note(text);
                }
            }
        }
    }
}

fn widget_is_live_in_window(w: &gtk::Widget, window: &adw::ApplicationWindow) -> bool {
    let win_widget: &gtk::Widget = window.upcast_ref();
    let mut cur = Some(w.clone());
    while let Some(node) = cur {
        if !node.is_visible() {
            return false;
        }
        if &node == win_widget {
            return true;
        }
        if let Some(parent) = node.parent() {
            if let Ok(stack) = parent.clone().downcast::<gtk::Stack>()
                && stack.visible_child().as_ref() != Some(&node)
            {
                return false;
            }
            if let Ok(vstack) = parent.clone().downcast::<adw::ViewStack>()
                && vstack.visible_child().as_ref() != Some(&node)
            {
                return false;
            }
            cur = Some(parent);
        } else {
            return false;
        }
    }
    false
}

fn is_typing_focus(window: &adw::ApplicationWindow) -> bool {
    let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else {
        return false;
    };
    widget_is_live_in_window(&focus, window)
        && (focus.is::<gtk::Editable>() || focus.is::<gtk::TextView>())
}

fn is_popover_focus(window: &adw::ApplicationWindow) -> bool {
    let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else {
        return false;
    };
    let Some(pop) = focus.clone().downcast::<gtk::Popover>().ok().or_else(|| {
        focus
            .ancestor(gtk::Popover::static_type())
            .and_then(|w| w.downcast::<gtk::Popover>().ok())
    }) else {
        return false;
    };
    pop.is_visible()
        && pop
            .parent()
            .is_some_and(|p| widget_is_live_in_window(&p, window))
}

fn is_activatable_focus(window: &adw::ApplicationWindow) -> bool {
    let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else {
        return false;
    };
    widget_is_live_in_window(&focus, window)
        && (focus.is::<gtk::Button>()
            || focus.is::<gtk::Switch>()
            || focus.is::<gtk::CheckButton>()
            || focus.is::<gtk::MenuButton>()
            || focus.is::<gtk::DropDown>())
}

fn handle_window_key(
    rt: &Rc<RefCell<AppRuntime>>,
    win: &adw::ApplicationWindow,
    key: gdk::Key,
    mods: gdk::ModifierType,
) -> glib::Propagation {
    // Do not stack duplicate modals or hijack keys while an AdwDialog or Popover is open.
    if win.visible_dialog().is_some() || is_popover_focus(win) {
        return glib::Propagation::Proceed;
    }
    let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
    let other_mod = mods.intersects(
        gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK | gdk::ModifierType::META_MASK,
    );
    if other_mod {
        return glib::Propagation::Proceed;
    }
    if ctrl {
        match key {
            gdk::Key::k | gdk::Key::K => {
                open_palette(rt);
                return glib::Propagation::Stop;
            }
            gdk::Key::comma => {
                open_settings(rt);
                return glib::Propagation::Stop;
            }
            gdk::Key::_1 => {
                rt.borrow().switch_hub(Hub::Study);
                return glib::Propagation::Stop;
            }
            gdk::Key::_2 => {
                rt.borrow().switch_hub(Hub::Studies);
                return glib::Propagation::Stop;
            }
            gdk::Key::_3 => {
                rt.borrow().switch_hub(Hub::Games);
                return glib::Propagation::Stop;
            }
            gdk::Key::_4 => {
                rt.borrow().switch_hub(Hub::Train);
                return glib::Propagation::Stop;
            }
            gdk::Key::_5 => {
                rt.borrow().switch_hub(Hub::Repertoire);
                return glib::Propagation::Stop;
            }
            _ => return glib::Propagation::Proceed,
        }
    }

    if is_typing_focus(win) {
        if key == gdk::Key::Escape {
            if rt.borrow().dictation_active.is_some() {
                rt.borrow_mut().cancel_active_dictation();
                return glib::Propagation::Stop;
            }
            gtk::prelude::GtkWindowExt::set_focus(win, gtk::Widget::NONE);
            return glib::Propagation::Stop;
        }
        return glib::Propagation::Proceed;
    }

    if key == gdk::Key::question {
        palette::show_shortcuts_dialog(win);
        return glib::Propagation::Stop;
    }

    let hub = rt.borrow().current_hub();
    if hub == Hub::Studies && key == gdk::Key::slash {
        if let Some(ref stv) = rt.borrow().studies_view {
            stv.focus_search();
        }
        return glib::Propagation::Stop;
    }
    if hub == Hub::Games && key == gdk::Key::slash {
        if let Some(ref gv) = rt.borrow().games_view {
            gv.focus_search();
        }
        return glib::Propagation::Stop;
    }
    if hub == Hub::Train && rt.borrow().train.active_tab == TrainTab::Gym {
        let has_solution = rt
            .borrow()
            .train
            .active_attempt
            .as_ref()
            .is_some_and(|v| v.solution.is_some());
        if has_solution {
            match key {
                gdk::Key::Left => {
                    handle_train_action(rt, TrainAction::GymStepSolution(-1));
                    return glib::Propagation::Stop;
                }
                gdk::Key::Right => {
                    handle_train_action(rt, TrainAction::GymStepSolution(1));
                    return glib::Propagation::Stop;
                }
                gdk::Key::Home => {
                    handle_train_action(rt, TrainAction::GymStepSolution(0));
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }
    }
    if hub == Hub::Train && rt.borrow().train.active_tab == TrainTab::Puzzles {
        let (is_complete, can_next) = {
            let r = rt.borrow();
            let comp = r
                .train
                .active_puzzle
                .as_ref()
                .is_some_and(|ap| ap.is_complete());
            let next = !r.train.puzzle_loading
                && r.train.active_puzzle.as_ref().is_some_and(|ap| {
                    ap.is_complete()
                        || matches!(ap.phase, chess_state::train::PuzzlePhase::Failed { .. })
                });
            (comp, next)
        };
        match key {
            gdk::Key::Left if is_complete => {
                handle_train_action(rt, TrainAction::PuzzleStepSolution(-1));
                return glib::Propagation::Stop;
            }
            gdk::Key::Right if is_complete => {
                handle_train_action(rt, TrainAction::PuzzleStepSolution(1));
                return glib::Propagation::Stop;
            }
            gdk::Key::space | gdk::Key::Return if can_next && !is_activatable_focus(win) => {
                handle_train_action(rt, TrainAction::PuzzleLoadNext);
                return glib::Propagation::Stop;
            }
            _ => {}
        }
    }
    if hub == Hub::Repertoire && rt.borrow().repertoire.drill.is_none() {
        match key {
            gdk::Key::Left | gdk::Key::h | gdk::Key::H => {
                handle_repertoire_action(rt, RepertoireAction::StepPrev);
                return glib::Propagation::Stop;
            }
            gdk::Key::Right | gdk::Key::l | gdk::Key::L => {
                handle_repertoire_action(rt, RepertoireAction::StepNext);
                return glib::Propagation::Stop;
            }
            gdk::Key::Home => {
                handle_repertoire_action(rt, RepertoireAction::StepFirst);
                return glib::Propagation::Stop;
            }
            gdk::Key::End => {
                handle_repertoire_action(rt, RepertoireAction::StepLast);
                return glib::Propagation::Stop;
            }
            _ => {}
        }
    }
    if hub != Hub::Study {
        return glib::Propagation::Proceed;
    }

    match key {
        gdk::Key::Escape => {
            if rt.borrow().study.draw_mode {
                handle_study_action(rt, StudyAction::ToggleDrawMode(false));
                return glib::Propagation::Stop;
            }
            let consumed = rt
                .borrow()
                .study_view
                .as_ref()
                .is_some_and(|v| v.escape_board_layer());
            if consumed {
                return glib::Propagation::Stop;
            }
        }
        gdk::Key::c if !ctrl && !other_mod => {
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            if shift {
                handle_study_action(rt, StudyAction::ToggleInlineComments);
            } else {
                handle_study_action(rt, StudyAction::SwitchTab(StudyTab::Moves));
                if let Some(ref sv) = rt.borrow().study_view {
                    sv.focus_comment();
                }
            }
            return glib::Propagation::Stop;
        }
        gdk::Key::C if !ctrl && !other_mod => {
            handle_study_action(rt, StudyAction::ToggleInlineComments);
            return glib::Propagation::Stop;
        }
        gdk::Key::d | gdk::Key::D if !ctrl && !other_mod => {
            let next = !rt.borrow().study.draw_mode;
            handle_study_action(rt, StudyAction::ToggleDrawMode(next));
            return glib::Propagation::Stop;
        }
        gdk::Key::space if !is_activatable_focus(win) && !ctrl && !other_mod => {
            handle_study_action(rt, StudyAction::PlayBestEngineMove);
            return glib::Propagation::Stop;
        }
        gdk::Key::f | gdk::Key::F => {
            handle_study_action(rt, StudyAction::FlipBoard);
            return glib::Propagation::Stop;
        }
        gdk::Key::e | gdk::Key::E => {
            let next = !rt.borrow().study.engine_enabled;
            handle_study_action(rt, StudyAction::EngineToggle(next));
            return glib::Propagation::Stop;
        }
        gdk::Key::h | gdk::Key::H => {
            handle_study_action(rt, StudyAction::StepPrev);
            return glib::Propagation::Stop;
        }
        gdk::Key::l | gdk::Key::L => {
            handle_study_action(rt, StudyAction::StepNext);
            return glib::Propagation::Stop;
        }
        gdk::Key::Left => {
            if mods.contains(gdk::ModifierType::SHIFT_MASK) {
                handle_study_action(rt, StudyAction::ExitVariation);
            } else {
                handle_study_action(rt, StudyAction::StepPrev);
            }
            return glib::Propagation::Stop;
        }
        gdk::Key::Right => {
            if mods.contains(gdk::ModifierType::SHIFT_MASK) {
                handle_study_action(rt, StudyAction::EnterVariation);
            } else {
                handle_study_action(rt, StudyAction::StepNext);
            }
            return glib::Propagation::Stop;
        }
        gdk::Key::Home => {
            handle_study_action(rt, StudyAction::StepFirst);
            return glib::Propagation::Stop;
        }
        gdk::Key::End => {
            handle_study_action(rt, StudyAction::StepLast);
            return glib::Propagation::Stop;
        }
        gdk::Key::Up => {
            let cycled = rt.borrow_mut().study.cycle_variation(-1);
            if cycled {
                rt.borrow_mut().on_position_changed(false, false);
            } else {
                handle_study_action(rt, StudyAction::StepFirst);
            }
            return glib::Propagation::Stop;
        }
        gdk::Key::Down => {
            let cycled = rt.borrow_mut().study.cycle_variation(1);
            if cycled {
                rt.borrow_mut().on_position_changed(false, false);
            } else {
                handle_study_action(rt, StudyAction::StepLast);
            }
            return glib::Propagation::Stop;
        }
        _ => {}
    }
    glib::Propagation::Proceed
}

fn handle_study_action(rt: &Rc<RefCell<AppRuntime>>, action: StudyAction) {
    match action {
        StudyAction::PlayUci(uci) => {
            let mut r = rt.borrow_mut();
            if r.study.is_engine_turn_to_play() {
                return;
            }
            let prev_len = r.study.game.nodes.len();
            match r.study.play_uci(&uci) {
                Ok(_) => {
                    let is_cap = r
                        .study
                        .game
                        .nodes
                        .get(r.study.current_node)
                        .is_some_and(|n| n.san.contains('x'));
                    let added_node = r.study.game.nodes.len() != prev_len;
                    r.play_move_sound(is_cap);
                    if added_node {
                        r.record_study_edit(true);
                    }
                    r.on_position_changed(added_node, true);
                }
                Err(err) => r.show_toast(&err),
            }
        }
        StudyAction::SelectNode(id) => {
            let mut r = rt.borrow_mut();
            if r.study.select_node(id) {
                r.on_position_changed(false, false);
            }
        }
        StudyAction::StepFirst => {
            let mut r = rt.borrow_mut();
            if r.study.step_first() {
                r.on_position_changed(false, false);
            }
        }
        StudyAction::StepPrev => {
            let mut r = rt.borrow_mut();
            if r.study.step_prev() {
                r.on_position_changed(false, false);
            }
        }
        StudyAction::StepNext => {
            let mut r = rt.borrow_mut();
            if r.study.step_next() {
                r.on_position_changed(false, false);
            }
        }
        StudyAction::StepLast => {
            let mut r = rt.borrow_mut();
            if r.study.step_last() {
                r.on_position_changed(false, false);
            }
        }
        StudyAction::FlipBoard => {
            let mut r = rt.borrow_mut();
            r.study.orientation = r.study.orientation.flip();
            r.sync_study(SyncFlags::BOARD_ONLY);
        }
        StudyAction::ToggleEvalBar => {
            let mut r = rt.borrow_mut();
            let next = !r.study.show_eval_bar;
            r.study.show_eval_bar = next;
            r.config.borrow_mut().show_eval_bar = next;
            r.schedule_config_save();
            if next && !r.study.engine_enabled {
                r.pending_rail_at = Some(Instant::now() + Duration::from_millis(80));
            } else if !next {
                if let Some(ref svc) = r.engine_svc {
                    svc.cancel_rail();
                }
                r.pending_rail_at = None;
            }
            r.sync_study(SyncFlags::BOARD_ONLY);
        }
        StudyAction::SwitchTab(tab) => {
            let mut r = rt.borrow_mut();
            r.study.active_tab = tab;
            if tab == StudyTab::Explorer {
                r.study.explorer_result = None;
                r.study.master_explorer_result = None;
                r.study.explorer_error = None;
                r.trigger_explorer();
            }
            r.sync_study(SyncFlags {
                explorer: tab == StudyTab::Explorer,
                engine: tab == StudyTab::Engine,
                review: tab == StudyTab::Review,
                rebuild_moves: false,
            });
        }
        StudyAction::NewBoard => {
            let mut r = rt.borrow_mut();
            if r.pending_game_save_at.is_some() {
                r.flush_game_save();
            }
            r.study.new_board();
            r.on_position_changed(true, false);
        }
        StudyAction::PromptSetFen => prompt_set_fen(rt),
        StudyAction::CopyFen => {
            let r = rt.borrow();
            let fen = r.study.current_fen().to_string();
            r.window.clipboard().set_text(&fen);
            r.show_toast("Copied FEN to clipboard.");
        }
        StudyAction::ImportPgn => prompt_import_pgn(rt),
        StudyAction::ExportPgn => prompt_export_pgn(rt),
        StudyAction::SaveCopyAsStudy => {
            let mut r = rt.borrow_mut();
            if r.pending_game_save_at.is_some() {
                r.flush_game_save();
            }
            let source_game_id = r
                .study
                .game_id
                .or_else(|| r.study.study_source.as_ref().and_then(|s| s.source_game_id));
            let title = if let Some(ref src) = r.study.study_source {
                format!("{} (copy)", src.title)
            } else if let Some(ref ch) = r.study.chapter_source {
                ch.title.clone()
            } else {
                default_study_title_for_game(&r.study.game)
            };
            let pgn = r.study.game.to_pgn();
            let db_path = r.paths.database.clone();
            match store::save_study(&db_path, None, &title, source_game_id, false, &pgn) {
                Ok(id) => {
                    let game = r.study.game.clone();
                    let cur_node = r.study.current_node;
                    let orient = r.study.orientation;
                    let prev_tab = r.study.active_tab;
                    let review_json = r
                        .study
                        .review_json
                        .clone()
                        .filter(|rev| review_matches_game(&game, rev));
                    let source = StudySource {
                        id,
                        title: title.clone(),
                        source_game_id,
                        is_draft: false,
                    };
                    r.study.load_study(
                        source,
                        game,
                        cur_node,
                        review_json,
                        Some(BackLink {
                            label: "Back to Studies".into(),
                            hub: Hub::Studies,
                        }),
                    );
                    r.study.orientation = orient;
                    r.study.active_tab =
                        if prev_tab == StudyTab::Review && r.study.review_summary.is_some() {
                            StudyTab::Review
                        } else {
                            prev_tab
                        };
                    r.refresh_studies();
                    r.on_position_changed(true, false);
                    r.show_toast(&format!("Saved unlocked copy \"{title}\" in Studies."));
                }
                Err(err) => r.show_toast(&format!("Could not save study: {err}")),
            }
        }
        StudyAction::OpenLinkedStudy(study_id) => {
            rt.borrow_mut().open_study_in_study(study_id, true);
        }
        StudyAction::RenameActiveStudy => {
            let target = rt
                .borrow()
                .study
                .study_source
                .as_ref()
                .map(|s| (s.id, s.title.clone()));
            if let Some((id, current_title)) = target {
                prompt_rename_study(rt, id, &current_title);
            }
        }
        StudyAction::SaveLineToRepertoire => prompt_save_repertoire_line(rt),
        StudyAction::CommentChanged(text) => {
            let mut r = rt.borrow_mut();
            let was_empty = r.study.current_comment().trim().is_empty();
            let now_empty = text.trim().is_empty();
            let show_inline = r.study.show_inline_comments;
            let nid = r.study.current_node;
            r.study.set_current_comment(text);
            if !(was_empty && now_empty) {
                r.record_study_edit(false);
            }
            if was_empty != now_empty {
                r.sync_study(SyncFlags {
                    rebuild_moves: true,
                    ..SyncFlags::BOARD_ONLY
                });
            } else if show_inline && !now_empty {
                let updated = r.study.current_comment();
                if let Some(ref sv) = r.study_view {
                    sv.update_inline_comment(nid, &updated);
                }
            }
        }
        StudyAction::ClearComment => {
            let mut r = rt.borrow_mut();
            let changed = r.study.clear_current_comment();
            // Unfocus TextView so sync_study clears any buffer contents immediately.
            gtk::prelude::GtkWindowExt::set_focus(&r.window, gtk::Widget::NONE);
            if changed {
                r.record_study_edit(false);
            }
            r.sync_study(SyncFlags {
                rebuild_moves: changed,
                ..SyncFlags::BOARD_ONLY
            });
        }
        StudyAction::ToggleDictateComment => {
            let mut r = rt.borrow_mut();
            let baseline = r
                .study_view
                .as_ref()
                .map(|sv| sv.current_comment_text())
                .unwrap_or_else(|| r.study.current_comment());
            let target = DictationTarget::StudyComment {
                node: r.study.current_node,
                baseline,
            };
            r.toggle_dictation(target);
        }
        StudyAction::ToggleInlineComments => {
            let mut r = rt.borrow_mut();
            r.study.show_inline_comments = !r.study.show_inline_comments;
            r.sync_study(SyncFlags {
                rebuild_moves: true,
                ..SyncFlags::BOARD_ONLY
            });
        }
        StudyAction::ToggleMoveNag(nag) => {
            let mut r = rt.borrow_mut();
            if r.study.toggle_move_nag(nag) {
                r.record_study_edit(false);
                r.sync_study(SyncFlags {
                    rebuild_moves: true,
                    ..SyncFlags::BOARD_ONLY
                });
            }
        }
        StudyAction::BoardAnnotationsChanged(highlights, arrows) => {
            let mut r = rt.borrow_mut();
            let had_marks = r.study.current_board_mark_count() > 0;
            let has_marks = !highlights.is_empty() || !arrows.is_empty();
            r.study.set_current_board_annotations(highlights, arrows);
            if had_marks || has_marks {
                r.record_study_edit(false);
            }
            r.sync_study(SyncFlags {
                rebuild_moves: had_marks != has_marks,
                ..SyncFlags::BOARD_ONLY
            });
        }
        StudyAction::ClearBoardAnnotations => {
            let mut r = rt.borrow_mut();
            if r.study.clear_current_board_annotations() {
                r.record_study_edit(false);
                r.sync_study(SyncFlags {
                    rebuild_moves: true,
                    ..SyncFlags::BOARD_ONLY
                });
            }
        }
        StudyAction::SetAnnotationColor(color) => {
            let mut r = rt.borrow_mut();
            r.study.annotation_color = color;
            r.sync_study(SyncFlags::BOARD_ONLY);
        }
        StudyAction::ToggleDrawMode(active) => {
            let mut r = rt.borrow_mut();
            r.study.draw_mode = active;
            r.sync_study(SyncFlags::BOARD_ONLY);
        }
        StudyAction::PromoteVariation(node_id) => {
            let mut r = rt.borrow_mut();
            if r.study.promote_variation(node_id) {
                r.record_study_edit(false);
                r.sync_study(SyncFlags {
                    rebuild_moves: true,
                    ..SyncFlags::BOARD_ONLY
                });
            }
        }
        StudyAction::MakeMainline(node_id) => {
            let mut r = rt.borrow_mut();
            if r.study.make_mainline(node_id) {
                r.record_study_edit(false);
                r.sync_study(SyncFlags {
                    rebuild_moves: true,
                    ..SyncFlags::BOARD_ONLY
                });
                r.show_toast("Variation promoted to mainline.");
            }
        }
        StudyAction::DeleteFromNode(node_id) => {
            let mut r = rt.borrow_mut();
            let prev = r.study.current_node;
            if r.study.delete_from_node(node_id) {
                r.record_study_edit(false);
                if r.study.current_node != prev {
                    r.on_position_changed(true, false);
                } else {
                    r.sync_study(SyncFlags {
                        rebuild_moves: true,
                        ..SyncFlags::BOARD_ONLY
                    });
                }
            }
        }
        StudyAction::ClearNodeComment(node_id) => {
            let mut r = rt.borrow_mut();
            if r.study.clear_node_comment(node_id) {
                if r.study.current_node == node_id {
                    gtk::prelude::GtkWindowExt::set_focus(&r.window, gtk::Widget::NONE);
                }
                r.record_study_edit(false);
                r.sync_study(SyncFlags {
                    rebuild_moves: true,
                    ..SyncFlags::BOARD_ONLY
                });
            }
        }
        StudyAction::ClearNodeBoardMarks(node_id) => {
            let mut r = rt.borrow_mut();
            if r.study.clear_node_board_annotations(node_id) {
                r.record_study_edit(false);
                r.sync_study(SyncFlags {
                    rebuild_moves: true,
                    ..SyncFlags::BOARD_ONLY
                });
            }
        }
        StudyAction::CopyNodeFen(node_id) => {
            let r = rt.borrow();
            if let Some(fen) = r.study.node_fen(node_id) {
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(fen);
                }
                r.show_toast("Copied FEN to clipboard.");
            }
        }
        StudyAction::EnterVariation => {
            let mut r = rt.borrow_mut();
            if r.study.enter_variation() {
                r.on_position_changed(false, false);
            }
        }
        StudyAction::ExitVariation => {
            let mut r = rt.borrow_mut();
            if r.study.exit_variation() {
                r.on_position_changed(false, false);
            }
        }
        StudyAction::PlayBestEngineMove => {
            let best = {
                let r = rt.borrow();
                r.study
                    .engine_enabled
                    .then(|| r.study.engine_result.as_ref().map(|e| e.best_move.clone()))
                    .flatten()
                    .filter(|m| !m.is_empty())
            };
            if let Some(uci) = best {
                handle_study_action(rt, StudyAction::PlayUci(uci));
            }
        }
        StudyAction::ExplorerSetSource(source) => {
            let mut r = rt.borrow_mut();
            r.study.explorer_source = source;
            r.study.explorer_error = None;
            if source == ExplorerSource::Local {
                r.study.explorer_result = None;
            } else {
                r.study.master_explorer_result = None;
            }
            r.trigger_explorer();
            r.sync_study(SyncFlags {
                explorer: true,
                ..SyncFlags::BOARD_ONLY
            });
        }
        StudyAction::ExplorerSelectDb(name) => {
            let mut r = rt.borrow_mut();
            r.study.explorer_db = Some(name.clone());
            r.study.explorer_result = None;
            r.config.borrow_mut().default_database = Some(name);
            r.schedule_config_save();
            r.trigger_explorer();
            r.sync_study(SyncFlags {
                explorer: true,
                ..SyncFlags::BOARD_ONLY
            });
        }
        StudyAction::ExplorerSetScope(scope) => {
            let mut r = rt.borrow_mut();
            r.study.explorer_scope = scope;
            r.study.explorer_result = None;
            r.trigger_explorer();
            r.sync_study(SyncFlags {
                explorer: true,
                ..SyncFlags::BOARD_ONLY
            });
        }
        StudyAction::ExplorerToggleVariations(enabled) => {
            let mut r = rt.borrow_mut();
            r.study.explorer_variations = enabled;
            r.study.explorer_result = None;
            r.trigger_explorer();
            r.sync_study(SyncFlags {
                explorer: true,
                ..SyncFlags::BOARD_ONLY
            });
        }
        StudyAction::ExplorerOpenGame(game_id, target_node) => {
            let mut r = rt.borrow_mut();
            let db_path = r.paths.database.clone();
            match store::load_game(&db_path, game_id) {
                Ok(game) => {
                    let saved_review = personal_analysis::load(&db_path, game_id).ok().flatten();
                    let col = r.study.explorer_db.clone();
                    if r.pending_game_save_at.is_some() {
                        r.flush_game_save();
                    }
                    r.study
                        .load_game(Some(game_id), col, game, target_node, saved_review, None);
                    r.study.linked_study = r.lookup_linked_study(game_id);
                    if r.study.active_tab == StudyTab::Explorer || r.study.review_summary.is_none()
                    {
                        r.study.active_tab = StudyTab::Moves;
                    }
                    r.on_position_changed(true, false);
                }
                Err(err) => r.show_toast(&format!("Could not load game: {err}")),
            }
        }
        StudyAction::ExplorerOpenMasterGame(id) => {
            let (db_path, token, target_key, tx) = {
                let r = rt.borrow();
                let fen = r.study.current_fen();
                let target_key =
                    chess::position_key(fen).unwrap_or_else(|_| fen.as_bytes().to_vec());
                r.show_toast("Loading master game from Lichess…");
                (
                    r.paths.database.clone(),
                    r.config.borrow().lichess_token.clone(),
                    target_key,
                    r.tx.clone(),
                )
            };
            thread::spawn(move || {
                let cancel = AtomicBool::new(false);
                let result = lichess::fetch_master_game_pgn(&id, token.as_deref(), &cancel)
                    .and_then(|pgn| {
                        chess::parse_games(pgn.as_bytes())?
                            .drain(..)
                            .next()
                            .ok_or_else(|| "Master game PGN had no moves.".to_string())
                    })
                    .and_then(|mut game| {
                        lichess::prepare_master_game_for_storage(&mut game);
                        let gid = store::import_single_game(
                            &db_path,
                            lichess::MASTERS_COLLECTION,
                            &game,
                        )?;
                        Ok((gid, game))
                    });
                let _ = tx.send(AppEvent::MasterGameLoaded { target_key, result });
            });
        }
        StudyAction::ExplorerGuessFromPosition => {
            let mut r = rt.borrow_mut();
            let pos = PickerPositionState::from_game_position(
                &r.study.game,
                r.study.current_node,
                r.study.orientation,
            );
            let preferred_db = match r.study.explorer_source {
                ExplorerSource::Local => r.study.explorer_db.clone(),
                ExplorerSource::LichessMasters => {
                    if r.games
                        .databases
                        .iter()
                        .any(|(n, _)| n == lichess::MASTERS_COLLECTION)
                    {
                        Some(lichess::MASTERS_COLLECTION.to_string())
                    } else {
                        r.study.explorer_db.clone()
                    }
                }
            };
            if let Some(db) = preferred_db {
                r.train.picker_db = Some(db);
            }
            r.train.picker_position = pos;
            r.train.picker_position_open = true;
            r.train.picker_opening = None;
            r.train.picker_query.clear();
            r.train.picker_side = "winner".into();
            r.train.active_master = None;
            r.train.active_tab = TrainTab::GuessMove;
            if !r.train_loaded {
                r.refresh_train();
            } else {
                r.reload_picker_games();
                r.sync_train();
            }
            r.switch_hub(Hub::Train);
        }
        StudyAction::ExplorerGuessGame(game_id, node) => {
            let mut r = rt.borrow_mut();
            let study_fen = r.study.current_fen().to_string();
            let fallback_side = if r.study.orientation == Orientation::Black {
                "black"
            } else {
                "white"
            };
            match store::load_game(&r.paths.database, game_id) {
                Ok(game) => {
                    if let Err(err) = r.launch_guess_the_move(
                        game_id,
                        game,
                        Some(node),
                        Some(&study_fen),
                        "winner",
                        fallback_side,
                    ) {
                        r.show_toast(&err);
                    }
                }
                Err(err) => r.show_toast(&format!("Could not open game: {err}")),
            }
        }
        StudyAction::ExplorerGuessMasterGame(id) => {
            let (db_path, token, target_fen, fallback_side, tx) = {
                let r = rt.borrow();
                let fen = r.study.current_fen().to_string();
                let fallback = if r.study.orientation == Orientation::Black {
                    "black"
                } else {
                    "white"
                }
                .to_string();
                r.show_toast("Loading master game for Guess the Move…");
                (
                    r.paths.database.clone(),
                    r.config.borrow().lichess_token.clone(),
                    fen,
                    fallback,
                    r.tx.clone(),
                )
            };
            thread::spawn(move || {
                let cancel = AtomicBool::new(false);
                let result = lichess::fetch_master_game_pgn(&id, token.as_deref(), &cancel)
                    .and_then(|pgn| {
                        chess::parse_games(pgn.as_bytes())?
                            .drain(..)
                            .next()
                            .ok_or_else(|| "Master game PGN had no moves.".to_string())
                    })
                    .and_then(|mut game| {
                        lichess::prepare_master_game_for_storage(&mut game);
                        let gid = store::import_single_game(
                            &db_path,
                            lichess::MASTERS_COLLECTION,
                            &game,
                        )?;
                        Ok((gid, game))
                    });
                let _ = tx.send(AppEvent::ExplorerGuessMasterGameLoaded {
                    target_fen,
                    fallback_side,
                    result,
                });
            });
        }
        StudyAction::EngineToggle(enabled) => {
            let mut r = rt.borrow_mut();
            r.study.engine_enabled = enabled;
            if enabled {
                if let Some(ref svc) = r.engine_svc {
                    svc.cancel_rail();
                }
                r.pending_rail_at = None;
                r.trigger_analyze();
            } else {
                if let Some(ref svc) = r.engine_svc {
                    svc.cancel_analyze();
                }
                r.study.engine_gen.bump();
                r.study.engine_result = None;
                if r.effective_engine().is_some() {
                    r.study.engine_state = EngineWorkerState::Idle;
                }
            }
            r.sync_study(SyncFlags {
                engine: true,
                review: true,
                ..SyncFlags::BOARD_ONLY
            });
        }
        StudyAction::EngineSetMultiPv(n) => {
            let mut r = rt.borrow_mut();
            let clamped = n.clamp(1, 3);
            r.study.multipv = clamped;
            r.config.borrow_mut().engine_multipv = clamped;
            r.schedule_config_save();
            if r.study.engine_enabled {
                r.trigger_analyze();
            }
            r.sync_study(SyncFlags {
                engine: true,
                ..SyncFlags::BOARD_ONLY
            });
        }
        StudyAction::EngineAppendPv(pv) => {
            let mut r = rt.borrow_mut();
            if let Ok(Some(_)) = r.study.append_pv(&pv, 6) {
                r.record_study_edit(true);
                r.on_position_changed(true, false);
            }
        }
        StudyAction::ReviewStepMoment {
            node,
            pv_root,
            pv,
            max_plies,
            start_in_pv,
        } => {
            let mut r = rt.borrow_mut();
            let added = r
                .study
                .step_review_moment(node, pv_root, &pv, max_plies, start_in_pv);
            if added {
                r.record_study_edit(true);
            }
            r.on_position_changed(added, false);
        }
        StudyAction::PlayVsEngineStart(mode) => {
            let mut r = rt.borrow_mut();
            if r.effective_engine().is_none() {
                r.show_toast("Configure Stockfish in Preferences (Ctrl+,) first.");
                return;
            }
            r.study.play_vs_engine = Some(mode);
            r.study.orientation = match mode.human_side {
                chess_state::board::PieceColor::White => chess_state::board::Orientation::White,
                chess_state::board::PieceColor::Black => chess_state::board::Orientation::Black,
            };
            if r.study.is_engine_turn_to_play() {
                r.trigger_play_reply();
            }
            r.sync_study(SyncFlags {
                engine: true,
                ..SyncFlags::BOARD_ONLY
            });
        }
        StudyAction::PlayVsEngineStop => {
            let mut r = rt.borrow_mut();
            r.study.play_vs_engine = None;
            r.study.play_gen.bump();
            if let Some(ref svc) = r.engine_svc {
                svc.cancel_play();
            }
            r.sync_study(SyncFlags {
                engine: true,
                ..SyncFlags::BOARD_ONLY
            });
        }
        StudyAction::StartGameReview => {
            rt.borrow_mut().start_game_review();
        }
        StudyAction::BackClicked => {
            let target = {
                let mut r = rt.borrow_mut();
                if r.pending_game_save_at.is_some() {
                    r.flush_game_save();
                }
                r.study.back_link.take()
            };
            if let Some(link) = target {
                rt.borrow().switch_hub(link.hub);
                rt.borrow().sync_study(SyncFlags::BOARD_ONLY);
            }
        }
    }
}

fn open_palette(rt: &Rc<RefCell<AppRuntime>>) {
    let parent = rt.borrow().window.clone();
    if parent.visible_dialog().is_some() {
        return;
    }
    let rt_cb = Rc::clone(rt);
    palette::show_command_palette(&parent, move |cmd| match cmd {
        CommandId::GoStudy => rt_cb.borrow().switch_hub(Hub::Study),
        CommandId::GoStudies => rt_cb.borrow().switch_hub(Hub::Studies),
        CommandId::GoGames => rt_cb.borrow().switch_hub(Hub::Games),
        CommandId::GoTrain => rt_cb.borrow().switch_hub(Hub::Train),
        CommandId::GoRepertoire => rt_cb.borrow().switch_hub(Hub::Repertoire),
        CommandId::StudyTabMoves => {
            rt_cb.borrow().switch_hub(Hub::Study);
            handle_study_action(&rt_cb, StudyAction::SwitchTab(StudyTab::Moves));
        }
        CommandId::StudyTabExplorer => {
            rt_cb.borrow().switch_hub(Hub::Study);
            handle_study_action(&rt_cb, StudyAction::SwitchTab(StudyTab::Explorer));
        }
        CommandId::StudyTabEngine => {
            rt_cb.borrow().switch_hub(Hub::Study);
            handle_study_action(&rt_cb, StudyAction::SwitchTab(StudyTab::Engine));
        }
        CommandId::StudyTabReview => {
            rt_cb.borrow().switch_hub(Hub::Study);
            handle_study_action(&rt_cb, StudyAction::SwitchTab(StudyTab::Review));
        }
        CommandId::GamesTabOverview => {
            rt_cb.borrow().switch_hub(Hub::Games);
            handle_games_action(&rt_cb, GamesAction::SwitchTab(GamesTab::Overview));
        }
        CommandId::GamesTabOpenings => {
            rt_cb.borrow().switch_hub(Hub::Games);
            handle_games_action(&rt_cb, GamesAction::SwitchTab(GamesTab::Openings));
        }
        CommandId::GamesTabInsights => {
            rt_cb.borrow().switch_hub(Hub::Games);
            handle_games_action(&rt_cb, GamesAction::SwitchTab(GamesTab::Insights));
        }
        CommandId::GamesTabScout => {
            rt_cb.borrow().switch_hub(Hub::Games);
            handle_games_action(&rt_cb, GamesAction::SwitchTab(GamesTab::Scout));
        }
        CommandId::ConnectChesscom => open_accounts_dialog(&rt_cb),
        CommandId::SyncChesscom => {
            let aid = {
                let r = rt_cb.borrow();
                r.games
                    .active_account()
                    .or_else(|| r.games.preferred_account())
                    .map(|a| a.id)
            };
            if let Some(id) = aid {
                rt_cb.borrow_mut().start_chesscom_sync(id, false);
            } else {
                open_accounts_dialog(&rt_cb);
            }
        }
        CommandId::PullLichessMasters => open_masters_dialog(&rt_cb),
        CommandId::ExplorerToggleSource => {
            let next = match rt_cb.borrow().study.explorer_source {
                ExplorerSource::Local => ExplorerSource::LichessMasters,
                ExplorerSource::LichessMasters => ExplorerSource::Local,
            };
            rt_cb.borrow().switch_hub(Hub::Study);
            handle_study_action(&rt_cb, StudyAction::SwitchTab(StudyTab::Explorer));
            handle_study_action(&rt_cb, StudyAction::ExplorerSetSource(next));
        }
        CommandId::TrainTabGym => {
            rt_cb.borrow_mut().refresh_train();
            rt_cb.borrow().switch_hub(Hub::Train);
            handle_train_action(&rt_cb, TrainAction::SwitchTab(TrainTab::Gym));
        }
        CommandId::TrainTabPuzzles => {
            rt_cb.borrow_mut().refresh_train();
            rt_cb.borrow().switch_hub(Hub::Train);
            handle_train_action(&rt_cb, TrainAction::SwitchTab(TrainTab::Puzzles));
        }
        CommandId::PullLichessPuzzles => {
            rt_cb.borrow_mut().refresh_train();
            rt_cb.borrow().switch_hub(Hub::Train);
            handle_train_action(&rt_cb, TrainAction::SwitchTab(TrainTab::Puzzles));
            open_puzzle_pack_dialog(&rt_cb);
        }
        CommandId::TrainTabGuessMove => {
            rt_cb.borrow_mut().refresh_train();
            rt_cb.borrow().switch_hub(Hub::Train);
            handle_train_action(&rt_cb, TrainAction::SwitchTab(TrainTab::GuessMove));
        }
        CommandId::TrainTabHistory => {
            rt_cb.borrow_mut().refresh_train();
            rt_cb.borrow().switch_hub(Hub::Train);
            handle_train_action(&rt_cb, TrainAction::SwitchTab(TrainTab::History));
        }
        CommandId::RepertoireNewChapter => {
            rt_cb.borrow().switch_hub(Hub::Repertoire);
            handle_repertoire_action(&rt_cb, RepertoireAction::NewChapter);
        }
        CommandId::RepertoirePractise => {
            rt_cb.borrow_mut().refresh_repertoire();
            rt_cb.borrow().switch_hub(Hub::Repertoire);
            handle_repertoire_action(&rt_cb, RepertoireAction::StartDrill { due_only: true });
        }
        CommandId::ToggleEngine => {
            let next = !rt_cb.borrow().study.engine_enabled;
            handle_study_action(&rt_cb, StudyAction::EngineToggle(next));
        }
        CommandId::ToggleEvalBar => handle_study_action(&rt_cb, StudyAction::ToggleEvalBar),
        CommandId::ToggleDrawMode => {
            rt_cb.borrow().switch_hub(Hub::Study);
            let next = !rt_cb.borrow().study.draw_mode;
            handle_study_action(&rt_cb, StudyAction::ToggleDrawMode(next));
        }
        CommandId::ToggleInlineComments => {
            rt_cb.borrow().switch_hub(Hub::Study);
            handle_study_action(&rt_cb, StudyAction::ToggleInlineComments);
        }
        CommandId::FocusComment => {
            rt_cb.borrow().switch_hub(Hub::Study);
            handle_study_action(&rt_cb, StudyAction::SwitchTab(StudyTab::Moves));
            if let Some(ref sv) = rt_cb.borrow().study_view {
                sv.focus_comment();
            }
        }
        CommandId::FlipBoard => handle_study_action(&rt_cb, StudyAction::FlipBoard),
        CommandId::NewBoard => {
            rt_cb.borrow().switch_hub(Hub::Study);
            handle_study_action(&rt_cb, StudyAction::NewBoard);
        }
        CommandId::SetFen => prompt_set_fen(&rt_cb),
        CommandId::CopyFen => handle_study_action(&rt_cb, StudyAction::CopyFen),
        CommandId::ImportPgn => prompt_import_pgn(&rt_cb),
        CommandId::ExportPgn => prompt_export_pgn(&rt_cb),
        CommandId::SaveCopyAsStudy => {
            rt_cb.borrow().switch_hub(Hub::Study);
            handle_study_action(&rt_cb, StudyAction::SaveCopyAsStudy);
        }
        CommandId::SaveLineToRepertoire => prompt_save_repertoire_line(&rt_cb),
        CommandId::ReviewCurrentGame => handle_study_action(&rt_cb, StudyAction::StartGameReview),
        CommandId::OpenSettings => open_settings(&rt_cb),
        CommandId::ShowShortcuts => {
            let win = rt_cb.borrow().window.clone();
            palette::show_shortcuts_dialog(&win);
        }
    });
}

fn open_settings(rt: &Rc<RefCell<AppRuntime>>) {
    let (parent, paths, config) = {
        let r = rt.borrow();
        (r.window.clone(), r.paths.clone(), Rc::clone(&r.config))
    };
    if parent.visible_dialog().is_some() {
        return;
    }
    let rt_change = Rc::clone(rt);
    let rt_imp = Rc::clone(rt);
    let rt_acct = Rc::clone(rt);
    settings::show_preferences(
        &parent,
        &paths,
        config,
        move || {
            let mut r = rt_change.borrow_mut();
            let mode = r.config.borrow().theme_mode;
            let theme_changed = r.theme.as_mut().is_some_and(|t| t.set_mode(mode));
            let has_engine = r.effective_engine().is_some();
            if !has_engine {
                r.study.engine_enabled = false;
                r.study.engine_result = None;
                r.study.play_vs_engine = None;
                r.study.play_gen.bump();
                r.pending_rail_at = None;
                r.study.engine_state = EngineWorkerState::Unset;
                if let Some(ref svc) = r.engine_svc {
                    svc.cancel_all();
                }
            } else if matches!(r.study.engine_state, EngineWorkerState::Unset) {
                r.study.engine_state = EngineWorkerState::Idle;
            }
            let think_secs = r.config.borrow().guess_think_seconds;
            r.train.picker_seconds = think_secs;
            r.schedule_config_save();
            r.sync_study(SyncFlags {
                rebuild_moves: false,
                explorer: theme_changed,
                engine: true,
                review: theme_changed,
            });
            r.sync_games(if theme_changed {
                GamesSyncFlags::ALL
            } else {
                GamesSyncFlags::CHROME_ONLY
            });
            if r.train_loaded {
                r.sync_train();
            }
            if r.repertoire_loaded {
                r.sync_repertoire();
            }
        },
        move || prompt_import_pgn(&rt_imp),
        move || open_accounts_dialog(&rt_acct),
    );
}

fn handle_games_action(rt: &Rc<RefCell<AppRuntime>>, action: GamesAction) {
    match action {
        GamesAction::SwitchTab(tab) => {
            let mut r = rt.borrow_mut();
            r.games.active_tab = tab;
            r.games_loaded = true;
            match tab {
                GamesTab::Games => {
                    if r.games.search_result.is_none() && r.games.search_error.is_none() {
                        r.trigger_games_list();
                    }
                }
                GamesTab::Overview | GamesTab::Openings => {
                    if r.games.active_account().is_some() {
                        if r.games.stats_json.is_none() && r.games.stats_error.is_none() {
                            r.trigger_games_stats();
                        }
                    } else if r.games.search_result.is_none() {
                        r.trigger_games_list();
                    }
                }
                GamesTab::Insights => {
                    if r.games.insights.is_none() && r.games.insights_error.is_none() {
                        r.trigger_games_insights();
                    }
                }
                GamesTab::Scout => {
                    if r.games.scout_reports.is_empty() && r.games.scout_error.is_none() {
                        r.trigger_scout_list();
                    }
                }
            }
            r.sync_games(GamesSyncFlags::CHROME_ONLY);
        }
        GamesAction::SelectDatabase(name) => {
            let mut r = rt.borrow_mut();
            r.games.filters.database = Some(name.clone());
            r.games.reset_page_and_selection();
            r.games.scout_reports.clear();
            r.games.active_scout_id = None;
            r.games.scout_report = None;
            r.invalidate_games_caches();
            r.config.borrow_mut().default_database = Some(name);
            r.schedule_config_save();
            r.sync_games(GamesSyncFlags {
                filters: true,
                ..GamesSyncFlags::ALL
            });
            r.refresh_active_games_tab();
        }
        GamesAction::ToggleSpeed { speed, active } => {
            let mut r = rt.borrow_mut();
            r.games.filters.toggle_speed(&speed, active);
            r.games.reset_page_and_selection();
            r.invalidate_games_caches();
            r.sync_games(GamesSyncFlags {
                filters: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            r.refresh_active_games_tab();
        }
        GamesAction::ClearSpeeds => {
            let mut r = rt.borrow_mut();
            r.games.filters.clear_speeds();
            r.games.reset_page_and_selection();
            r.invalidate_games_caches();
            r.sync_games(GamesSyncFlags {
                filters: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            r.refresh_active_games_tab();
        }
        GamesAction::SetSide(side) => {
            let mut r = rt.borrow_mut();
            r.games.filters.side = side;
            r.games.reset_page_and_selection();
            r.invalidate_games_caches();
            r.sync_games(GamesSyncFlags {
                filters: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            r.refresh_active_games_tab();
        }
        GamesAction::SearchChanged(q) => {
            let mut r = rt.borrow_mut();
            r.games.filters.search_query = q;
            r.games.reset_page_and_selection();
            if r.games.active_tab != GamesTab::Games {
                r.games.search_result = None;
                r.games.search_error = None;
            }
            r.pending_games_search_at = Some(Instant::now() + Duration::from_millis(160));
        }
        GamesAction::ApplyAdvanced(input) => {
            let mut r = rt.borrow_mut();
            r.games.filters.result = input.result;
            r.games.filters.rated = input.rated;
            r.games.filters.eco_from = input.eco_from;
            r.games.filters.eco_to = input.eco_to;
            r.games.filters.date_from = input.date_from;
            r.games.filters.date_to = input.date_to;
            r.games.filters.min_elo = input.min_elo;
            r.games.filters.max_elo = input.max_elo;
            r.games.filters.min_moves = input.min_moves;
            r.games.filters.max_moves = input.max_moves;
            r.games.filters.event = input.event;
            r.games.filters.variations = input.variations;
            r.games.reset_page_and_selection();
            r.invalidate_games_caches();
            r.sync_games(GamesSyncFlags {
                filters: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            r.refresh_active_games_tab();
        }
        GamesAction::RemoveChip(key) => {
            let mut r = rt.borrow_mut();
            r.games.filters.remove_chip(key);
            r.games.reset_page_and_selection();
            r.invalidate_games_caches();
            r.sync_games(GamesSyncFlags {
                filters: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            r.refresh_active_games_tab();
        }
        GamesAction::ClearAllFilters => {
            let mut r = rt.borrow_mut();
            r.games.filters.clear_all();
            r.games.reset_page_and_selection();
            r.invalidate_games_caches();
            r.sync_games(GamesSyncFlags {
                filters: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            r.refresh_active_games_tab();
        }
        GamesAction::PrevPage => {
            let mut r = rt.borrow_mut();
            r.games.page_offset = (r.games.page_offset - GAMES_PAGE_SIZE).max(0);
            r.trigger_games_list();
        }
        GamesAction::NextPage => {
            let mut r = rt.borrow_mut();
            let total = r
                .games
                .search_result
                .as_ref()
                .map(|s| s.total as i64)
                .unwrap_or(0);
            if r.games.page_offset + GAMES_PAGE_SIZE < total {
                r.games.page_offset += GAMES_PAGE_SIZE;
                r.trigger_games_list();
            }
        }
        GamesAction::ToggleSelect(id) => {
            let mut r = rt.borrow_mut();
            if !r.games.toggle_selected(id) {
                r.show_toast(&format!(
                    "Select up to {MAX_BATCH_SELECT} games per batch review."
                ));
            }
            r.sync_games(GamesSyncFlags {
                list: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
        }
        GamesAction::ClearSelection => {
            let mut r = rt.borrow_mut();
            r.games.selected_ids.clear();
            r.sync_games(GamesSyncFlags {
                list: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
        }
        GamesAction::OpenGame {
            game_id,
            node,
            open_review,
        } => {
            rt.borrow_mut()
                .open_game_in_study(game_id, Some(node), None, open_review, true);
        }
        GamesAction::OpenGameAtPly {
            game_id,
            ply,
            before,
        } => {
            rt.borrow_mut()
                .open_game_in_study(game_id, None, Some((ply, before)), true, true);
        }
        GamesAction::ReviewGame(id) => rt.borrow_mut().start_review_game_id(id),
        GamesAction::ReviewSelected => {
            let ids: Vec<i64> = rt.borrow().games.selected_ids.iter().copied().collect();
            rt.borrow_mut().start_batch_review(ids);
        }
        GamesAction::CopyGamePgn(id) => {
            let db = rt.borrow().paths.database.clone();
            match store::load_game(&db, id) {
                Ok(game) => {
                    if let Some(display) = gdk::Display::default() {
                        display.clipboard().set_text(&game.to_pgn());
                        rt.borrow().show_toast("Copied game PGN to clipboard.");
                    }
                }
                Err(err) => rt
                    .borrow()
                    .show_toast(&format!("Could not copy PGN: {err}")),
            }
        }
        GamesAction::DeleteGame(id) => confirm_delete_game(rt, id),
        GamesAction::ImportPgn => prompt_import_pgn(rt),
        GamesAction::OpenMastersDialog => open_masters_dialog(rt),
        GamesAction::OpenAccountsDialog => open_accounts_dialog(rt),
        GamesAction::SyncActiveAccount { full } => {
            let aid = rt.borrow().games.active_account().map(|a| a.id);
            if let Some(id) = aid {
                rt.borrow_mut().start_chesscom_sync(id, full);
            } else {
                open_accounts_dialog(rt);
            }
        }
        GamesAction::SetDateRangePreset(preset) => {
            let mut r = rt.borrow_mut();
            let (df, dt) = preset.range_utc(chesscom::now());
            r.games.filters.date_from = df;
            r.games.filters.date_to = dt;
            r.games.reset_page_and_selection();
            r.invalidate_games_caches();
            r.sync_games(GamesSyncFlags {
                filters: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            r.refresh_active_games_tab();
        }
        GamesAction::SetDateRange { date_from, date_to } => {
            let mut r = rt.borrow_mut();
            r.games.filters.date_from = date_from.trim().to_string();
            r.games.filters.date_to = date_to.trim().to_string();
            r.games.reset_page_and_selection();
            r.invalidate_games_caches();
            r.sync_games(GamesSyncFlags {
                filters: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            r.refresh_active_games_tab();
        }
        GamesAction::SetChartMode(mode) => {
            let mut r = rt.borrow_mut();
            r.games.chart_mode = mode;
            r.sync_games(GamesSyncFlags {
                overview: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
        }
        GamesAction::SetBreakdown(kind) => {
            let mut r = rt.borrow_mut();
            r.games.breakdown = kind;
            r.sync_games(GamesSyncFlags {
                overview: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
        }
        GamesAction::SetOpeningsByFamily(by_family) => {
            let mut r = rt.borrow_mut();
            r.games.openings_by_family = by_family;
            r.sync_games(GamesSyncFlags {
                openings: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
        }
        GamesAction::SetOpeningsMinGames(min_g) => {
            let mut r = rt.borrow_mut();
            r.games.openings_min_games = min_g.max(1);
            r.sync_games(GamesSyncFlags {
                openings: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
        }
        GamesAction::SetOpeningsSort(key) => {
            let mut r = rt.borrow_mut();
            r.games.set_opening_sort(key);
            r.sync_games(GamesSyncFlags {
                openings: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
        }
        GamesAction::SetInsightsByLine(by_line) => {
            let mut r = rt.borrow_mut();
            r.games.insights_by_line = by_line;
            r.trigger_games_insights();
        }
        GamesAction::FilterByBreakdown { drilldown, label } => {
            let mut r = rt.borrow_mut();
            match drilldown {
                chess_state::games::BreakdownDrilldown::TimeClass(speed) => {
                    r.games.filters.set_single_speed(Some(speed));
                }
                chess_state::games::BreakdownDrilldown::Side(side) => {
                    r.games.filters.side = Some(side);
                }
                chess_state::games::BreakdownDrilldown::MoveRange { min, max } => {
                    r.games.filters.min_moves = min;
                    r.games.filters.max_moves = max;
                }
            }
            r.games.active_tab = GamesTab::Games;
            r.games.reset_page_and_selection();
            r.invalidate_games_caches();
            r.sync_games(GamesSyncFlags {
                filters: true,
                list: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            r.trigger_games_list();
            r.show_toast(&format!("Filtered games: {label}"));
        }
        GamesAction::FilterByOpening {
            side,
            eco_from,
            eco_to,
            name,
        } => {
            let mut r = rt.borrow_mut();
            r.games.filters.side = Some(side);
            if eco_from.is_none() && eco_to.is_none() {
                r.games.filters.eco_from.clear();
                r.games.filters.eco_to.clear();
                r.games.filters.search_query = name.clone();
            } else {
                r.games.filters.eco_from = eco_from.unwrap_or_default();
                r.games.filters.eco_to = eco_to.unwrap_or_default();
            }
            r.games.active_tab = GamesTab::Games;
            r.games.reset_page_and_selection();
            r.invalidate_games_caches();
            r.sync_games(GamesSyncFlags {
                filters: true,
                list: true,
                ..GamesSyncFlags::CHROME_ONLY
            });
            r.trigger_games_list();
            r.show_toast(&format!("Filtered games: {name}"));
        }
        GamesAction::ReviewNextUnreviewed(limit) => {
            let (db, filter) = {
                let r = rt.borrow();
                let Some(acct) = r.games.active_account() else {
                    return;
                };
                (
                    r.paths.database.clone(),
                    r.games.filters.to_stats_filter(acct.id),
                )
            };
            match insights::unreviewed_ids(&db, &filter, limit) {
                Ok(ids) => rt.borrow_mut().start_batch_review(ids),
                Err(err) => rt
                    .borrow()
                    .show_toast(&format!("Could not queue reviews: {err}")),
            }
        }
        GamesAction::SelectScoutReport(id) => rt.borrow_mut().trigger_scout_load(id),
        GamesAction::CreateScoutReport => {
            let (db, filter) = {
                let r = rt.borrow();
                let Some(acct) = r.games.active_account() else {
                    r.show_toast("Select a Chess.com database first.");
                    return;
                };
                (
                    r.paths.database.clone(),
                    r.games.filters.to_stats_filter(acct.id),
                )
            };
            match scouting::create(&db, &filter) {
                Ok(report) => {
                    let id = report["id"].as_i64();
                    let mut r = rt.borrow_mut();
                    r.games.active_scout_id = id;
                    r.games.scout_report = Some(report);
                    r.trigger_scout_list();
                    r.show_toast(
                        "Snapshot created (40 games) — click Analyze with Stockfish to run review.",
                    );
                }
                Err(err) => rt
                    .borrow()
                    .show_toast(&format!("Could not create scout report: {err}")),
            }
        }
        GamesAction::AnalyzeActiveScout => {
            let rid = rt.borrow().games.active_scout_id;
            if let Some(id) = rid {
                rt.borrow_mut().start_scout_analyze(id);
            }
        }
        GamesAction::StopScoutAnalysis => {
            let r = rt.borrow();
            if let Some(ref flag) = r.job_cancel {
                flag.store(true, Ordering::Relaxed);
            }
            r.show_toast("Stopping Scout analysis after current game…");
        }
    }
}

fn confirm_delete_game(rt: &Rc<RefCell<AppRuntime>>, game_id: i64) {
    let parent = rt.borrow().window.clone();
    let alert = adw::AlertDialog::builder()
        .heading("Delete game?")
        .body("This permanently removes the game and any saved engine review from study.sqlite.")
        .build();
    alert.add_response("cancel", "Cancel");
    alert.add_response("delete", "Delete");
    alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    alert.set_default_response(Some("cancel"));
    alert.set_close_response("cancel");
    let rt_cb = Rc::clone(rt);
    alert.connect_response(None, move |_, resp| {
        if resp == "delete" {
            let db = rt_cb.borrow().paths.database.clone();
            match store::delete_game(&db, game_id) {
                Ok(true) => {
                    let mut r = rt_cb.borrow_mut();
                    r.games.selected_ids.remove(&game_id);
                    if r.study.game_id == Some(game_id) {
                        r.study.game_id = None;
                    }
                    r.invalidate_games_caches();
                    r.refresh_databases();
                    r.refresh_active_games_tab();
                    if r.study.active_tab == StudyTab::Explorer {
                        r.trigger_explorer();
                    }
                    r.show_toast("Deleted game.");
                }
                Ok(false) => rt_cb.borrow().show_toast("Game was already removed."),
                Err(err) => rt_cb
                    .borrow()
                    .show_toast(&format!("Could not delete game: {err}")),
            }
        }
    });
    alert.present(Some(&parent));
}

fn open_accounts_dialog(rt: &Rc<RefCell<AppRuntime>>) {
    let (parent, accounts, busy) = {
        let mut r = rt.borrow_mut();
        r.refresh_databases();
        (
            r.window.clone(),
            r.games.accounts.clone(),
            r.job.is_active(),
        )
    };
    if parent.visible_dialog().is_some() {
        return;
    }
    let rt_cb = Rc::clone(rt);
    show_accounts_dialog(&parent, &accounts, busy, move |act| match act {
        AccountDialogAction::Connect(username) => {
            rt_cb.borrow_mut().start_chesscom_connect(username);
        }
        AccountDialogAction::Sync { id, full } => {
            rt_cb.borrow_mut().start_chesscom_sync(id, full);
        }
        AccountDialogAction::SaveAliases { id, aliases } => {
            let db = rt_cb.borrow().paths.database.clone();
            match chesscom::set_aliases(&db, id, &aliases) {
                Ok(saved) => {
                    rt_cb.borrow_mut().refresh_databases();
                    rt_cb.borrow().show_toast(&if saved.is_empty() {
                        "Cleared account aliases.".into()
                    } else {
                        format!("Saved aliases: {}", saved.join(", "))
                    });
                }
                Err(err) => rt_cb.borrow().show_toast(&format!("Invalid alias: {err}")),
            }
        }
        AccountDialogAction::Disconnect(id) => {
            let db = rt_cb.borrow().paths.database.clone();
            match chesscom::disconnect(&db, id) {
                Ok(()) => {
                    rt_cb.borrow_mut().refresh_databases();
                    rt_cb
                        .borrow()
                        .show_toast("Disconnected account (local games kept).");
                }
                Err(err) => rt_cb
                    .borrow()
                    .show_toast(&format!("Could not disconnect: {err}")),
            }
        }
    });
}

fn prompt_set_fen(rt: &Rc<RefCell<AppRuntime>>) {
    let (parent, current) = {
        let r = rt.borrow();
        (r.window.clone(), r.study.current_fen().to_string())
    };
    let dialog = adw::Dialog::builder()
        .title("Set FEN Position")
        .content_width(480)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(16)
        .build();
    let entry = gtk::Entry::builder()
        .text(current)
        .placeholder_text(chess::START_FEN)
        .build();
    let err_lbl = gtk::Label::builder()
        .xalign(0.0)
        .visible(false)
        .css_classes(["caption", "error"])
        .build();
    let apply = gtk::Button::builder()
        .label("Load position")
        .halign(gtk::Align::End)
        .css_classes(["suggested-action"])
        .build();
    box_.append(&entry);
    box_.append(&err_lbl);
    box_.append(&apply);
    toolbar.set_content(Some(&box_));
    dialog.set_child(Some(&toolbar));

    let submit = {
        let rt = Rc::clone(rt);
        let entry = entry.clone();
        let err_lbl = err_lbl.clone();
        let dialog = dialog.clone();
        move || {
            let text = entry.text().to_string();
            let res = {
                let mut r = rt.borrow_mut();
                if r.pending_game_save_at.is_some() {
                    r.flush_game_save();
                }
                match r.study.set_fen(&text) {
                    Ok(()) => {
                        r.on_position_changed(true, false);
                        Ok(())
                    }
                    Err(msg) => Err(msg),
                }
            };
            match res {
                Ok(()) => {
                    dialog.close();
                }
                Err(msg) => {
                    err_lbl.set_label(&msg);
                    err_lbl.set_visible(true);
                }
            }
        }
    };
    {
        let s = submit.clone();
        apply.connect_clicked(move |_| s());
    }
    entry.connect_activate(move |_| submit());
    dialog.present(Some(&parent));
    entry.grab_focus();
}

fn prompt_import_pgn(rt: &Rc<RefCell<AppRuntime>>) {
    let parent = rt.borrow().window.clone();
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("PGN chess databases (*.pgn)"));
    filter.add_pattern("*.pgn");
    filter.add_pattern("*.PGN");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);

    let picker = gtk::FileDialog::builder()
        .title("Import PGN File")
        .filters(&filters)
        .build();
    let rt = Rc::clone(rt);
    picker.open(Some(&parent), gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res
            && let Some(path) = file.path()
        {
            let default_name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Imported")
                .to_string();
            rt.borrow_mut().start_pgn_import(path, default_name);
        }
    });
}

fn prompt_export_pgn(rt: &Rc<RefCell<AppRuntime>>) {
    let (parent, pgn) = {
        let r = rt.borrow();
        (r.window.clone(), r.study.game.to_pgn())
    };
    let picker = gtk::FileDialog::builder()
        .title("Export PGN")
        .initial_name("study.pgn")
        .build();
    let rt = Rc::clone(rt);
    picker.save(Some(&parent), gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res
            && let Some(path) = file.path()
        {
            match std::fs::write(&path, pgn.as_bytes()) {
                Ok(()) => rt
                    .borrow()
                    .show_toast(&format!("Exported PGN to {}.", path.display())),
                Err(err) => rt
                    .borrow()
                    .show_toast(&format!("Could not write PGN: {err}")),
            }
        }
    });
}

fn prompt_save_repertoire_line(rt: &Rc<RefCell<AppRuntime>>) {
    let (parent, suggested_title, pgn, side_default) = {
        let r = rt.borrow();
        let title = r
            .study
            .header_opening_label()
            .unwrap_or_else(|| "Study line".into());
        let pgn = r.study.game.to_pgn();
        let side = matches!(r.study.orientation, chess_state::board::Orientation::White);
        (r.window.clone(), title, pgn, side)
    };
    let dialog = adw::Dialog::builder()
        .title("Save Line to Repertoire")
        .content_width(400)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(16)
        .build();
    let title_entry = gtk::Entry::builder()
        .text(suggested_title)
        .placeholder_text("Chapter title")
        .build();
    let err_lbl = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["caption", "error"])
        .build();
    let side_group = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .homogeneous(true)
        .css_classes(["linked"])
        .build();
    let w_btn = gtk::ToggleButton::builder()
        .label("White repertoire")
        .active(side_default)
        .build();
    let b_btn = gtk::ToggleButton::builder()
        .label("Black repertoire")
        .active(!side_default)
        .build();
    b_btn.set_group(Some(&w_btn));
    side_group.append(&w_btn);
    side_group.append(&b_btn);

    let save_btn = gtk::Button::builder()
        .label("Save chapter")
        .halign(gtk::Align::End)
        .css_classes(["suggested-action"])
        .build();
    box_.append(&title_entry);
    box_.append(&side_group);
    box_.append(&err_lbl);
    box_.append(&save_btn);
    toolbar.set_content(Some(&box_));
    dialog.set_child(Some(&toolbar));

    let submit = {
        let rt = Rc::clone(rt);
        let dialog_ref = dialog.clone();
        let entry = title_entry.clone();
        let w_btn = w_btn.clone();
        let err_lbl = err_lbl.clone();
        move || {
            let title = entry.text().trim().to_string();
            if title.is_empty() {
                err_lbl.set_label("Enter a title for this repertoire chapter.");
                err_lbl.set_visible(true);
                return;
            }
            let side = if w_btn.is_active() { "white" } else { "black" };
            let db = rt.borrow().paths.database.clone();
            match store::save_chapter(&db, None, &title, side, &pgn) {
                Ok(new_id) => {
                    dialog_ref.close();
                    let mut r = rt.borrow_mut();
                    r.repertoire.selected_id = Some(new_id);
                    r.refresh_repertoire();
                    r.show_toast(&format!("Saved repertoire chapter \"{title}\"."));
                }
                Err(err) => {
                    err_lbl.set_label(&err);
                    err_lbl.set_visible(true);
                }
            }
        }
    };
    {
        let s = submit.clone();
        save_btn.connect_clicked(move |_| s());
    }
    title_entry.connect_activate(move |_| submit());
    dialog.present(Some(&parent));
    title_entry.grab_focus();
}

// ── Repertoire Hub Actions ───────────────────────────────────────────────────

fn handle_repertoire_action(rt: &Rc<RefCell<AppRuntime>>, action: RepertoireAction) {
    match action {
        RepertoireAction::SelectChapter(id) => {
            let mut r = rt.borrow_mut();
            r.repertoire.select_chapter(id);
            r.sync_repertoire();
        }
        RepertoireAction::SelectLine(idx) => {
            let mut r = rt.borrow_mut();
            r.repertoire.select_line(idx);
            r.sync_repertoire();
        }
        RepertoireAction::SelectNode(node) => {
            let mut r = rt.borrow_mut();
            r.repertoire.select_node(node);
            r.sync_repertoire();
        }
        RepertoireAction::StepFirst => {
            let mut r = rt.borrow_mut();
            r.repertoire.step_first();
            r.sync_repertoire();
        }
        RepertoireAction::StepPrev => {
            let mut r = rt.borrow_mut();
            r.repertoire.step_prev();
            r.sync_repertoire();
        }
        RepertoireAction::StepNext => {
            let mut r = rt.borrow_mut();
            r.repertoire.step_next();
            r.sync_repertoire();
        }
        RepertoireAction::StepLast => {
            let mut r = rt.borrow_mut();
            r.repertoire.step_last();
            r.sync_repertoire();
        }
        RepertoireAction::NewChapter => open_chapter_editor(rt, None),
        RepertoireAction::EditSelectedChapter => {
            let existing = {
                let mut r = rt.borrow_mut();
                if r.pending_game_save_at.is_some() {
                    r.flush_game_save();
                }
                r.repertoire.selected_chapter().cloned()
            };
            if let Some(ch) = existing {
                open_chapter_editor(rt, Some(ch));
            }
        }
        RepertoireAction::DeleteSelectedChapter => {
            let Some(ch) = rt.borrow().repertoire.selected_chapter().cloned() else {
                return;
            };
            let parent = rt.borrow().window.clone();
            let alert = adw::AlertDialog::builder()
                .heading("Delete repertoire chapter?")
                .body(format!(
                    "\"{}\" and its saved mastery progress will be permanently removed.",
                    ch.title
                ))
                .build();
            alert.add_response("cancel", "Cancel");
            alert.add_response("delete", "Delete");
            alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            alert.set_default_response(Some("cancel"));
            alert.set_close_response("cancel");
            let rt_cb = Rc::clone(rt);
            alert.connect_response(None, move |_, resp| {
                if resp == "delete" {
                    let db = rt_cb.borrow().paths.database.clone();
                    match store::delete_chapter(&db, ch.id) {
                        Ok(_) => {
                            let mut r = rt_cb.borrow_mut();
                            if r.study
                                .chapter_source
                                .as_ref()
                                .is_some_and(|s| s.id == ch.id)
                            {
                                r.study.chapter_source = None;
                                r.pending_game_save_at = None;
                            }
                            r.repertoire.drill = None;
                            r.refresh_repertoire();
                            r.show_toast(&format!("Deleted chapter \"{}\".", ch.title));
                        }
                        Err(err) => rt_cb
                            .borrow()
                            .show_toast(&format!("Could not delete chapter: {err}")),
                    }
                }
            });
            alert.present(Some(&parent));
        }
        RepertoireAction::OpenSelectedInStudy => {
            let mut r = rt.borrow_mut();
            if r.pending_game_save_at.is_some() {
                r.flush_game_save();
            }
            let Some(game) = r.repertoire.active_game().cloned() else {
                return;
            };
            let ch_source =
                r.repertoire
                    .selected_chapter()
                    .map(|c| chess_state::study::ChapterSource {
                        id: c.id,
                        title: c.title.clone(),
                        side: c.side.clone(),
                    });
            let node = r.repertoire.current_node;
            let orient = r.repertoire.orientation;
            r.study.load_game(
                None,
                None,
                game,
                node,
                None,
                Some(BackLink {
                    label: "Back to Repertoire".into(),
                    hub: Hub::Repertoire,
                }),
            );
            r.study.chapter_source = ch_source;
            r.study.orientation = orient;
            r.study.active_tab = StudyTab::Moves;
            r.switch_hub(Hub::Study);
            r.on_position_changed(true, false);
        }
        RepertoireAction::StartDrill { due_only } => {
            let mut r = rt.borrow_mut();
            match r.repertoire.start_drill(due_only) {
                Ok(_) => r.sync_repertoire(),
                Err(msg) => r.show_toast(&msg),
            }
        }
        RepertoireAction::StopDrill => {
            let mut r = rt.borrow_mut();
            r.repertoire.stop_drill();
            r.sync_repertoire();
        }
        RepertoireAction::DrillMove(uci) => {
            let mut r = rt.borrow_mut();
            let outcome = match r.repertoire.drill.as_mut() {
                Some(d) => d.submit_move(&uci),
                None => DrillStepOutcome::Ignored,
            };
            match outcome {
                DrillStepOutcome::Correct {
                    chapter_id,
                    line_id,
                    revision,
                    node,
                    first_try,
                    is_capture,
                } => {
                    r.play_move_sound(is_capture);
                    if first_try
                        && let Ok(updated) = store::record_repertoire_attempt(
                            &r.paths.database,
                            chapter_id,
                            &line_id,
                            revision,
                            node,
                            true,
                            chesscom::now(),
                        )
                    {
                        r.repertoire.apply_progress_update(updated);
                    }
                    let (expected_cursor, is_final) = r
                        .repertoire
                        .drill
                        .as_ref()
                        .map(|d| (d.cursor, d.cursor + 1 >= d.prompts.len()))
                        .unwrap_or((0, true));
                    r.repertoire.refresh_board();
                    r.sync_repertoire();
                    drop(r);
                    let rt_adv = Rc::clone(rt);
                    let delay = Duration::from_millis(if is_final { 260 } else { 180 });
                    glib::timeout_add_local_once(delay, move || {
                        let Ok(mut r) = rt_adv.try_borrow_mut() else {
                            return;
                        };
                        let opp_reply = match r.repertoire.drill.as_mut() {
                            Some(d)
                                if d.chapter_id == chapter_id
                                    && d.revision == revision
                                    && d.cursor == expected_cursor
                                    && d.answered_current =>
                            {
                                d.advance_keeping_feedback()
                            }
                            _ => return,
                        };
                        if let Some(opp_is_capture) = opp_reply {
                            r.play_move_sound(opp_is_capture);
                        }
                        r.repertoire.refresh_board();
                        r.sync_repertoire();
                    });
                }
                DrillStepOutcome::Wrong {
                    chapter_id,
                    line_id,
                    revision,
                    node,
                    first_miss,
                } => {
                    if first_miss
                        && let Ok(updated) = store::record_repertoire_attempt(
                            &r.paths.database,
                            chapter_id,
                            &line_id,
                            revision,
                            node,
                            false,
                            chesscom::now(),
                        )
                    {
                        r.repertoire.apply_progress_update(updated);
                    }
                    r.repertoire.refresh_board();
                    r.sync_repertoire();
                }
                DrillStepOutcome::Ignored => {}
            }
        }
        RepertoireAction::DrillHint => {
            let mut r = rt.borrow_mut();
            if let Some(ref mut d) = r.repertoire.drill {
                d.hint_shown = true;
            }
            r.repertoire.refresh_board();
            r.sync_repertoire();
        }
        RepertoireAction::DrillReveal => {
            let mut r = rt.borrow_mut();
            if let Some((cid, lid, rev, node, first_miss)) =
                r.repertoire.drill.as_mut().and_then(|d| d.reveal())
                && first_miss
                && let Ok(updated) = store::record_repertoire_attempt(
                    &r.paths.database,
                    cid,
                    &lid,
                    rev,
                    node,
                    false,
                    chesscom::now(),
                )
            {
                r.repertoire.apply_progress_update(updated);
            }
            r.repertoire.refresh_board();
            r.sync_repertoire();
        }
    }
}

fn open_chapter_editor(rt: &Rc<RefCell<AppRuntime>>, existing: Option<store::SavedChapter>) {
    let parent = rt.borrow().window.clone();
    if parent.visible_dialog().is_some() {
        return;
    }
    let rt_cb = Rc::clone(rt);
    show_chapter_editor_dialog(&parent, existing.as_ref(), move |id, title, side, pgn| {
        let db = rt_cb.borrow().paths.database.clone();
        let saved_id = store::save_chapter(&db, id, &title, &side, &pgn)?;
        let mut r = rt_cb.borrow_mut();
        if r.study
            .chapter_source
            .as_ref()
            .is_some_and(|s| s.id == saved_id)
        {
            r.study.chapter_source = None;
            r.pending_game_save_at = None;
        }
        r.repertoire.selected_id = Some(saved_id);
        r.repertoire.drill = None;
        r.refresh_repertoire();
        r.show_toast(&format!(
            "{} chapter \"{title}\".",
            if id.is_some() { "Updated" } else { "Created" }
        ));
        Ok(())
    });
}

// ── Train Hub Actions (Gym · Guess the Move · History) ───────────────────────

fn handle_train_action(rt: &Rc<RefCell<AppRuntime>>, action: TrainAction) {
    match action {
        TrainAction::SwitchTab(tab) => {
            let mut r = rt.borrow_mut();
            r.train.active_tab = tab;
            if tab == TrainTab::GuessMove {
                r.last_master_tick = Instant::now();
            }
            if !r.train_loaded {
                r.refresh_train();
            } else {
                r.sync_train();
            }
            if tab == TrainTab::Puzzles
                && r.train.active_puzzle.is_none()
                && !r.train.puzzle_loading
            {
                r.start_puzzle_load(false);
            }
        }
        TrainAction::GymSelectAccount(id) => {
            let mut r = rt.borrow_mut();
            r.train.gym_owner_id = Some(id);
            r.train.active_attempt = None;
            r.train.gym_solution_node = None;
            r.refresh_train();
        }
        TrainAction::GymRefreshPool => {
            let mut r = rt.borrow_mut();
            let Some(oid) = r.train.gym_owner_id else {
                return;
            };
            match store::pooled(&r.paths.database).and_then(|c| gym::personal::refresh(&c, oid)) {
                Ok(()) => {
                    r.refresh_train();
                    r.show_toast("Synced Gym pool from reviewed games.");
                }
                Err(err) => r.show_toast(&format!("Gym sync error: {err}")),
            }
        }
        TrainAction::GymDiscoverTactics => {
            let oid = rt.borrow().train.gym_owner_id;
            if let Some(id) = oid {
                rt.borrow_mut().start_gym_discovery(id);
            } else {
                open_accounts_dialog(rt);
            }
        }
        TrainAction::GymStart(mode) => {
            let mut r = rt.borrow_mut();
            let Some(oid) = r.train.gym_owner_id else {
                return;
            };
            let res = store::pooled(&r.paths.database).and_then(|conn| {
                let Some(aid) = gym::start(&conn, oid, &mode, chesscom::now())? else {
                    return Ok(None);
                };
                let att = gym::load(&conn, oid, aid)?;
                let needs_check = att.state == "checking";
                let view = gym::view(&att)?;
                Ok(Some((view, needs_check)))
            });
            match res {
                Ok(Some((view, needs_check))) => {
                    let aid = view.id;
                    r.train.gym_solution_node = None;
                    r.train.gym_interaction.last_move = parse_uci_squares(&view.played);
                    r.train.active_attempt = Some(view);
                    r.sync_train();
                    if needs_check {
                        r.start_gym_engine_check(oid, aid);
                    }
                }
                Ok(None) => {
                    r.show_toast("No exercises available yet — review games or run Find tactics.")
                }
                Err(err) => r.show_toast(&format!("Could not start exercise: {err}")),
            }
        }
        TrainAction::GymMove(uci) => run_gym_attempt_action(rt, "move", &uci),
        TrainAction::GymReveal => run_gym_attempt_action(rt, "reveal", ""),
        TrainAction::GymRestart => run_gym_attempt_action(rt, "restart", ""),
        TrainAction::GymRetry => run_gym_attempt_action(rt, "retry", ""),
        TrainAction::GymReplay => run_gym_attempt_action(rt, "replay", ""),
        TrainAction::GymNext => {
            let mode = rt
                .borrow()
                .train
                .active_attempt
                .as_ref()
                .map(|v| v.mode.clone());
            if let Some(m) = mode {
                rt.borrow_mut().train.active_attempt = None;
                handle_train_action(rt, TrainAction::GymStart(m));
            }
        }
        TrainAction::GymStepSolution(delta) => {
            let mut r = rt.borrow_mut();
            let next_node = if let Some(ref view) = r.train.active_attempt
                && let Some(ref sol) = view.solution
            {
                let main = sol.mainline();
                if main.is_empty() {
                    None
                } else {
                    let cur_idx = r
                        .train
                        .gym_solution_node
                        .and_then(|nid| main.iter().position(|x| *x == nid))
                        .unwrap_or_else(|| view.game.mainline().len().saturating_sub(1));
                    let ni = if delta == 0 {
                        0
                    } else if delta < 0 {
                        cur_idx.saturating_sub(1)
                    } else {
                        (cur_idx + 1).min(main.len() - 1)
                    };
                    Some(main[ni])
                }
            } else {
                None
            };
            r.train.gym_solution_node = next_node;
            r.sync_train();
        }
        TrainAction::GymOpenInStudy => {
            let mut r = rt.borrow_mut();
            let Some(ref view) = r.train.active_attempt else {
                return;
            };
            let (game, node) = gym_study_game(view);
            let orient = if view.side == "black" {
                Orientation::Black
            } else {
                Orientation::White
            };
            r.study.load_game(
                None,
                None,
                game,
                node,
                None,
                Some(BackLink {
                    label: "Back to Gym".into(),
                    hub: Hub::Train,
                }),
            );
            r.study.orientation = orient;
            r.study.active_tab = StudyTab::Moves;
            r.switch_hub(Hub::Study);
            r.on_position_changed(true, false);
        }
        TrainAction::GymExitToHome => {
            let mut r = rt.borrow_mut();
            r.gym_check_cancel.store(true, Ordering::Relaxed);
            r.train.gym_checking = false;
            r.train.active_attempt = None;
            r.train.gym_solution_node = None;
            r.refresh_train();
        }
        TrainAction::OpenAccountsDialog => open_accounts_dialog(rt),

        // ── Lichess Puzzles ──
        TrainAction::PuzzleSetSource(source) => {
            let open_dialog = {
                let mut r = rt.borrow_mut();
                if source == PuzzleSource::Offline && r.train.puzzle_pack.total == 0 {
                    r.sync_train();
                    true
                } else {
                    r.train.puzzle_source = source;
                    let reload_now = r
                        .train
                        .active_puzzle
                        .as_ref()
                        .is_none_or(|ap| ap.step == 0 && !ap.outcome_recorded);
                    if reload_now {
                        r.start_puzzle_load(false);
                    } else {
                        r.sync_train();
                    }
                    false
                }
            };
            if open_dialog {
                open_puzzle_pack_dialog(rt);
            }
        }
        TrainAction::PuzzleSetMode(mode) => {
            let mut r = rt.borrow_mut();
            r.train.puzzle_mode = mode;
            let reload_now = r
                .train
                .active_puzzle
                .as_ref()
                .is_none_or(|ap| ap.step == 0 && !ap.outcome_recorded);
            if reload_now {
                r.start_puzzle_load(false);
            } else {
                r.sync_train();
            }
        }
        TrainAction::PuzzleSetRatingRange { min, max } => {
            let mut r = rt.borrow_mut();
            r.train.puzzle_min_rating = min.clamp(600, 3000);
            r.train.puzzle_max_rating = max.clamp(r.train.puzzle_min_rating, 3000);
            if r.train.puzzle_source == PuzzleSource::Offline
                && r.train
                    .active_puzzle
                    .as_ref()
                    .is_none_or(|ap| ap.step == 0 && !ap.outcome_recorded)
            {
                r.start_puzzle_load(false);
            } else {
                r.sync_train();
            }
        }
        TrainAction::PuzzleToggleTheme { theme, active } => {
            let mut r = rt.borrow_mut();
            r.train.toggle_puzzle_theme(&theme, active);
            let reload_now = r
                .train
                .active_puzzle
                .as_ref()
                .is_none_or(|ap| ap.step == 0 && !ap.outcome_recorded);
            if reload_now {
                r.start_puzzle_load(false);
            } else {
                r.sync_train();
            }
        }
        TrainAction::PuzzleClearThemes => {
            let mut r = rt.borrow_mut();
            r.train.clear_puzzle_themes();
            let reload_now = r
                .train
                .active_puzzle
                .as_ref()
                .is_none_or(|ap| ap.step == 0 && !ap.outcome_recorded);
            if reload_now {
                r.start_puzzle_load(false);
            } else {
                r.sync_train();
            }
        }
        TrainAction::PuzzleLoadNext => {
            rt.borrow_mut().start_puzzle_load(false);
        }
        TrainAction::PuzzleLoadDaily => {
            rt.borrow_mut().start_puzzle_load(true);
        }
        TrainAction::PuzzleMove(uci) => {
            let reply_sched = {
                let mut r = rt.borrow_mut();
                let res = r
                    .train
                    .active_puzzle
                    .as_mut()
                    .and_then(|ap| ap.submit_move(&uci).ok());
                let Some(step_res) = res else {
                    r.sync_train();
                    return;
                };
                match step_res {
                    PuzzleStepResult::ContinueWaitingReply { san } => {
                        r.play_move_sound(san.contains('x'));
                        let pid = r
                            .train
                            .active_puzzle
                            .as_ref()
                            .map(|ap| ap.puzzle.id.clone())
                            .unwrap_or_default();
                        let expected_step = r
                            .train
                            .active_puzzle
                            .as_ref()
                            .map(|ap| ap.step)
                            .unwrap_or(0);
                        r.sync_train();
                        Some((pid, expected_step))
                    }
                    PuzzleStepResult::Solved {
                        san,
                        record_outcome,
                        rated,
                    } => {
                        r.play_move_sound(san.contains('x'));
                        if record_outcome
                            && let Some(p) =
                                r.train.active_puzzle.as_ref().map(|ap| ap.puzzle.clone())
                            && let Ok((prof, delta)) =
                                puzzles::record_attempt(&r.paths.database, &p, true, rated)
                        {
                            r.train.puzzle_profile = prof;
                            if let Some(ap) = r.train.active_puzzle.as_mut() {
                                ap.set_rating_delta(delta);
                            }
                        }
                        r.sync_train();
                        None
                    }
                    PuzzleStepResult::Wrong {
                        record_outcome,
                        rated,
                        ..
                    } => {
                        if record_outcome
                            && let Some(p) =
                                r.train.active_puzzle.as_ref().map(|ap| ap.puzzle.clone())
                            && let Ok((prof, delta)) =
                                puzzles::record_attempt(&r.paths.database, &p, false, rated)
                        {
                            r.train.puzzle_profile = prof;
                            if let Some(ap) = r.train.active_puzzle.as_mut() {
                                ap.set_rating_delta(delta);
                            }
                        }
                        r.sync_train();
                        None
                    }
                }
            };
            if let Some((pid, expected_step)) = reply_sched {
                let rt_cb = Rc::clone(rt);
                glib::timeout_add_local_once(Duration::from_millis(220), move || {
                    let mut r = rt_cb.borrow_mut();
                    let matches = r
                        .train
                        .active_puzzle
                        .as_ref()
                        .is_some_and(|ap| ap.puzzle.id == pid && ap.step == expected_step);
                    if !matches {
                        return;
                    }
                    let is_cap = r
                        .train
                        .active_puzzle
                        .as_ref()
                        .and_then(|ap| ap.solution_line_san.get(ap.step))
                        .is_some_and(|s| s.contains('x'));
                    if let Some(ap) = r.train.active_puzzle.as_mut()
                        && let Ok(Some(_)) = ap.apply_opponent_reply()
                    {
                        r.play_move_sound(is_cap);
                    }
                    r.sync_train();
                });
            }
        }
        TrainAction::PuzzleHint => {
            let mut r = rt.borrow_mut();
            if let Some(ap) = r.train.active_puzzle.as_mut() {
                let _ = ap.use_hint();
            }
            r.sync_train();
        }
        TrainAction::PuzzleReveal => {
            let mut r = rt.borrow_mut();
            let outcome = r.train.active_puzzle.as_mut().map(|ap| ap.reveal());
            if let Some((true, rated)) = outcome
                && let Some(p) = r.train.active_puzzle.as_ref().map(|ap| ap.puzzle.clone())
                && let Ok((prof, delta)) =
                    puzzles::record_attempt(&r.paths.database, &p, false, rated)
            {
                r.train.puzzle_profile = prof;
                if let Some(ap) = r.train.active_puzzle.as_mut() {
                    ap.set_rating_delta(delta);
                }
            }
            r.sync_train();
        }
        TrainAction::PuzzleRetry => {
            let mut r = rt.borrow_mut();
            if let Some(ap) = r.train.active_puzzle.as_mut() {
                ap.retry_after_mistake();
            }
            r.sync_train();
        }
        TrainAction::PuzzleReplay => {
            let mut r = rt.borrow_mut();
            if let Some(ap) = r.train.active_puzzle.as_mut() {
                ap.replay_from_start();
            }
            r.sync_train();
        }
        TrainAction::PuzzleStepSolution(delta) => {
            let mut r = rt.borrow_mut();
            if let Some(ap) = r.train.active_puzzle.as_mut() {
                ap.step_solution(delta);
            }
            r.sync_train();
        }
        TrainAction::PuzzleOpenInStudy => {
            let mut r = rt.borrow_mut();
            let Some(ref ap) = r.train.active_puzzle else {
                return;
            };
            let include_sol = ap.is_complete();
            let orient = ap.orientation();
            match puzzles::puzzle_to_study_game(&ap.puzzle, include_sol) {
                Ok((game, start_node)) => {
                    r.study.load_game(
                        None,
                        None,
                        game,
                        start_node,
                        None,
                        Some(BackLink {
                            label: "Back to Puzzles".into(),
                            hub: Hub::Train,
                        }),
                    );
                    r.study.orientation = orient;
                    r.study.active_tab = StudyTab::Moves;
                    r.switch_hub(Hub::Study);
                    r.on_position_changed(true, false);
                }
                Err(err) => r.show_toast(&format!("Could not open puzzle in Study: {err}")),
            }
        }
        TrainAction::PuzzleOpenPackDialog => open_puzzle_pack_dialog(rt),

        // ── Guess the Move ──
        TrainAction::PickerSelectDb(name) => {
            let mut r = rt.borrow_mut();
            r.train.picker_db = Some(name);
            r.reload_picker_games();
            r.sync_train();
        }
        TrainAction::PickerSearchChanged(q) => {
            let mut r = rt.borrow_mut();
            r.train.picker_query = q;
            r.reload_picker_games();
            r.sync_train();
        }
        TrainAction::PickerSetOpening(opening) => {
            let mut r = rt.borrow_mut();
            r.train.picker_opening = opening;
            r.reload_picker_games();
            r.sync_train();
        }
        TrainAction::PickerTogglePosition(open) => {
            let mut r = rt.borrow_mut();
            r.train.picker_position_open = open;
            r.sync_train();
        }
        TrainAction::PickerPositionMove(uci) => {
            let mut r = rt.borrow_mut();
            let is_cap = r
                .train
                .picker_position
                .board_state
                .legal_moves
                .iter()
                .find(|m| m.uci.eq_ignore_ascii_case(&uci))
                .is_some_and(|m| m.san.contains('x'));
            if r.train.picker_position.play_uci(&uci).is_ok() {
                r.play_move_sound(is_cap);
                r.reload_picker_games();
                r.sync_train();
            }
        }
        TrainAction::PickerPositionStep(delta) => {
            let mut r = rt.borrow_mut();
            let moved = if delta < 0 {
                r.train.picker_position.step_back()
            } else {
                r.train.picker_position.step_forward()
            };
            if moved {
                r.reload_picker_games();
                r.sync_train();
            }
        }
        TrainAction::PickerPositionFlip => {
            let mut r = rt.borrow_mut();
            r.train.picker_position.flip();
            r.sync_train();
        }
        TrainAction::PickerPositionReset => {
            let mut r = rt.borrow_mut();
            r.train.picker_position.reset();
            r.reload_picker_games();
            r.sync_train();
        }
        TrainAction::PickerClearFilters => {
            let mut r = rt.borrow_mut();
            r.train.picker_position.reset();
            r.train.picker_opening = None;
            r.train.picker_query.clear();
            r.reload_picker_games();
            r.sync_train();
        }
        TrainAction::PickerSetSide(side) => {
            let mut r = rt.borrow_mut();
            r.train.picker_side = side;
            r.sync_train();
        }
        TrainAction::PickerSetStartMove(m) => {
            let mut r = rt.borrow_mut();
            r.train.picker_start_move = m.clamp(1, 40);
        }
        TrainAction::PickerSetSeconds(secs) => {
            let mut r = rt.borrow_mut();
            let clamped = secs.min(600);
            r.train.picker_seconds = clamped;
            r.config.borrow_mut().guess_think_seconds = clamped;
            r.schedule_config_save();
        }
        TrainAction::MasterStartGame { game_id, node } => {
            let mut r = rt.borrow_mut();
            let side_pref = r.train.picker_side.clone();
            let pos_filtered = r.train.picker_position.is_filtered();
            let target_fen =
                pos_filtered.then(|| r.train.picker_position.current_fen().to_string());
            let target_node = pos_filtered.then_some(node);
            let fallback_side = if r.train.picker_position.orientation == Orientation::Black {
                "black"
            } else {
                "white"
            };
            match store::load_game(&r.paths.database, game_id) {
                Ok(g) => {
                    if let Err(err) = r.launch_guess_the_move(
                        game_id,
                        g,
                        target_node,
                        target_fen.as_deref(),
                        &side_pref,
                        fallback_side,
                    ) {
                        r.show_toast(&err);
                    }
                }
                Err(err) => r.show_toast(&format!("Could not start session: {err}")),
            }
        }
        TrainAction::MasterStartRandom => {
            let mut r = rt.borrow_mut();
            if r.train.picker_games.is_empty() {
                r.show_toast("No matching games available for current filters.");
                return;
            }
            let side_pref = r.train.picker_side.clone();
            let pos_filtered = r.train.picker_position.is_filtered();
            let target_fen =
                pos_filtered.then(|| r.train.picker_position.current_fen().to_string());
            let fallback_side = if r.train.picker_position.orientation == Orientation::Black {
                "black"
            } else {
                "white"
            };
            // Prefer decisive games when playing as the winner, falling back to all candidates.
            let mut candidates: Vec<(i64, usize)> = if side_pref == "winner" {
                let decisive: Vec<(i64, usize)> = r
                    .train
                    .picker_games
                    .iter()
                    .filter(|g| g.result == "1-0" || g.result == "0-1")
                    .map(|g| (g.id, g.node))
                    .collect();
                if decisive.is_empty() {
                    r.train
                        .picker_games
                        .iter()
                        .map(|g| (g.id, g.node))
                        .collect()
                } else {
                    decisive
                }
            } else {
                r.train
                    .picker_games
                    .iter()
                    .map(|g| (g.id, g.node))
                    .collect()
            };
            // Deterministic-free fast shuffle using wall-clock nanoseconds.
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos() as usize)
                .unwrap_or(1);
            let n = candidates.len();
            candidates.rotate_left(seed % n);
            let mut last_err = "Could not start a random matching game.".to_string();
            for (gid, node) in candidates {
                let Ok(g) = store::load_game(&r.paths.database, gid) else {
                    continue;
                };
                match r.launch_guess_the_move(
                    gid,
                    g,
                    pos_filtered.then_some(node),
                    target_fen.as_deref(),
                    &side_pref,
                    fallback_side,
                ) {
                    Ok(()) => return,
                    Err(e) => last_err = e,
                }
            }
            r.show_toast(&last_err);
        }
        TrainAction::MasterResumeSaved => {
            let mut r = rt.borrow_mut();
            let Some((rec, _)) = r.train.resumable_session.clone() else {
                return;
            };
            let think_secs = r.train.picker_seconds;
            match store::load_game(&r.paths.database, rec.game_id)
                .and_then(|g| ActiveMasterSession::from_record(rec, g))
            {
                Ok(mut sess) => {
                    // Restarting / resuming a game resets the thinking clock to the full duration.
                    sess.reset_thinking_clock(think_secs);
                    r.train.active_master = Some(sess);
                    r.persist_active_master();
                    r.last_master_tick = Instant::now();
                    r.sync_train();
                }
                Err(err) => r.show_toast(&format!("Could not resume session: {err}")),
            }
        }
        TrainAction::MasterDiscardSaved => {
            let mut r = rt.borrow_mut();
            if let Some((rec, _)) = r.train.resumable_session.take() {
                let _ = store::delete_master_session(&r.paths.database, &rec.id);
            }
            r.sync_train();
            r.show_toast("Discarded unfinished session.");
        }
        TrainAction::MasterGuessMove(uci) => {
            let mut r = rt.borrow_mut();
            let res = r.train.active_master.as_mut().map(|s| s.submit_guess(&uci));
            match res {
                Some(Ok(san)) => {
                    r.play_move_sound(san.contains('x'));
                    r.persist_active_master();
                    r.sync_train();
                }
                Some(Err(err)) => r.show_toast(&err),
                None => {}
            }
        }
        TrainAction::MasterUndoGuess => {
            let mut r = rt.borrow_mut();
            if r.voice_recorder.is_recording() {
                r.show_toast("Stop recording before changing move.");
                return;
            }
            if r.dictation_active
                .as_ref()
                .is_some_and(|(t, _)| t.is_master())
            {
                r.show_toast("Stop dictation before changing move.");
                return;
            }
            let undone = r
                .train
                .active_master
                .as_mut()
                .is_some_and(ActiveMasterSession::undo_guess);
            if undone {
                r.persist_active_master();
                r.play_move_sound(false);
                r.sync_train();
            }
        }
        TrainAction::MasterNoteChanged(text) => {
            let mut r = rt.borrow_mut();
            let readiness_changed = if let Some(ref mut s) = r.train.active_master {
                let was_ready = s.has_explanation();
                s.pending_note = text;
                was_ready != s.has_explanation()
            } else {
                false
            };
            if readiness_changed {
                r.sync_train();
            }
        }
        TrainAction::MasterToggleDictate => {
            let mut r = rt.borrow_mut();
            let target = r.train.active_master.as_ref().and_then(|s| {
                matches!(s.phase, MasterPhase::Explaining { .. }).then(|| {
                    let baseline = r
                        .train_view
                        .as_ref()
                        .map(|tv| tv.current_master_note_text())
                        .unwrap_or_else(|| s.pending_note.clone());
                    DictationTarget::MasterNote {
                        session_id: s.id.clone(),
                        cursor: s.cursor,
                        baseline,
                    }
                })
            });
            if let Some(target) = target {
                r.toggle_dictation(target);
            }
        }
        TrainAction::MasterToggleRecord => {
            let mut r = rt.borrow_mut();
            if r.voice_recorder.is_recording() {
                match r.voice_recorder.stop() {
                    Ok(RecorderState::Ready {
                        recording_id,
                        duration_secs,
                        ..
                    }) => {
                        r.train.recording_active = false;
                        r.train.recording_level = 0.0;
                        r.train.recording_secs = 0.0;
                        if let Some(ref mut s) = r.train.active_master {
                            s.pending_audio = Some(MasterAudioNote {
                                recording_id: recording_id.clone(),
                                duration_secs,
                                transcript: None,
                            });
                        }
                        r.persist_active_master();
                        r.sync_train();
                        // Auto-transcribe silently when Superwhisper or whisper-cli is available.
                        if r.has_transcriber() {
                            r.start_whisper_transcription(recording_id, duration_secs, false);
                        }
                    }
                    Ok(_) => {
                        r.train.recording_active = false;
                        r.sync_train();
                    }
                    Err(err) => {
                        r.train.recording_active = false;
                        r.train.recording_level = 0.0;
                        r.show_toast(&format!("Recording error: {err}"));
                        r.sync_train();
                    }
                }
            } else {
                let in_explaining = r
                    .train
                    .active_master
                    .as_ref()
                    .is_some_and(|s| matches!(s.phase, MasterPhase::Explaining { .. }));
                if !in_explaining {
                    r.show_toast("Play a candidate move first to record an explanation.");
                    return;
                }
                let rid = format!("gtm-{}.wav", chesscom::now());
                match r.voice_recorder.start(&rid) {
                    Ok(_) => {
                        r.train.recording_active = true;
                        r.train.recording_level = 0.0;
                        r.train.recording_secs = 0.0;
                        r.sync_train();
                    }
                    Err(err) => r.show_toast(&err),
                }
            }
        }
        TrainAction::MasterPlayPendingAudio => {
            let r = rt.borrow();
            if let Some(ref s) = r.train.active_master
                && let Some(ref a) = s.pending_audio
                && chess_audio::is_valid_recording_id(&a.recording_id)
                && let Err(err) = r
                    .audio_player
                    .play_wav(&r.paths.audio_dir.join(&a.recording_id))
            {
                r.show_toast(&err);
            }
        }
        TrainAction::MasterDiscardPendingAudio => {
            let mut r = rt.borrow_mut();
            r.audio_player.stop_all();
            r.voice_recorder.discard_unrevealed();
            if let Some(ref mut s) = r.train.active_master
                && let Some(a) = s.pending_audio.take()
                && chess_audio::is_valid_recording_id(&a.recording_id)
            {
                let _ = std::fs::remove_file(r.paths.audio_dir.join(&a.recording_id));
            }
            r.persist_active_master();
            r.sync_train();
        }
        TrainAction::MasterTranscribePending => {
            let info = rt.borrow().train.active_master.as_ref().and_then(|s| {
                s.pending_audio
                    .as_ref()
                    .map(|a| (a.recording_id.clone(), a.duration_secs))
            });
            if let Some((rid, dur)) = info {
                rt.borrow_mut().start_whisper_transcription(rid, dur, false);
            }
        }
        TrainAction::MasterReveal => {
            let mut r = rt.borrow_mut();
            if r.voice_recorder.is_recording() {
                r.show_toast("Stop recording before revealing.");
                return;
            }
            if r.dictation_active
                .as_ref()
                .is_some_and(|(t, _)| t.is_master())
            {
                r.show_toast("Stop dictation before revealing.");
                return;
            }
            let engine_opt = r.effective_engine();
            let Some(ref mut s) = r.train.active_master else {
                return;
            };
            let MasterPhase::Explaining { ref guess_uci, .. } = s.phase else {
                return;
            };
            if !s.has_explanation() {
                r.show_toast("Explain your move with text or audio before revealing.");
                return;
            }
            if let Some(exe) = engine_opt {
                let fen = s.current_fen().to_string();
                let turn = s.side.clone();
                let session_id = s.id.clone();
                let cursor = s.cursor;
                let guess = guess_uci.clone();
                s.checking_eval = true;
                r.sync_train();
                let tx = r.tx.clone();
                thread::spawn(move || {
                    let cancel = AtomicBool::new(false);
                    let req = EngineRequest {
                        initial_fen: fen,
                        moves: vec![guess],
                        nodes: Some(40_000),
                        elo: None,
                    };
                    let opp_turn = if turn == "black" { "white" } else { "black" };
                    let note = chess_core::engine::analyze(&exe, &req, &cancel)
                        .map(|res| {
                            let sc = EvalScore::from_turn_score(res.score_cp, res.mate, opp_turn);
                            format!(
                                "Stockfish after your move: {} (depth {})",
                                sc.format_label(),
                                res.depth
                            )
                        })
                        .unwrap_or_default();
                    let _ = tx.send(AppEvent::MasterEvalDone {
                        session_id,
                        cursor,
                        eval_note: note,
                    });
                });
            } else {
                r.voice_recorder.commit_revealed();
                let is_cap = r
                    .train
                    .active_master
                    .as_mut()
                    .and_then(|s| s.reveal(String::new()))
                    .is_some_and(|e| e.master_san.contains('x'));
                r.persist_active_master();
                r.play_move_sound(is_cap);
                r.sync_train();
            }
        }
        TrainAction::MasterNextTurn => {
            let mut r = rt.borrow_mut();
            if let Some(ref mut s) = r.train.active_master {
                s.next_turn();
            }
            r.persist_active_master();
            r.last_master_tick = Instant::now();
            r.sync_train();
        }
        TrainAction::MasterFinishAndSave => {
            let mut r = rt.borrow_mut();
            r.cancel_active_dictation();
            r.voice_recorder.cancel();
            let Some(sess) = r.train.active_master.take() else {
                return;
            };
            let now = chesscom::now();
            let payload = sess.to_review_json(now);
            let serialized = payload.to_string();
            match store::save_review(&r.paths.database, &sess.id, &serialized) {
                Ok(()) => {
                    let _ = store::delete_master_session(&r.paths.database, &sess.id);
                    r.train.selected_review_id = Some(sess.id);
                    r.train.active_tab = TrainTab::History;
                    r.refresh_train();
                    r.show_toast("Saved session to Training History.");
                }
                Err(err) => {
                    r.train.active_master = Some(sess);
                    r.show_toast(&format!("Could not save session: {err}"));
                }
            }
        }
        TrainAction::MasterOpenInStudy => {
            let mut r = rt.borrow_mut();
            let Some(ref s) = r.train.active_master else {
                return;
            };
            let game_id = s.game_id;
            let node = s.current_node_id();
            let orient = s.orientation();
            let game = s.game.clone();
            r.study.load_game(
                Some(game_id),
                None,
                game,
                node,
                None,
                Some(BackLink {
                    label: "Back to Train".into(),
                    hub: Hub::Train,
                }),
            );
            r.study.linked_study = r.lookup_linked_study(game_id);
            r.study.orientation = orient;
            r.study.active_tab = StudyTab::Moves;
            r.switch_hub(Hub::Study);
            r.on_position_changed(true, false);
        }
        TrainAction::MasterAbandonActive => {
            let mut r = rt.borrow_mut();
            r.cancel_active_dictation();
            r.voice_recorder.cancel();
            r.persist_active_master();
            r.train.active_master = None;
            r.refresh_train();
            r.show_toast("Session paused and saved — resume anytime.");
        }

        // ── History ──
        TrainAction::HistorySelect(id) => {
            let mut r = rt.borrow_mut();
            r.train.selected_review_id = Some(id);
            r.sync_train();
        }
        TrainAction::HistoryPlayAudio(recording_id) => {
            let r = rt.borrow();
            if !chess_audio::is_valid_recording_id(&recording_id) {
                r.show_toast("Invalid recording filename.");
                return;
            }
            if let Err(err) = r
                .audio_player
                .play_wav(&r.paths.audio_dir.join(&recording_id))
            {
                r.show_toast(&err);
            }
        }
        TrainAction::HistoryTranscribe { recording_id } => {
            let dur = rt
                .borrow()
                .train
                .reviews
                .iter()
                .flat_map(|r| r.entries.iter())
                .find_map(|e| {
                    e.audio
                        .as_ref()
                        .filter(|a| a.recording_id == recording_id)
                        .map(|a| a.duration_secs)
                })
                .unwrap_or(10.0);
            rt.borrow_mut()
                .start_whisper_transcription(recording_id, dur, true);
        }
        TrainAction::HistoryExportPgn(id) => {
            let (parent, pgn_opt) = {
                let r = rt.borrow();
                let pgn = r
                    .train
                    .reviews
                    .iter()
                    .find(|rev| rev.id == id)
                    .map(export_review_pgn);
                (r.window.clone(), pgn)
            };
            let Some(pgn) = pgn_opt else {
                return;
            };
            let fd = gtk::FileDialog::builder()
                .title("Export annotated training PGN")
                .initial_name(format!("{id}.pgn"))
                .build();
            let rt_cb = Rc::clone(rt);
            fd.save(Some(&parent), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    match std::fs::write(&path, &pgn) {
                        Ok(()) => rt_cb.borrow().show_toast("Exported annotated PGN."),
                        Err(e) => rt_cb
                            .borrow()
                            .show_toast(&format!("Could not save PGN: {e}")),
                    }
                }
            });
        }
        TrainAction::HistoryDelete(id) => {
            let mut r = rt.borrow_mut();
            match store::delete_review(&r.paths.database, &id) {
                Ok(_) => {
                    r.refresh_train();
                    r.show_toast("Deleted training session.");
                }
                Err(err) => r.show_toast(&format!("Could not delete session: {err}")),
            }
        }
    }
}

fn run_gym_attempt_action(rt: &Rc<RefCell<AppRuntime>>, kind: &str, uci: &str) {
    let mut r = rt.borrow_mut();
    let (Some(oid), Some(cur)) = (r.train.gym_owner_id, r.train.active_attempt.as_ref()) else {
        return;
    };
    let cur_id = cur.id;
    let cur_cursor = cur.cursor;
    let res = store::pooled(&r.paths.database).and_then(|conn| {
        let att = gym::load(&conn, oid, cur_id)?;
        let (next_id, needs_check) =
            gym::action(&conn, &att, kind, cur_cursor, uci, chesscom::now())?;
        let next_att = gym::load(&conn, oid, next_id)?;
        let view = gym::view(&next_att)?;
        let stats = gym::stats(&conn, oid).unwrap_or_default();
        Ok((view, needs_check, stats))
    });
    match res {
        Ok((view, needs_check, stats)) => {
            let aid = view.id;
            if kind == "move" {
                r.play_move_sound(false);
            }
            r.train.gym_solution_node = None;
            r.train.gym_interaction.last_move = parse_uci_squares(&view.played);
            r.train.active_attempt = Some(view);
            r.train.gym_stats = stats;
            r.sync_train();
            if needs_check {
                r.start_gym_engine_check(oid, aid);
            }
        }
        Err(err) => r.show_toast(&format!("Gym error: {err}")),
    }
}

fn handle_studies_action(rt: &Rc<RefCell<AppRuntime>>, action: StudiesAction) {
    match action {
        StudiesAction::NewStudy => {
            let mut r = rt.borrow_mut();
            if r.pending_game_save_at.is_some() {
                r.flush_game_save();
            }
            r.study.new_board();
            r.study.back_link = Some(BackLink {
                label: "Back to Studies".into(),
                hub: Hub::Studies,
            });
            r.switch_hub(Hub::Study);
            r.on_position_changed(true, false);
        }
        StudiesAction::OpenStudy(id) => {
            rt.borrow_mut().open_study_in_study(id, true);
        }
        StudiesAction::RenameStudy { id, current_title } => {
            prompt_rename_study(rt, id, &current_title);
        }
        StudiesAction::DuplicateStudy(id) => {
            let mut r = rt.borrow_mut();
            if r.pending_game_save_at.is_some() {
                r.flush_game_save();
            }
            let db = r.paths.database.clone();
            match store::load_study(&db, id) {
                Ok(saved) => {
                    let copy_title = format!("{} (copy)", saved.title);
                    match store::save_study(
                        &db,
                        None,
                        &copy_title,
                        saved.source_game_id,
                        false,
                        &saved.pgn,
                    ) {
                        Ok(_) => {
                            if let Some(gid) = r.study.game_id {
                                r.study.linked_study = r.lookup_linked_study(gid);
                                if let Some(ref sv) = r.study_view {
                                    sv.sync_context_bar(&r.study);
                                }
                            }
                            r.refresh_studies();
                            r.show_toast(&format!("Duplicated \"{copy_title}\"."));
                        }
                        Err(err) => r.show_toast(&format!("Could not duplicate study: {err}")),
                    }
                }
                Err(err) => r.show_toast(&format!("Could not load study: {err}")),
            }
        }
        StudiesAction::DeleteStudy(id) => {
            let (parent, title) = {
                let r = rt.borrow();
                let title = r
                    .studies
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .map(|i| i.title.clone())
                    .unwrap_or_else(|| "this study".into());
                (r.window.clone(), title)
            };
            let alert = adw::AlertDialog::builder()
                .heading("Delete study?")
                .body(format!(
                    "\"{title}\" will be permanently removed from Studies. Played games in your Games library are never affected."
                ))
                .build();
            alert.add_response("cancel", "Cancel");
            alert.add_response("delete", "Delete");
            alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            alert.set_default_response(Some("cancel"));
            alert.set_close_response("cancel");
            let rt_cb = Rc::clone(rt);
            alert.connect_response(None, move |_, resp| {
                if resp == "delete" {
                    let db = rt_cb.borrow().paths.database.clone();
                    match store::delete_study(&db, id) {
                        Ok(_) => {
                            let mut r = rt_cb.borrow_mut();
                            if r.study.study_source.as_ref().is_some_and(|s| s.id == id) {
                                r.study.study_source = None;
                                r.pending_game_save_at = None;
                                if let Some(ref sv) = r.study_view {
                                    sv.sync_context_bar(&r.study);
                                }
                            }
                            if let Some(gid) = r.study.game_id {
                                r.study.linked_study = r.lookup_linked_study(gid);
                                if let Some(ref sv) = r.study_view {
                                    sv.sync_context_bar(&r.study);
                                }
                            }
                            r.refresh_studies();
                            r.show_toast(&format!("Deleted study \"{title}\"."));
                        }
                        Err(err) => rt_cb
                            .borrow()
                            .show_toast(&format!("Could not delete study: {err}")),
                    }
                }
            });
            alert.present(Some(&parent));
        }
        StudiesAction::SetFilter(filter) => {
            let mut r = rt.borrow_mut();
            r.studies.filter = filter;
            r.sync_studies();
        }
        StudiesAction::SetSearch(query) => {
            let mut r = rt.borrow_mut();
            r.studies.search = query;
            r.sync_studies();
        }
        StudiesAction::ClearFilters => {
            let mut r = rt.borrow_mut();
            r.studies.filter = chess_state::studies::StudiesFilter::All;
            r.studies.search.clear();
            r.sync_studies();
        }
    }
}

fn prompt_rename_study(rt: &Rc<RefCell<AppRuntime>>, study_id: i64, current_title: &str) {
    let parent = rt.borrow().window.clone();
    if parent.visible_dialog().is_some() {
        return;
    }
    let dialog = adw::Dialog::builder()
        .title("Rename Study")
        .content_width(440)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(16)
        .build();
    let entry = gtk::Entry::builder()
        .text(current_title)
        .placeholder_text("Study title")
        .build();
    let err_lbl = gtk::Label::builder()
        .xalign(0.0)
        .visible(false)
        .css_classes(["caption", "error"])
        .build();
    let save_btn = gtk::Button::builder()
        .label("Save title")
        .halign(gtk::Align::End)
        .css_classes(["suggested-action"])
        .build();
    box_.append(&entry);
    box_.append(&err_lbl);
    box_.append(&save_btn);
    toolbar.set_content(Some(&box_));
    dialog.set_child(Some(&toolbar));

    let submit = {
        let rt = Rc::clone(rt);
        let entry = entry.clone();
        let err_lbl = err_lbl.clone();
        let dialog = dialog.clone();
        move || {
            let next_title = entry.text().trim().to_string();
            let res = {
                let mut r = rt.borrow_mut();
                let db = r.paths.database.clone();
                match store::rename_study(&db, study_id, &next_title, true) {
                    Ok(_) => {
                        if let Some(ref mut src) = r.study.study_source
                            && src.id == study_id
                        {
                            src.title = next_title.clone();
                            src.is_draft = false;
                            if let Some(ref sv) = r.study_view {
                                sv.sync_context_bar(&r.study);
                            }
                        }
                        if let Some((sid, ref mut title)) = r.study.linked_study
                            && sid == study_id
                        {
                            *title = next_title.clone();
                            if let Some(ref sv) = r.study_view {
                                sv.sync_context_bar(&r.study);
                            }
                        }
                        r.refresh_studies();
                        r.show_toast(&format!("Saved study \"{next_title}\"."));
                        Ok(())
                    }
                    Err(msg) => Err(msg),
                }
            };
            match res {
                Ok(()) => {
                    dialog.close();
                }
                Err(msg) => {
                    err_lbl.set_label(&msg);
                    err_lbl.set_visible(true);
                }
            }
        }
    };
    {
        let s = submit.clone();
        save_btn.connect_clicked(move |_| s());
    }
    entry.connect_activate(move |_| submit());
    dialog.present(Some(&parent));
    entry.grab_focus();
    entry.select_region(0, -1);
}

fn review_matches_game(game: &chess::Game, review: &Json) -> bool {
    let Some(moves) = review["moves"].as_array() else {
        return false;
    };
    !moves.is_empty()
        && moves.iter().all(|m| {
            let Some(child) = m["child"].as_u64().map(|n| n as usize) else {
                return false;
            };
            let Some(played) = m["played"].as_str() else {
                return false;
            };
            game.nodes.get(child).is_some_and(|n| n.san == played)
        })
}

fn open_masters_dialog(rt: &Rc<RefCell<AppRuntime>>) {
    let (parent, current_count, busy) = {
        let r = rt.borrow();
        let count = store::collections(&r.paths.database)
            .ok()
            .and_then(|cols| {
                cols.into_iter()
                    .find(|(n, _)| n == lichess::MASTERS_COLLECTION)
                    .map(|(_, c)| c)
            })
            .unwrap_or(0);
        (r.window.clone(), count, r.job.is_active())
    };
    if parent.visible_dialog().is_some() {
        return;
    }

    let dialog = adw::Dialog::builder()
        .title("Pull Lichess Masters")
        .content_width(560)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(16)
        .build();

    let intro = gtk::Label::builder()
        .label(
            "Download FIDE-rated over-the-board master games from Lichess Broadcasts into a separate \"Lichess Masters\" database. Already-completed months and duplicate games are skipped automatically, and the searchable index is built when the download finishes.",
        )
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(["dim-label"])
        .build();
    content.append(&intro);

    let group = adw::PreferencesGroup::new();

    const CAP_OPTS: &[(&str, usize)] = &[
        ("1,000 more games", 1_000),
        ("3,000 more games", 3_000),
        ("5,000 more games", 5_000),
        ("10,000 more games", 10_000),
    ];
    let cap_labels: Vec<&str> = CAP_OPTS.iter().map(|(l, _)| *l).collect();
    let cap_row = adw::ComboRow::builder()
        .title("New games to add")
        .subtitle("Continues through older monthly archives until reached")
        .model(&gtk::StringList::new(&cap_labels))
        .selected(1)
        .build();
    group.add(&cap_row);

    const ELO_OPTS: &[(&str, i64)] = &[
        ("2200+ FIDE (Master / IM / GM)", 2200),
        ("2400+ FIDE (IM / GM)", 2400),
        ("2500+ FIDE (Grandmaster)", 2500),
    ];
    let elo_labels: Vec<&str> = ELO_OPTS.iter().map(|(l, _)| *l).collect();
    let elo_row = adw::ComboRow::builder()
        .title("Minimum rating")
        .subtitle("Both players must meet this rating")
        .model(&gtk::StringList::new(&elo_labels))
        .selected(0)
        .build();
    group.add(&elo_row);

    let speed_row = adw::ActionRow::builder()
        .title("Time controls")
        .subtitle("Select one or more speeds")
        .build();
    let speed_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .valign(gtk::Align::Center)
        .css_classes(["linked", "chess-tab-strip"])
        .build();
    let make_speed_btn = |label: &str, active: bool| {
        let btn = gtk::ToggleButton::builder()
            .label(label)
            .active(active)
            .can_focus(false)
            .build();
        speed_box.append(&btn);
        btn
    };
    let tc_classical = make_speed_btn("Classical", true);
    let tc_rapid = make_speed_btn("Rapid", true);
    let tc_blitz = make_speed_btn("Blitz", false);
    let tc_bullet = make_speed_btn("Bullet", false);
    speed_row.add_suffix(&speed_box);
    group.add(&speed_row);

    content.append(&group);

    if current_count > 0 {
        content.append(
            &gtk::Label::builder()
                .label(format!(
                    "Currently stored in Lichess Masters: {current_count} games."
                ))
                .xalign(0.0)
                .css_classes(["caption", "dim-label", "tabular-nums"])
                .build(),
        );
    }

    let footer = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .margin_top(4)
        .build();
    if current_count > 0 {
        let reset_btn = gtk::Button::builder()
            .label("Reset Masters DB")
            .sensitive(!busy)
            .tooltip_text("Delete all Lichess Masters games and clear download history")
            .css_classes(["destructive-action"])
            .build();
        {
            let rt = Rc::clone(rt);
            let dlg = dialog.clone();
            let parent_win = parent.clone();
            reset_btn.connect_clicked(move |_| {
                dlg.close();
                let alert = adw::AlertDialog::builder()
                    .heading("Reset Lichess Masters database?")
                    .body(format!(
                        "All {current_count} master games and download history will be removed so you can re-import with new filters. Your Chess.com games, Studies, and Repertoire are never affected."
                    ))
                    .build();
                alert.add_response("cancel", "Cancel");
                alert.add_response("reset", "Reset");
                alert.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
                alert.set_default_response(Some("cancel"));
                alert.set_close_response("cancel");
                let rt_cb = Rc::clone(&rt);
                alert.connect_response(None, move |_, resp| {
                    if resp == "reset" {
                        rt_cb.borrow_mut().start_masters_reset();
                    }
                });
                alert.present(Some(&parent_win));
            });
        }
        footer.append(&reset_btn);
    }
    footer.append(&gtk::Box::builder().hexpand(true).build());
    let cancel_btn = gtk::Button::builder().label("Cancel").build();
    {
        let dlg = dialog.clone();
        cancel_btn.connect_clicked(move |_| {
            dlg.close();
        });
    }
    let start_btn = gtk::Button::builder()
        .label("Download & index")
        .sensitive(!busy)
        .css_classes(["suggested-action"])
        .build();
    {
        let start_ref = start_btn.clone();
        let c1 = tc_classical.clone();
        let c2 = tc_rapid.clone();
        let c3 = tc_blitz.clone();
        let c4 = tc_bullet.clone();
        let update_sens = move || {
            let any = c1.is_active() || c2.is_active() || c3.is_active() || c4.is_active();
            start_ref.set_sensitive(!busy && any);
        };
        for b in [&tc_classical, &tc_rapid, &tc_blitz, &tc_bullet] {
            let u = update_sens.clone();
            b.connect_toggled(move |_| u());
        }
    }
    {
        let rt = Rc::clone(rt);
        let dlg = dialog.clone();
        let elo_row = elo_row.clone();
        let cap_row = cap_row.clone();
        let c1 = tc_classical.clone();
        let c2 = tc_rapid.clone();
        let c3 = tc_blitz.clone();
        let c4 = tc_bullet.clone();
        start_btn.connect_clicked(move |_| {
            let min_elo = ELO_OPTS
                .get(elo_row.selected() as usize)
                .map(|(_, v)| *v)
                .unwrap_or(2200);
            let max_new = CAP_OPTS
                .get(cap_row.selected() as usize)
                .map(|(_, v)| *v)
                .unwrap_or(3_000);
            let mut speeds = Vec::new();
            if c1.is_active() {
                speeds.push("classical".to_string());
            }
            if c2.is_active() {
                speeds.push("rapid".to_string());
            }
            if c3.is_active() {
                speeds.push("blitz".to_string());
            }
            if c4.is_active() {
                speeds.push("bullet".to_string());
            }
            dlg.close();
            rt.borrow_mut().start_masters_pull(min_elo, speeds, max_new);
        });
    }
    footer.append(&cancel_btn);
    footer.append(&start_btn);
    content.append(&footer);

    toolbar.set_content(Some(&content));
    dialog.set_child(Some(&toolbar));
    dialog.present(Some(&parent));
}

fn open_puzzle_pack_dialog(rt: &Rc<RefCell<AppRuntime>>) {
    let (parent, busy, pack, profile) = {
        let r = rt.borrow();
        (
            r.window.clone(),
            r.job.is_active(),
            r.train.puzzle_pack.clone(),
            r.train.puzzle_profile.clone(),
        )
    };
    let dialog = adw::Dialog::builder()
        .title("Offline Lichess Puzzle Pack")
        .content_width(580)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(18)
        .margin_end(18)
        .margin_top(14)
        .margin_bottom(18)
        .build();

    content.append(
        &gtk::Label::builder()
            .label("Stream curated puzzles from Lichess's open CC0 puzzle database into local storage for instant offline rating-range and multi-theme filtering. Already-stored puzzles are skipped automatically so you can add more anytime.")
            .xalign(0.0)
            .wrap(true)
            .css_classes(["body", "dim-label"])
            .build(),
    );

    let group = adw::PreferencesGroup::new();

    const COUNT_OPTS: &[(&str, usize)] = &[
        ("5,000 puzzles", 5_000),
        ("15,000 puzzles", 15_000),
        ("50,000 puzzles", 50_000),
        ("100,000 puzzles", 100_000),
    ];
    let count_labels: Vec<&str> = COUNT_OPTS.iter().map(|(l, _)| *l).collect();
    let count_row = adw::ComboRow::builder()
        .title("Puzzles to download")
        .subtitle("Streams directly without downloading the full 300 MB archive")
        .model(&gtk::StringList::new(&count_labels))
        .selected(1)
        .build();
    group.add(&count_row);

    const BAND_OPTS: &[(&str, i64, i64)] = &[
        ("All (600–3000)", 600, 3000),
        ("Beginner (600–1300)", 600, 1300),
        ("Club (1200–1900)", 1200, 1900),
        ("Strong (1700–2400)", 1700, 2400),
        ("Master (2200+)", 2200, 3000),
    ];
    let band_labels: Vec<&str> = BAND_OPTS.iter().map(|(l, _, _)| *l).collect();
    let band_row = adw::ComboRow::builder()
        .title("Rating band")
        .subtitle("Target difficulty range for downloaded puzzles")
        .model(&gtk::StringList::new(&band_labels))
        .selected(0)
        .build();
    group.add(&band_row);

    const POP_OPTS: &[(&str, i64)] = &[("85+ (Curated)", 85), ("70+ (Broader)", 70), ("Any", -100)];
    let pop_labels: Vec<&str> = POP_OPTS.iter().map(|(l, _)| *l).collect();
    let pop_row = adw::ComboRow::builder()
        .title("Minimum quality")
        .subtitle("Filters out low-popularity puzzles")
        .model(&gtk::StringList::new(&pop_labels))
        .selected(0)
        .build();
    group.add(&pop_row);

    content.append(&group);

    let summary_text = if pack.total > 0 {
        let range = match (pack.min_rating, pack.max_rating) {
            (Some(lo), Some(hi)) => format!(" (rating {lo}–{hi})"),
            _ => String::new(),
        };
        format!(
            "Stored offline: {} puzzles{range} · Local rating: {} ({} solved).",
            pack.total,
            profile.rounded_rating(),
            profile.solved
        )
    } else {
        format!(
            "No offline puzzles downloaded yet · Local rating: {} ({} solved).",
            profile.rounded_rating(),
            profile.solved
        )
    };
    content.append(
        &gtk::Label::builder()
            .label(summary_text)
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build(),
    );

    let footer = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .margin_top(4)
        .build();

    if pack.total > 0 {
        let reset_pack_btn = gtk::Button::builder()
            .label("Reset Pack")
            .sensitive(!busy)
            .tooltip_text("Delete downloaded offline puzzles (keeps your rating & streak)")
            .css_classes(["destructive-action"])
            .build();
        {
            let rt = Rc::clone(rt);
            let dlg = dialog.clone();
            let parent_win = parent.clone();
            let total = pack.total;
            reset_pack_btn.connect_clicked(move |_| {
                dlg.close();
                let alert = adw::AlertDialog::builder()
                    .heading("Clear offline Lichess puzzles?")
                    .body(format!(
                        "All {total} downloaded offline puzzles will be removed. Your local puzzle rating and streak will be preserved."
                    ))
                    .build();
                alert.add_response("cancel", "Cancel");
                alert.add_response("clear", "Clear pack");
                alert.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
                alert.set_default_response(Some("cancel"));
                alert.set_close_response("cancel");
                let rt_cb = Rc::clone(&rt);
                alert.connect_response(None, move |_, resp| {
                    if resp == "clear" {
                        rt_cb.borrow_mut().start_puzzle_pack_reset();
                    }
                });
                alert.present(Some(&parent_win));
            });
        }
        footer.append(&reset_pack_btn);
    }

    if profile.total_attempts() > 0 {
        let reset_rating_btn = gtk::Button::builder()
            .label("Reset Rating")
            .tooltip_text("Reset local puzzle rating to 1500 and clear streak/history")
            .css_classes(["flat"])
            .build();
        {
            let rt = Rc::clone(rt);
            let dlg = dialog.clone();
            let parent_win = parent.clone();
            reset_rating_btn.connect_clicked(move |_| {
                dlg.close();
                let alert = adw::AlertDialog::builder()
                    .heading("Reset puzzle rating & streak?")
                    .body("Your local puzzle rating will reset to 1500 and your streak and attempt history will be cleared. Downloaded puzzles are kept.")
                    .build();
                alert.add_response("cancel", "Cancel");
                alert.add_response("reset", "Reset");
                alert.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
                alert.set_default_response(Some("cancel"));
                alert.set_close_response("cancel");
                let rt_cb = Rc::clone(&rt);
                alert.connect_response(None, move |_, resp| {
                    if resp == "reset" {
                        let mut r = rt_cb.borrow_mut();
                        match puzzles::reset_profile(&r.paths.database) {
                            Ok(prof) => {
                                r.train.puzzle_profile = prof;
                                r.train.puzzle_pack =
                                    puzzles::pack_stats(&r.paths.database).unwrap_or_default();
                                r.sync_train();
                                r.show_toast("Puzzle rating reset to 1500.");
                            }
                            Err(e) => r.show_toast(&format!("Could not reset rating: {e}")),
                        }
                    }
                });
                alert.present(Some(&parent_win));
            });
        }
        footer.append(&reset_rating_btn);
    }

    footer.append(&gtk::Box::builder().hexpand(true).build());
    let cancel_btn = gtk::Button::builder().label("Cancel").build();
    {
        let dlg = dialog.clone();
        cancel_btn.connect_clicked(move |_| {
            dlg.close();
        });
    }
    let start_btn = gtk::Button::builder()
        .label("Download Pack")
        .sensitive(!busy)
        .css_classes(["suggested-action"])
        .build();
    {
        let rt = Rc::clone(rt);
        let dlg = dialog.clone();
        let count_row = count_row.clone();
        let band_row = band_row.clone();
        let pop_row = pop_row.clone();
        start_btn.connect_clicked(move |_| {
            let max_new = COUNT_OPTS
                .get(count_row.selected() as usize)
                .map(|(_, v)| *v)
                .unwrap_or(15_000);
            let (min_r, max_r) = BAND_OPTS
                .get(band_row.selected() as usize)
                .map(|(_, lo, hi)| (*lo, *hi))
                .unwrap_or((600, 3000));
            let min_pop = POP_OPTS
                .get(pop_row.selected() as usize)
                .map(|(_, v)| *v)
                .unwrap_or(85);
            dlg.close();
            rt.borrow_mut()
                .start_puzzle_pack_pull(min_r, max_r, min_pop, max_new);
        });
    }
    footer.append(&cancel_btn);
    footer.append(&start_btn);
    content.append(&footer);

    toolbar.set_content(Some(&content));
    dialog.set_child(Some(&toolbar));
    dialog.present(Some(&parent));
}
