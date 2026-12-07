//! Root `AdwApplicationWindow`, slim 4-hub header bar, responsive Hyprland
//! breakpoints, `Ctrl+K` command palette, dismissible job banner, global
//! keyboard shortcuts, and main-thread async event pump.

use crate::{
    assets::AssetCache,
    theme::ThemeController,
    views::{
        settings, stubs,
        study::{StudyAction, StudyView},
    },
    widgets::palette,
};
use adw::prelude::*;
use chess_core::{
    chess, chesscom,
    engine::EngineRequest,
    personal_analysis,
    store::{self, Filters, SearchResult},
};
use chess_state::{
    DatabaseJob, EngineWorkerState, ExplorerScope, Hub, StudyTab,
    config::{AppConfig, AppPaths},
    eval::EvalScore,
    palette::CommandId,
    study::StudyState,
    worker::{EngineEvent, EngineService},
};
use gtk4::{self as gtk, gdk, gio, glib};
use libadwaita as adw;
use serde_json::Value as Json;
use std::{
    cell::RefCell,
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
    ImportProgress {
        collection: String,
        read: u64,
        imported: u64,
    },
    ImportDone {
        collection: String,
        result: Result<u64, String>,
    },
    ReviewProgress {
        game_id: i64,
        done: usize,
        total: usize,
    },
    ReviewDone {
        game_id: i64,
        result: Result<Json, String>,
    },
}

struct AppRuntime {
    paths: AppPaths,
    config: Rc<RefCell<AppConfig>>,
    theme: ThemeController,
    study: StudyState,
    job: DatabaseJob,
    job_cancel: Option<Arc<AtomicBool>>,
    explorer_cancel: Arc<AtomicBool>,
    engine_svc: EngineService,
    tx: Sender<AppEvent>,
    pending_rail_at: Option<Instant>,

    // UI handles
    window: adw::ApplicationWindow,
    toast_overlay: adw::ToastOverlay,
    view_stack: adw::ViewStack,
    engine_pill: gtk::Button,
    banner_box: gtk::Box,
    banner_label: gtk::Label,
    study_view: Option<Rc<StudyView>>,
}

impl AppRuntime {
    fn show_toast(&self, msg: &str) {
        self.toast_overlay.add_toast(adw::Toast::new(msg));
    }

    fn save_config(&self) {
        let _ = self.config.borrow().save(&self.paths.config_file);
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

    fn sync_study(&self, rebuild_moves: bool) {
        self.refresh_engine_pill();
        self.refresh_banner();
        if let Some(ref view) = self.study_view {
            view.sync(
                &self.study,
                &self.config.borrow(),
                self.theme.palette(),
                rebuild_moves,
            );
        }
    }

    fn refresh_databases(&mut self) {
        let dbs = store::collections(&self.paths.database).unwrap_or_default();
        if self.study.explorer_db.is_none()
            || !dbs
                .iter()
                .any(|(n, _)| Some(n.as_str()) == self.study.explorer_db.as_deref())
        {
            let preferred = self.config.borrow().default_database.clone();
            self.study.explorer_db = preferred
                .filter(|p| dbs.iter().any(|(n, _)| n == p))
                .or_else(|| dbs.first().map(|(n, _)| n.clone()));
        }
        if let Some(ref view) = self.study_view {
            view.set_databases(&dbs, self.study.explorer_db.as_deref());
        }
    }

    fn on_position_changed(&mut self, rebuild_moves: bool) {
        // Cancel in-flight interactive engine work immediately (prevents stale outputs)
        self.engine_svc.cancel_analyze();
        self.engine_svc.cancel_rail();
        self.study.engine_gen.bump();
        self.study.eval_gen.bump();

        // Update personal record headline if this game belongs to a Chess.com account
        self.study.personal_record = self.study.game_id.and_then(|gid| {
            chesscom::position_record(&self.paths.database, gid, self.study.current_fen())
                .ok()
                .flatten()
                .and_then(|v| v["headline"].as_str().map(ToOwned::to_owned))
        });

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

        if self.study.active_tab == StudyTab::Explorer {
            self.trigger_explorer();
        }

        if self.study.is_engine_turn_to_play() {
            self.trigger_play_reply();
        }

        self.sync_study(rebuild_moves);
    }

    fn trigger_analyze(&mut self) {
        let Some(exe) = self.effective_engine() else {
            self.study.engine_state = EngineWorkerState::Unset;
            self.study.engine_enabled = false;
            return;
        };
        if self.study.board_state.legal_moves.is_empty() {
            self.study.engine_state = EngineWorkerState::Idle;
            return;
        }
        let generation = self.study.engine_gen.bump();
        let (initial_fen, moves) = self.study.uci_history();
        let nodes = self.config.borrow().engine_nodes;
        self.study.engine_state = EngineWorkerState::Analyzing { generation };
        self.engine_svc.submit_analyze(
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
        let generation = self.study.eval_gen.bump();
        let (initial_fen, moves) = self.study.uci_history();
        let turn = self.study.board_state.turn.clone();
        self.engine_svc.submit_rail(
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
        let Some(exe) = self.effective_engine() else {
            self.study.play_vs_engine = None;
            self.show_toast("Configure Stockfish in Preferences to play vs engine.");
            return;
        };
        let generation = self.study.play_gen.bump();
        let (initial_fen, moves) = self.study.uci_history();
        self.engine_svc.submit_play(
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
                    collection: col_prog.clone(),
                    read: p.read,
                    imported: p.imported,
                });
            })
            .map(|summary| summary.imported);
            let _ = tx.send(AppEvent::ImportDone {
                collection,
                result: res,
            });
        });
    }

    fn start_game_review(&mut self) {
        if self.job.is_active() {
            self.show_toast("Another background job is already running.");
            return;
        }
        let Some(game_id) = self.study.game_id else {
            self.show_toast("Open a saved database game first to run a review.");
            return;
        };
        let Some(exe) = self.effective_engine() else {
            self.show_toast("Stockfish not found — configure it in Preferences (Ctrl+,).");
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.job_cancel = Some(Arc::clone(&cancel));
        self.job = DatabaseJob::ReviewingGame {
            game_id,
            done: 0,
            total: 0,
        };
        self.refresh_banner();

        let db_path = self.paths.database.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let tx_prog = tx.clone();
            let res =
                personal_analysis::analyze_game(&db_path, game_id, &exe, &cancel, |done, total| {
                    let _ = tx_prog.send(AppEvent::ReviewProgress {
                        game_id,
                        done,
                        total,
                    });
                });
            let _ = tx.send(AppEvent::ReviewDone {
                game_id,
                result: res,
            });
        });
    }

    fn stop_active_job(&mut self) {
        if let Some(flag) = self.job_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.job = DatabaseJob::Idle;
        self.refresh_banner();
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
                self.sync_study(false);
            }
            AppEvent::Engine(EngineEvent::RailDone {
                generation,
                turn,
                result,
            }) => {
                if let Ok(res) = result {
                    let score = EvalScore::from_turn_score(res.score_cp, res.mate, &turn);
                    if self.study.apply_rail_eval(generation, score) {
                        self.sync_study(false);
                    }
                }
            }
            AppEvent::Engine(EngineEvent::PlayMoveDone { generation, result }) => {
                if !self.study.play_gen.is_current(generation)
                    || self.study.play_vs_engine.is_none()
                {
                    return;
                }
                match result {
                    Ok(res) => {
                        if self.study.play_uci(&res.best_move).is_ok() {
                            self.on_position_changed(true);
                        }
                    }
                    Err(msg) => {
                        self.study.play_vs_engine = None;
                        self.show_toast(&format!("Engine play stopped: {msg}"));
                        self.sync_study(false);
                    }
                }
            }
            AppEvent::ExplorerDone { generation, result } => {
                if self.study.apply_explorer_result(generation, result) {
                    self.sync_study(false);
                }
            }
            AppEvent::ImportProgress {
                collection,
                read,
                imported,
            } => {
                if matches!(self.job, DatabaseJob::ImportingPgn { .. }) {
                    self.job = DatabaseJob::ImportingPgn {
                        collection,
                        read,
                        imported,
                    };
                    self.refresh_banner();
                }
            }
            AppEvent::ImportDone { collection, result } => {
                self.job = DatabaseJob::Idle;
                self.job_cancel = None;
                self.refresh_banner();
                match result {
                    Ok(count) => {
                        self.study.explorer_db = Some(collection.clone());
                        self.config.borrow_mut().default_database = Some(collection.clone());
                        self.save_config();
                        self.refresh_databases();
                        self.show_toast(&format!("Imported {count} games into {collection}."));
                        if self.study.active_tab == StudyTab::Explorer {
                            self.trigger_explorer();
                        }
                        self.sync_study(false);
                    }
                    Err(err) => {
                        self.show_toast(&format!("Import finished with error: {err}"));
                    }
                }
            }
            AppEvent::ReviewProgress {
                game_id,
                done,
                total,
            } => {
                if matches!(self.job, DatabaseJob::ReviewingGame { .. }) {
                    self.job = DatabaseJob::ReviewingGame {
                        game_id,
                        done,
                        total,
                    };
                    self.refresh_banner();
                }
            }
            AppEvent::ReviewDone { game_id, result } => {
                self.job = DatabaseJob::Idle;
                self.job_cancel = None;
                self.refresh_banner();
                match result {
                    Ok(data) => {
                        let applied = self.study.apply_review(game_id, data);
                        if applied {
                            self.study.active_tab = StudyTab::Review;
                            self.sync_study(true);
                        }
                        self.show_toast("Game review complete.");
                    }
                    Err(err) => {
                        self.show_toast(&format!("Review error: {err}"));
                    }
                }
            }
        }
    }
}

pub fn build_window(gtk_app: &adw::Application, paths: AppPaths) {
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
        theme,
        study,
        job: DatabaseJob::Idle,
        job_cancel: None,
        explorer_cancel: Arc::new(AtomicBool::new(false)),
        engine_svc,
        tx,
        pending_rail_at: None,
        window: window.clone(),
        toast_overlay,
        view_stack: view_stack.clone(),
        engine_pill: engine_pill.clone(),
        banner_box,
        banner_label,
        study_view: None,
    }));

    // Study hub
    let study_view = {
        let rt_ref = rt.borrow();
        let rt_cb = Rc::clone(&rt);
        Rc::new(StudyView::new(
            &rt_ref.study,
            &config.borrow(),
            rt_ref.theme.palette(),
            assets,
            move |action| handle_study_action(&rt_cb, action),
        ))
    };
    rt.borrow_mut().study_view = Some(Rc::clone(&study_view));

    view_stack.add_titled_with_icon(
        study_view.widget(),
        Some(Hub::Study.id()),
        Hub::Study.title(),
        Hub::Study.icon_name(),
    );
    {
        let rt_imp = Rc::clone(&rt);
        let games_page = stubs::build_games_stub(move || prompt_import_pgn(&rt_imp));
        view_stack.add_titled_with_icon(
            &games_page,
            Some(Hub::Games.id()),
            Hub::Games.title(),
            Hub::Games.icon_name(),
        );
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

    // Responsive Hyprland tiling breakpoints (960px compact switcher, 760px stack vertically)
    let bp_medium = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        960.0,
        adw::LengthUnit::Px,
    ));
    {
        let sw = switcher.clone();
        bp_medium.connect_apply(move |_| sw.set_policy(adw::ViewSwitcherPolicy::Narrow));
        let sw = switcher.clone();
        bp_medium.connect_unapply(move |_| sw.set_policy(adw::ViewSwitcherPolicy::Wide));
    }
    window.add_breakpoint(bp_medium);

    let bp_narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        760.0,
        adw::LengthUnit::Px,
    ));
    {
        let sv = Rc::clone(&study_view);
        bp_narrow.connect_apply(move |_| sv.set_stacked(true));
        let sv = Rc::clone(&study_view);
        bp_narrow.connect_unapply(move |_| sv.set_stacked(false));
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
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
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
                    _ => {}
                }
            }

            if is_typing_focus(&win) {
                return glib::Propagation::Proceed;
            }

            if key == gdk::Key::question {
                palette::show_shortcuts_dialog(&win);
                return glib::Propagation::Stop;
            }

            let in_study = rt.borrow().current_hub() == Hub::Study;
            if !in_study {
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
                gdk::Key::f | gdk::Key::F if !ctrl => {
                    handle_study_action(&rt, StudyAction::FlipBoard);
                    return glib::Propagation::Stop;
                }
                gdk::Key::e | gdk::Key::E if !ctrl => {
                    let next = !rt.borrow().study.engine_enabled;
                    handle_study_action(&rt, StudyAction::EngineToggle(next));
                    return glib::Propagation::Stop;
                }
                gdk::Key::h => {
                    handle_study_action(&rt, StudyAction::StepPrev);
                    return glib::Propagation::Stop;
                }
                gdk::Key::l => {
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
                        rt.borrow_mut().on_position_changed(true);
                    } else {
                        handle_study_action(&rt, StudyAction::StepFirst);
                    }
                    return glib::Propagation::Stop;
                }
                gdk::Key::Down if !board_focused => {
                    let cycled = rt.borrow_mut().study.cycle_variation(1);
                    if cycled {
                        rt.borrow_mut().on_position_changed(true);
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

    // Drag-and-drop external `.pgn` files onto the window to import immediately
    let pgn_drop = gtk::DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
    {
        let rt = Rc::clone(&rt);
        pgn_drop.connect_drop(move |_, value, _, _| {
            let Ok(file) = value.get::<gio::File>() else {
                return false;
            };
            let Some(path) = file.path() else {
                return false;
            };
            let is_pgn = path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pgn"));
            if !is_pgn {
                rt.borrow()
                    .show_toast("Drop a .pgn file to import games into a database.");
                return false;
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

    // Cancel warm engine workers cleanly on close
    {
        let rt = Rc::clone(&rt);
        window.connect_close_request(move |_| {
            let mut r = rt.borrow_mut();
            r.engine_svc.cancel_all();
            if let Some(flag) = r.job_cancel.take() {
                flag.store(true, Ordering::Relaxed);
            }
            glib::Propagation::Proceed
        });
    }

    // Initial database list & UI render
    {
        let mut r = rt.borrow_mut();
        r.refresh_databases();
        r.sync_study(true);
    }

    // Main-thread event pump (async worker messages, live Omarchy theme reload, rail debounce)
    {
        let rt = Rc::clone(&rt);
        glib::timeout_add_local(Duration::from_millis(33), move || {
            let mut r = rt.borrow_mut();
            if r.theme.poll_update() {
                r.sync_study(false);
            }
            if let Some(deadline) = r.pending_rail_at
                && Instant::now() >= deadline
            {
                r.trigger_rail_now();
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
}

fn is_typing_focus(window: &adw::ApplicationWindow) -> bool {
    let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else {
        return false;
    };
    focus.is::<gtk::Editable>()
        || focus.is::<gtk::Text>()
        || focus.is::<gtk::Entry>()
        || focus.is::<gtk::SearchEntry>()
        || focus.is::<gtk::TextView>()
}

fn handle_study_action(rt: &Rc<RefCell<AppRuntime>>, action: StudyAction) {
    match action {
        StudyAction::PlayUci(uci) => {
            let mut r = rt.borrow_mut();
            match r.study.play_uci(&uci) {
                Ok(_) => r.on_position_changed(true),
                Err(err) => r.show_toast(&err),
            }
        }
        StudyAction::SelectNode(id) => {
            let mut r = rt.borrow_mut();
            if r.study.select_node(id) {
                r.on_position_changed(true);
            }
        }
        StudyAction::StepFirst => {
            let mut r = rt.borrow_mut();
            if r.study.step_first() {
                r.on_position_changed(true);
            }
        }
        StudyAction::StepPrev => {
            let mut r = rt.borrow_mut();
            if r.study.step_prev() {
                r.on_position_changed(true);
            }
        }
        StudyAction::StepNext => {
            let mut r = rt.borrow_mut();
            if r.study.step_next() {
                r.on_position_changed(true);
            }
        }
        StudyAction::StepLast => {
            let mut r = rt.borrow_mut();
            if r.study.step_last() {
                r.on_position_changed(true);
            }
        }
        StudyAction::FlipBoard => {
            let mut r = rt.borrow_mut();
            r.study.orientation = r.study.orientation.flip();
            r.sync_study(false);
        }
        StudyAction::ToggleEvalBar => {
            let mut r = rt.borrow_mut();
            let next = !r.study.show_eval_bar;
            r.study.show_eval_bar = next;
            r.config.borrow_mut().show_eval_bar = next;
            r.save_config();
            if next && !r.study.engine_enabled {
                r.pending_rail_at = Some(Instant::now() + Duration::from_millis(80));
            } else if !next {
                r.engine_svc.cancel_rail();
                r.pending_rail_at = None;
            }
            r.sync_study(false);
        }
        StudyAction::SwitchTab(tab) => {
            let mut r = rt.borrow_mut();
            r.study.active_tab = tab;
            if tab == StudyTab::Explorer {
                r.trigger_explorer();
            }
            r.sync_study(false);
        }
        StudyAction::NewBoard => {
            let mut r = rt.borrow_mut();
            r.study.new_board();
            r.on_position_changed(true);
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
            rt.borrow_mut().study.set_current_comment(text);
        }
        StudyAction::ExplorerSelectDb(name) => {
            let mut r = rt.borrow_mut();
            r.study.explorer_db = Some(name.clone());
            r.config.borrow_mut().default_database = Some(name);
            r.save_config();
            r.trigger_explorer();
            r.sync_study(false);
        }
        StudyAction::ExplorerSetScope(scope) => {
            let mut r = rt.borrow_mut();
            r.study.explorer_scope = scope;
            r.trigger_explorer();
            r.sync_study(false);
        }
        StudyAction::ExplorerToggleVariations(enabled) => {
            let mut r = rt.borrow_mut();
            r.study.explorer_variations = enabled;
            r.trigger_explorer();
            r.sync_study(false);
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
                    r.on_position_changed(true);
                }
                Err(err) => r.show_toast(&format!("Could not load game: {err}")),
            }
        }
        StudyAction::EngineToggle(enabled) => {
            let mut r = rt.borrow_mut();
            r.study.engine_enabled = enabled;
            if enabled {
                r.engine_svc.cancel_rail();
                r.pending_rail_at = None;
                r.trigger_analyze();
            } else {
                r.engine_svc.cancel_analyze();
                r.study.engine_gen.bump();
                if r.effective_engine().is_some() {
                    r.study.engine_state = EngineWorkerState::Idle;
                }
            }
            r.sync_study(false);
        }
        StudyAction::EngineSetMultiPv(n) => {
            let mut r = rt.borrow_mut();
            let clamped = n.clamp(1, 3);
            r.study.multipv = clamped;
            r.config.borrow_mut().engine_multipv = clamped;
            r.save_config();
            if r.study.engine_enabled {
                r.trigger_analyze();
            }
            r.sync_study(false);
        }
        StudyAction::EngineAppendPv(pv) => {
            let mut r = rt.borrow_mut();
            if let Ok(Some(_)) = r.study.append_pv(&pv, 6) {
                r.on_position_changed(true);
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
            r.sync_study(false);
        }
        StudyAction::PlayVsEngineStop => {
            let mut r = rt.borrow_mut();
            r.study.play_vs_engine = None;
            r.engine_svc.cancel_play();
            r.sync_study(false);
        }
        StudyAction::StartGameReview => {
            rt.borrow_mut().start_game_review();
        }
        StudyAction::BackClicked => {
            let target = rt.borrow_mut().study.back_link.take();
            if let Some(link) = target {
                rt.borrow().switch_hub(link.hub);
                rt.borrow().sync_study(false);
            }
        }
    }
}

fn open_palette(rt: &Rc<RefCell<AppRuntime>>) {
    let parent = rt.borrow().window.clone();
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
    let rt_change = Rc::clone(rt);
    let rt_imp = Rc::clone(rt);
    settings::show_preferences(
        &parent,
        &paths,
        config,
        move || {
            let mut r = rt_change.borrow_mut();
            let mode = r.config.borrow().theme_mode;
            r.theme.set_mode(mode);
            let has_engine = r.effective_engine().is_some();
            if !has_engine {
                r.study.engine_enabled = false;
                r.study.engine_state = EngineWorkerState::Unset;
                r.engine_svc.cancel_all();
            } else if matches!(r.study.engine_state, EngineWorkerState::Unset) {
                r.study.engine_state = EngineWorkerState::Idle;
            }
            r.save_config();
            r.sync_study(false);
        },
        move || prompt_import_pgn(&rt_imp),
    );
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
        .text(&current)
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
            let mut r = rt.borrow_mut();
            match r.study.set_fen(&text) {
                Ok(()) => {
                    r.on_position_changed(true);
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
        .text(&suggested_title)
        .placeholder_text("Chapter title")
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
    box_.append(&save_btn);
    toolbar.set_content(Some(&box_));
    dialog.set_child(Some(&toolbar));

    let rt = Rc::clone(rt);
    let dialog_ref = dialog.clone();
    save_btn.connect_clicked(move |_| {
        let title = title_entry.text().to_string();
        let side = if w_btn.is_active() { "white" } else { "black" };
        let db = rt.borrow().paths.database.clone();
        match store::save_chapter(&db, None, &title, side, &pgn) {
            Ok(_) => {
                rt.borrow()
                    .show_toast(&format!("Saved repertoire chapter \"{title}\"."));
                dialog_ref.close();
            }
            Err(err) => rt.borrow().show_toast(&err),
        }
    });
    dialog.present(Some(&parent));
    title_entry.grab_focus();
}
