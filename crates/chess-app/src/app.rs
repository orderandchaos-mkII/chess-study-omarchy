//! Root `AdwApplicationWindow`, slim 4-hub header bar, responsive Hyprland
//! breakpoints, `Ctrl+K` command palette, dismissible job banner, global
//! keyboard shortcuts, and main-thread async event pump.

use crate::{
    assets::AssetCache,
    theme::ThemeController,
    views::{
        games::{
            AccountDialogAction, GamesAction, GamesSyncFlags, GamesView, show_accounts_dialog,
        },
        settings, stubs,
        study::{StudyAction, StudyView, SyncFlags},
    },
    widgets::palette,
};
use adw::prelude::*;
use chess_core::{
    chess, chesscom,
    engine::{EngineRequest, EngineSession},
    insights::{self, Insights},
    personal_analysis, scouting,
    store::{self, Filters, SearchResult},
};
use chess_state::{
    BackLink, DatabaseJob, EngineWorkerState, ExplorerScope, GenCounter, Hub, StudyTab,
    board::Orientation,
    config::{AppConfig, AppPaths},
    eval::EvalScore,
    games::{
        GAMES_PAGE_SIZE, GamesState, GamesTab, MAX_BATCH_SELECT, ScoutListItem, parse_accounts,
        parse_scout_list,
    },
    palette::CommandId,
    study::StudyState,
    worker::{EngineEvent, EngineService},
};
use gtk4::{self as gtk, gdk, gio, glib};
use libadwaita as adw;
use serde_json::Value as Json;
use std::{
    cell::{Cell, RefCell},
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
}

struct AppRuntime {
    paths: AppPaths,
    config: Rc<RefCell<AppConfig>>,
    theme: Option<ThemeController>,
    study: StudyState,
    games: GamesState,
    games_loaded: bool,
    job: DatabaseJob,
    job_gen: GenCounter,
    job_cancel: Option<Arc<AtomicBool>>,
    record_gen: GenCounter,
    explorer_cancel: Arc<AtomicBool>,
    games_list_cancel: Arc<AtomicBool>,
    engine_svc: Option<EngineService>,
    tx: Sender<AppEvent>,
    pending_rail_at: Option<Instant>,
    pending_explorer_at: Option<Instant>,
    pending_games_search_at: Option<Instant>,
    pending_config_save_at: Option<Instant>,

    // UI handles
    window: adw::ApplicationWindow,
    toast_overlay: adw::ToastOverlay,
    view_stack: adw::ViewStack,
    engine_pill: gtk::Button,
    banner_box: gtk::Box,
    banner_label: gtk::Label,
    study_view: Option<Rc<StudyView>>,
    games_view: Option<Rc<GamesView>>,
}

impl AppRuntime {
    fn show_toast(&self, msg: &str) {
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

    fn shutdown(&mut self) {
        if self.pending_config_save_at.is_some() {
            self.save_config_now();
        }
        self.pending_rail_at = None;
        self.pending_explorer_at = None;
        self.pending_games_search_at = None;
        self.explorer_cancel.store(true, Ordering::Relaxed);
        self.games_list_cancel.store(true, Ordering::Relaxed);
        if let Some(flag) = self.job_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.job_gen.bump();
        if let Some(ref svc) = self.engine_svc {
            svc.cancel_all();
        }
        // Break Rc cycles (rt -> views -> on_action -> rt) and join worker threads cleanly.
        self.study_view = None;
        self.games_view = None;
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

    fn sync_games(&self, flags: GamesSyncFlags) {
        self.refresh_banner();
        if let (Some(view), Some(theme)) = (&self.games_view, &self.theme) {
            view.sync(
                &self.games,
                theme.palette(),
                self.effective_engine().is_some(),
                self.job.is_active(),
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
                self.study
                    .load_game(Some(game_id), col, game, node, saved_review, back_link);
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

        if self.study.active_tab == StudyTab::Explorer && self.study.explorer_db.is_some() {
            // Debounce rapid arrow-key navigation instead of spawning a thread per keystroke.
            self.pending_explorer_at = Some(Instant::now() + Duration::from_millis(120));
        }

        if allow_engine_reply && self.study.is_engine_turn_to_play() {
            self.trigger_play_reply();
        }

        self.sync_study(SyncFlags {
            rebuild_moves,
            explorer: false,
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
                        if self.study.play_uci(&res.best_move).is_ok() {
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
                    self.refresh_banner();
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
        }
    }
}

pub fn build_window(gtk_app: &adw::Application, paths: AppPaths, startup_warning: Option<String>) {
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

    let view_stack = adw::ViewStack::new();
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

    let rt = Rc::new(RefCell::new(AppRuntime {
        paths,
        config: Rc::clone(&config),
        theme: Some(theme),
        study,
        games: GamesState::default(),
        games_loaded: false,
        job: DatabaseJob::Idle,
        job_gen: GenCounter::default(),
        job_cancel: None,
        record_gen: GenCounter::default(),
        explorer_cancel: Arc::new(AtomicBool::new(false)),
        games_list_cancel: Arc::new(AtomicBool::new(false)),
        engine_svc: Some(engine_svc),
        tx,
        pending_rail_at: None,
        pending_explorer_at: None,
        pending_games_search_at: None,
        pending_config_save_at: None,
        window: window.clone(),
        toast_overlay,
        view_stack: view_stack.clone(),
        engine_pill: engine_pill.clone(),
        banner_box,
        banner_label,
        study_view: None,
        games_view: None,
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
            assets,
            move |action| handle_study_action(&rt_cb, action),
        ))
    };
    rt.borrow_mut().study_view = Some(Rc::clone(&study_view));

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

    view_stack.add_titled_with_icon(
        study_view.widget(),
        Some(Hub::Study.id()),
        Hub::Study.title(),
        Hub::Study.icon_name(),
    );
    view_stack.add_titled_with_icon(
        games_view.widget(),
        Some(Hub::Games.id()),
        Hub::Games.title(),
        Hub::Games.icon_name(),
    );
    // Lazily load the Games hub query the first time the user visits it.
    // Dispatched via idle callback so programmatic `rt.borrow().switch_hub(...)` never re-enters `rt`.
    {
        let rt_hub = Rc::clone(&rt);
        view_stack.connect_visible_child_name_notify(move |stack| {
            if stack.visible_child_name().as_deref() == Some(Hub::Games.id()) {
                let rt_idle = Rc::clone(&rt_hub);
                glib::idle_add_local_once(move || {
                    let Ok(mut r) = rt_idle.try_borrow_mut() else {
                        return;
                    };
                    if r.games_view.is_none() {
                        return;
                    }
                    if !r.games_loaded {
                        r.refresh_active_games_tab();
                    } else {
                        r.sync_games(GamesSyncFlags::CHROME_ONLY);
                    }
                });
            }
        });
    }
    view_stack.add_titled_with_icon(
        &stubs::build_train_stub(),
        Some(Hub::Train.id()),
        Hub::Train.title(),
        Hub::Train.icon_name(),
    );
    view_stack.add_titled_with_icon(
        &stubs::build_repertoire_stub(),
        Some(Hub::Repertoire.id()),
        Hub::Repertoire.title(),
        Hub::Repertoire.icon_name(),
    );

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
        let compact = Rc::clone(&is_compact_pane);
        let stacked = Rc::clone(&is_stacked);
        bp_wide.connect_apply(move |_| {
            compact.set(true);
            sv.set_layout_width(stacked.get(), true);
        });
        let sv = Rc::clone(&study_view);
        let compact = Rc::clone(&is_compact_pane);
        let stacked = Rc::clone(&is_stacked);
        bp_wide.connect_unapply(move |_| {
            compact.set(false);
            sv.set_layout_width(stacked.get(), false);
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
        let gv = Rc::clone(&games_view);
        let compact = Rc::clone(&is_compact_pane);
        let stacked = Rc::clone(&is_stacked);
        bp_narrow.connect_apply(move |_| {
            stacked.set(true);
            sv.set_layout_width(true, compact.get());
            gv.set_narrow(true);
        });
        let sv = Rc::clone(&study_view);
        let gv = Rc::clone(&games_view);
        let compact = Rc::clone(&is_compact_pane);
        let stacked = Rc::clone(&is_stacked);
        bp_narrow.connect_unapply(move |_| {
            stacked.set(false);
            sv.set_layout_width(false, compact.get());
            gv.set_narrow(false);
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

    // Global & Study keyboard shortcuts
    let key_ctrl = gtk::EventControllerKey::new();
    {
        let rt = Rc::clone(&rt);
        let win = window.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, mods| {
            // Do not stack duplicate modals or hijack keys while an AdwDialog is open.
            if win.visible_dialog().is_some() {
                return glib::Propagation::Proceed;
            }
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let other_mod = mods.intersects(
                gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK
                    | gdk::ModifierType::META_MASK,
            );
            if other_mod {
                return glib::Propagation::Proceed;
            }
            if ctrl {
                match key {
                    gdk::Key::k | gdk::Key::K => {
                        open_palette(&rt);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::comma => {
                        open_settings(&rt);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_1 => {
                        rt.borrow().switch_hub(Hub::Study);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_2 => {
                        rt.borrow().switch_hub(Hub::Games);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_3 => {
                        rt.borrow().switch_hub(Hub::Train);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_4 => {
                        rt.borrow().switch_hub(Hub::Repertoire);
                        return glib::Propagation::Stop;
                    }
                    _ => return glib::Propagation::Proceed,
                }
            }

            if is_typing_focus(&win) {
                if key == gdk::Key::Escape {
                    gtk::prelude::GtkWindowExt::set_focus(&win, gtk::Widget::NONE);
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }

            if key == gdk::Key::question {
                palette::show_shortcuts_dialog(&win);
                return glib::Propagation::Stop;
            }

            let hub = rt.borrow().current_hub();
            if hub == Hub::Games && key == gdk::Key::slash {
                if let Some(ref gv) = rt.borrow().games_view {
                    gv.focus_search();
                }
                return glib::Propagation::Stop;
            }
            if hub != Hub::Study {
                return glib::Propagation::Proceed;
            }

            let board_focused = rt
                .borrow()
                .study_view
                .as_ref()
                .is_some_and(|v| v.board_has_focus());

            match key {
                gdk::Key::Escape => {
                    let consumed = rt
                        .borrow()
                        .study_view
                        .as_ref()
                        .is_some_and(|v| v.escape_board_layer());
                    if consumed {
                        return glib::Propagation::Stop;
                    }
                }
                gdk::Key::f | gdk::Key::F => {
                    handle_study_action(&rt, StudyAction::FlipBoard);
                    return glib::Propagation::Stop;
                }
                gdk::Key::e | gdk::Key::E => {
                    let next = !rt.borrow().study.engine_enabled;
                    handle_study_action(&rt, StudyAction::EngineToggle(next));
                    return glib::Propagation::Stop;
                }
                gdk::Key::h | gdk::Key::H => {
                    handle_study_action(&rt, StudyAction::StepPrev);
                    return glib::Propagation::Stop;
                }
                gdk::Key::l | gdk::Key::L => {
                    handle_study_action(&rt, StudyAction::StepNext);
                    return glib::Propagation::Stop;
                }
                gdk::Key::Left if !board_focused => {
                    handle_study_action(&rt, StudyAction::StepPrev);
                    return glib::Propagation::Stop;
                }
                gdk::Key::Right if !board_focused => {
                    handle_study_action(&rt, StudyAction::StepNext);
                    return glib::Propagation::Stop;
                }
                gdk::Key::Home => {
                    handle_study_action(&rt, StudyAction::StepFirst);
                    return glib::Propagation::Stop;
                }
                gdk::Key::End => {
                    handle_study_action(&rt, StudyAction::StepLast);
                    return glib::Propagation::Stop;
                }
                gdk::Key::Up if !board_focused => {
                    let cycled = rt.borrow_mut().study.cycle_variation(-1);
                    if cycled {
                        rt.borrow_mut().on_position_changed(false, false);
                    } else {
                        handle_study_action(&rt, StudyAction::StepFirst);
                    }
                    return glib::Propagation::Stop;
                }
                gdk::Key::Down if !board_focused => {
                    let cycled = rt.borrow_mut().study.cycle_variation(1);
                    if cycled {
                        rt.borrow_mut().on_position_changed(false, false);
                    } else {
                        handle_study_action(&rt, StudyAction::StepLast);
                    }
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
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

    // Initial database list, gentle rail eval warmup, & UI render
    {
        let mut r = rt.borrow_mut();
        r.refresh_databases();
        if r.study.show_eval_bar && !r.study.engine_enabled && r.effective_engine().is_some() {
            r.pending_rail_at = Some(Instant::now() + Duration::from_millis(120));
        }
        r.sync_study(SyncFlags::ALL);
    }

    // Main-thread event pump (async worker messages, live Omarchy theme reload, debounces)
    {
        let rt = Rc::clone(&rt);
        let closed = Rc::clone(&closed);
        glib::timeout_add_local(Duration::from_millis(33), move || {
            if closed.get() {
                return glib::ControlFlow::Break;
            }
            let mut r = rt.borrow_mut();
            let theme_changed = r.theme.as_mut().is_some_and(ThemeController::poll_update);
            if theme_changed {
                r.sync_study(SyncFlags::THEME);
                r.sync_games(GamesSyncFlags::ALL);
            }
            let now = Instant::now();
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
            let mut drained = Vec::new();
            while let Ok(ev) = rx.try_recv() {
                drained.push(ev);
            }
            for ev in drained {
                r.handle_event(ev);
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
        &games_view,
    );
}

/// Supports Omarchy's `omarchy agent look app` offscreen screenshot protocol
/// when `OMARCHY_LOOK_SCREENSHOT` names an output PNG path.
fn maybe_schedule_look_screenshot(
    rt: &Rc<RefCell<AppRuntime>>,
    window: &adw::ApplicationWindow,
    switcher: &adw::ViewSwitcher,
    brand_label: &gtk::Label,
    study_view: &Rc<StudyView>,
    games_view: &Rc<GamesView>,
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
    games_view.disable_transitions_for_capture();
    games_view.set_narrow(w <= 760);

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
            "Ctrl+2" => rt.borrow().switch_hub(Hub::Games),
            "Ctrl+3" => rt.borrow().switch_hub(Hub::Train),
            "Ctrl+4" => rt.borrow().switch_hub(Hub::Repertoire),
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

fn is_typing_focus(window: &adw::ApplicationWindow) -> bool {
    let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else {
        return false;
    };
    focus.is::<gtk::Editable>() || focus.is::<gtk::TextView>()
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
                    let added_node = r.study.game.nodes.len() != prev_len;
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
        StudyAction::SaveLineToRepertoire => prompt_save_repertoire_line(rt),
        StudyAction::CommentChanged(text) => {
            let mut r = rt.borrow_mut();
            let was_empty = r.study.current_comment().trim().is_empty();
            let now_empty = text.trim().is_empty();
            r.study.set_current_comment(text);
            if was_empty != now_empty {
                r.sync_study(SyncFlags {
                    rebuild_moves: true,
                    ..SyncFlags::BOARD_ONLY
                });
            }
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
                    r.study
                        .load_game(Some(game_id), col, game, target_node, saved_review, None);
                    if r.study.active_tab == StudyTab::Explorer || r.study.review_summary.is_none()
                    {
                        r.study.active_tab = StudyTab::Moves;
                    }
                    r.on_position_changed(true, false);
                }
                Err(err) => r.show_toast(&format!("Could not load game: {err}")),
            }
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
                r.on_position_changed(true, false);
            }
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
            let target = rt.borrow_mut().study.back_link.take();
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
        CommandId::ToggleEngine => {
            let next = !rt_cb.borrow().study.engine_enabled;
            handle_study_action(&rt_cb, StudyAction::EngineToggle(next));
        }
        CommandId::ToggleEvalBar => handle_study_action(&rt_cb, StudyAction::ToggleEvalBar),
        CommandId::FlipBoard => handle_study_action(&rt_cb, StudyAction::FlipBoard),
        CommandId::NewBoard => {
            rt_cb.borrow().switch_hub(Hub::Study);
            handle_study_action(&rt_cb, StudyAction::NewBoard);
        }
        CommandId::SetFen => prompt_set_fen(&rt_cb),
        CommandId::CopyFen => handle_study_action(&rt_cb, StudyAction::CopyFen),
        CommandId::ImportPgn => prompt_import_pgn(&rt_cb),
        CommandId::ExportPgn => prompt_export_pgn(&rt_cb),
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
        GamesAction::SetSpeed(speed) => {
            let mut r = rt.borrow_mut();
            r.games.filters.time_category = speed;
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
        GamesAction::OpenAccountsDialog => open_accounts_dialog(rt),
        GamesAction::SyncActiveAccount { full } => {
            let aid = rt.borrow().games.active_account().map(|a| a.id);
            if let Some(id) = aid {
                rt.borrow_mut().start_chesscom_sync(id, full);
            } else {
                open_accounts_dialog(rt);
            }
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
                    r.show_toast("Created latest-40 scout snapshot.");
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
                Ok(_) => {
                    dialog_ref.close();
                    rt.borrow()
                        .show_toast(&format!("Saved repertoire chapter \"{title}\"."));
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
