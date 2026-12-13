//! **Train** hub (`Ctrl+3`): distraction-free practice workspace featuring
//! - **Gym** (2-card Tactics & Blunder Avoidance home, background latest-40
//!   tactics discovery, focus mode hiding eval bar until answered, unscored replays)
//! - **Guess the Move** (SQLite-persisted `master_sessions`, inline PipeWire/ALSA
//!   voice recorder with live RMS peak meter, optional `whisper-cli` transcript chip)
//! - **History** (past saved sessions with WAV playback, transcription & annotated PGN export)

use crate::{
    assets::AssetCache,
    widgets::board::{BoardRenderModel, BoardWidget},
};
use adw::prelude::*;
use chess_core::{chess, openings, puzzles};
use chess_state::{
    board::{BoardInteraction, Orientation, parse_uci_squares},
    config::AppConfig,
    games::ChesscomAccount,
    train::{
        MasterPhase, PickerOpeningFilter, PuzzleMode, PuzzlePhase, PuzzleSource, TrainState,
        TrainTab,
    },
};
use chess_theme::OmarchyPalette;
use gtk4::{self as gtk, cairo};
use libadwaita as adw;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

type GymBoardKey = (Option<i64>, String, usize, Option<usize>, String);
type PuzzleBoardKey = (Option<String>, usize, Option<usize>, String, usize, bool);

#[derive(Clone, Debug)]
pub enum TrainAction {
    SwitchTab(TrainTab),

    // Gym
    GymSelectAccount(i64),
    GymStart(String), // "tactics" | "avoidance"
    GymDiscoverTactics,
    GymRefreshPool,
    GymMove(String),
    GymReveal,
    GymRestart,
    GymRetry,
    GymReplay,
    GymNext,
    GymStepSolution(i32), // -1 prev, +1 next, 0 start
    GymOpenInStudy,
    GymExitToHome,
    OpenAccountsDialog,

    // Lichess Puzzles
    PuzzleSetSource(PuzzleSource),
    PuzzleSetMode(PuzzleMode),
    PuzzleSetRatingRange { min: i64, max: i64 },
    PuzzleToggleTheme { theme: String, active: bool },
    PuzzleClearThemes,
    PuzzleLoadNext,
    PuzzleLoadDaily,
    PuzzleMove(String),
    PuzzleHint,
    PuzzleReveal,
    PuzzleRetry,
    PuzzleReplay,
    PuzzleStepSolution(i32),
    PuzzleOpenInStudy,
    PuzzleOpenPackDialog,

    // Guess the Move
    PickerSelectDb(String),
    PickerSearchChanged(String),
    PickerSetOpening(Option<PickerOpeningFilter>),
    PickerTogglePosition(bool),
    PickerPositionMove(String),
    PickerPositionStep(i32),
    PickerPositionFlip,
    PickerPositionReset,
    PickerClearFilters,
    PickerSetSide(String),
    PickerSetStartMove(u32),
    PickerSetSeconds(u64),
    MasterStartGame { game_id: i64, node: usize },
    MasterStartRandom,
    MasterResumeSaved,
    MasterDiscardSaved,
    MasterGuessMove(String),
    MasterUndoGuess,
    MasterNoteChanged(String),
    MasterToggleDictate,
    MasterToggleRecord,
    MasterPlayPendingAudio,
    MasterDiscardPendingAudio,
    MasterTranscribePending,
    MasterReveal,
    MasterNextTurn,
    MasterFinishAndSave,
    MasterOpenInStudy,
    MasterAbandonActive,

    // History
    HistorySelect(String),
    HistoryPlayAudio(String),
    HistoryTranscribe { recording_id: String },
    HistoryExportPgn(String),
    HistoryDelete(String),
}

type ActionCallback = Rc<dyn Fn(TrainAction)>;

pub struct TrainView {
    root: gtk::Box,
    tab_buttons: [(TrainTab, gtk::ToggleButton); 4],
    tab_stack: gtk::Stack,

    // ── Gym ──
    gym_stack: gtk::Stack,
    gym_acct_row: gtk::Box,
    gym_acct_dropdown: gtk::DropDown,
    gym_acct_ids: Rc<RefCell<Vec<i64>>>,
    gym_acct_labels: RefCell<Vec<String>>,
    gym_cards_flow: gtk::FlowBox,
    gym_discovery_lbl: gtk::Label,
    gym_empty_box: gtk::Box,
    gym_focus_box: gtk::Box,
    gym_board: BoardWidget,
    gym_right_col: gtk::Box,
    gym_mode_lbl: gtk::Label,
    gym_title_lbl: gtk::Label,
    gym_prompt_lbl: gtk::Label,
    gym_verdict_box: gtk::Box,
    gym_verdict_title: gtk::Label,
    gym_verdict_body: gtk::Label,
    gym_verdict_cont: gtk::Label,
    gym_sol_row: gtk::Box,
    gym_sol_lbl: gtk::Label,
    gym_replay_btn: gtk::Button,
    gym_study_btn: gtk::Button,
    gym_next_btn: gtk::Button,
    gym_restart_btn: gtk::Button,
    gym_reveal_btn: gtk::Button,
    gym_retry_btn: gtk::Button,
    last_gym_key: RefCell<GymBoardKey>,

    // ── Lichess Puzzles ──
    puzzle_toolbar: gtk::Box,
    puzzle_src_live_btn: gtk::ToggleButton,
    puzzle_src_offline_btn: gtk::ToggleButton,
    puzzle_mode_adaptive_btn: gtk::ToggleButton,
    puzzle_mode_custom_btn: gtk::ToggleButton,
    puzzle_range_box: gtk::Box,
    puzzle_min_spin: gtk::SpinButton,
    puzzle_max_spin: gtk::SpinButton,
    puzzle_themes_btn: gtk::MenuButton,
    puzzle_theme_checks: Vec<(&'static str, gtk::CheckButton)>,
    puzzle_themes_clear_btn: gtk::Button,
    puzzle_refresh_btn: gtk::Button,
    puzzle_daily_btn: gtk::Button,
    puzzle_pack_btn: gtk::Button,
    puzzle_workspace: gtk::Box,
    puzzle_board: BoardWidget,
    puzzle_right_col: gtk::Box,
    puzzle_rating_val: gtk::Label,
    puzzle_delta_lbl: gtk::Label,
    puzzle_streak_val: gtk::Label,
    puzzle_solved_val: gtk::Label,
    puzzle_kicker_lbl: gtk::Label,
    puzzle_meta_lbl: gtk::Label,
    puzzle_prompt_lbl: gtk::Label,
    puzzle_verdict_box: gtk::Box,
    puzzle_verdict_title: gtk::Label,
    puzzle_verdict_body: gtk::Label,
    puzzle_verdict_line: gtk::Label,
    puzzle_themes_flow: gtk::FlowBox,
    puzzle_sol_row: gtk::Box,
    puzzle_sol_lbl: gtk::Label,
    puzzle_retry_btn: gtk::Button,
    puzzle_replay_btn: gtk::Button,
    puzzle_next_btn: gtk::Button,
    puzzle_hint_btn: gtk::Button,
    puzzle_reveal_btn: gtk::Button,
    puzzle_study_btn: gtk::Button,
    last_puzzle_key: RefCell<PuzzleBoardKey>,

    // ── Guess the Move ──
    master_stack: gtk::Stack,
    resume_card: gtk::Box,
    resume_sub_lbl: gtk::Label,
    setup_card: gtk::Box,
    picker_db_dropdown: gtk::DropDown,
    picker_db_names: Rc<RefCell<Vec<String>>>,
    picker_db_labels: RefCell<Vec<String>>,
    picker_search: gtk::SearchEntry,
    picker_winner_btn: gtk::ToggleButton,
    picker_white_btn: gtk::ToggleButton,
    picker_black_btn: gtk::ToggleButton,
    picker_start_move_box: gtk::Box,
    picker_from_pos_pill: gtk::Label,
    picker_move_spin: gtk::SpinButton,
    picker_sec_spin: gtk::SpinButton,
    picker_random_btn: gtk::Button,
    picker_pos_toggle: gtk::ToggleButton,
    picker_opening_btn: gtk::MenuButton,
    picker_chips_box: gtk::FlowBox,
    picker_body_box: gtk::Box,
    picker_pos_col: gtk::Box,
    picker_pos_opening_lbl: gtk::Label,
    picker_pos_line_lbl: gtk::Label,
    picker_board: BoardWidget,
    picker_pos_back_btn: gtk::Button,
    picker_pos_fwd_btn: gtk::Button,
    picker_pos_reset_btn: gtk::Button,
    last_picker_pos_key: RefCell<(usize, String, Orientation)>,
    picker_header_lbl: gtk::Label,
    picker_rows_box: gtk::Box,

    master_active_box: gtk::Box,
    master_board: BoardWidget,
    master_right_col: gtk::Box,
    master_header_lbl: gtk::Label,
    master_title_lbl: gtk::Label,
    master_timer_lbl: gtk::Label,
    master_status_lbl: gtk::Label,
    master_think_card: gtk::Box,
    master_think_countdown_lbl: gtk::Label,
    master_explain_box: gtk::Box,
    master_guess_lbl: gtk::Label,
    master_undo_btn: gtk::Button,
    master_note_view: gtk::TextView,
    master_note_placeholder: gtk::Label,
    master_note_dictate_btn: gtk::Button,
    master_note_clear_btn: gtk::Button,
    rec_btn: gtk::Button,
    rec_meter: gtk::DrawingArea,
    rec_meter_state: Rc<RefCell<(f32, bool, OmarchyPalette)>>,
    rec_time_lbl: gtk::Label,
    audio_chip_box: gtk::Box,
    audio_chip_lbl: gtk::Label,
    audio_transcript_lbl: gtk::Label,
    audio_transcribe_btn: gtk::Button,
    master_reveal_btn: gtk::Button,
    master_result_box: gtk::Box,
    master_result_title: gtk::Label,
    master_result_detail: gtk::Label,
    master_result_eval: gtk::Label,
    master_next_btn: gtk::Button,
    master_finish_btn: gtk::Button,
    last_master_key: RefCell<(Option<String>, usize, String, String)>,

    // ── History ──
    history_root: gtk::Box,
    history_sidebar: gtk::Box,
    history_list_box: gtk::Box,
    history_detail_box: gtk::Box,

    syncing_ui: Rc<Cell<bool>>,
    on_action: ActionCallback,
}

impl TrainView {
    pub fn new<F>(
        initial: &TrainState,
        config: &AppConfig,
        palette: &OmarchyPalette,
        assets: Rc<RefCell<AssetCache>>,
        on_action: F,
    ) -> Self
    where
        F: Fn(TrainAction) + 'static,
    {
        let on_action: ActionCallback = Rc::new(on_action);
        let syncing_ui = Rc::new(Cell::new(false));

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_start(16)
            .margin_end(16)
            .margin_top(10)
            .margin_bottom(12)
            .hexpand(true)
            .vexpand(true)
            .build();

        // Top sub-tab strip: Gym | Guess the Move | History
        let top_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .build();
        let tab_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let mk_tab = |tab: TrainTab| {
            let b = gtk::ToggleButton::builder()
                .label(tab.title())
                .can_focus(false)
                .build();
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            b.connect_toggled(move |btn| {
                if !g.get() && btn.is_active() {
                    cb(TrainAction::SwitchTab(tab));
                }
            });
            b
        };
        let t_gym = mk_tab(TrainTab::Gym);
        let t_puzzles = mk_tab(TrainTab::Puzzles);
        let t_guess = mk_tab(TrainTab::GuessMove);
        let t_hist = mk_tab(TrainTab::History);
        t_puzzles.set_group(Some(&t_gym));
        t_guess.set_group(Some(&t_gym));
        t_hist.set_group(Some(&t_gym));
        syncing_ui.set(true);
        match initial.active_tab {
            TrainTab::Gym => t_gym.set_active(true),
            TrainTab::Puzzles => t_puzzles.set_active(true),
            TrainTab::GuessMove => t_guess.set_active(true),
            TrainTab::History => t_hist.set_active(true),
        }
        syncing_ui.set(false);
        for b in [&t_gym, &t_puzzles, &t_guess, &t_hist] {
            tab_bar.append(b);
        }
        top_bar.append(&tab_bar);
        root.append(&top_bar);

        let tab_stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(120)
            .hhomogeneous(false)
            .vhomogeneous(false)
            .hexpand(true)
            .vexpand(true)
            .build();

        // ═════════════════════════════════════════════════════════════════════
        // TAB 1: GYM (Home 2-card grid + Active focus mode)
        // ═════════════════════════════════════════════════════════════════════
        let gym_stack = gtk::Stack::builder()
            .hhomogeneous(false)
            .vhomogeneous(false)
            .hexpand(true)
            .vexpand(true)
            .build();

        let gym_home = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(14)
            .margin_top(6)
            .build();

        let gym_acct_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        gym_acct_row.append(
            &gtk::Label::builder()
                .label("Training profile")
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        let gym_acct_ids = Rc::new(RefCell::new(Vec::<i64>::new()));
        let gym_acct_dropdown = gtk::DropDown::from_strings(&["No account"]);
        {
            let ids = Rc::clone(&gym_acct_ids);
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            gym_acct_dropdown.connect_selected_notify(move |dd| {
                if g.get() {
                    return;
                }
                if let Some(id) = ids.borrow().get(dd.selected() as usize).copied() {
                    let cb = Rc::clone(&cb);
                    gtk::glib::idle_add_local_once(move || cb(TrainAction::GymSelectAccount(id)));
                }
            });
        }
        let gym_refresh_btn = gtk::Button::builder()
            .label("Sync from reviews")
            .tooltip_text("Extract new exercises from locally reviewed Chess.com games")
            .build();
        {
            let cb = Rc::clone(&on_action);
            gym_refresh_btn.connect_clicked(move |_| cb(TrainAction::GymRefreshPool));
        }
        gym_acct_row.append(&gym_acct_dropdown);
        gym_acct_row.append(&gtk::Box::builder().hexpand(true).build());
        gym_acct_row.append(&gym_refresh_btn);
        gym_home.append(&gym_acct_row);

        let gym_discovery_lbl = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .visible(false)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        gym_home.append(&gym_discovery_lbl);

        let gym_empty_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .visible(false)
            .build();
        gym_home.append(&gym_empty_box);

        let gym_cards_flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(true)
            .min_children_per_line(1)
            .max_children_per_line(2)
            .row_spacing(14)
            .column_spacing(14)
            .build();
        gym_home.append(&gym_cards_flow);

        let gym_home_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&gym_home)
            .build();
        gym_stack.add_named(&gym_home_scroll, Some("home"));

        // Gym active focus mode
        let gym_focus_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(16)
            .hexpand(true)
            .vexpand(true)
            .build();
        let gym_board = BoardWidget::new(
            BoardRenderModel::with_defaults(
                chess::START_FEN.to_string(),
                "w".to_string(),
                false,
                Vec::new(),
                Orientation::White,
                BoardInteraction::default(),
                palette.clone(),
                config.board_preset,
                config.piece_set,
                config.wood_grain,
                config.coords,
                false,
            ),
            Rc::clone(&assets),
        );
        {
            let cb = Rc::clone(&on_action);
            gym_board.connect_move(move |uci| cb(TrainAction::GymMove(uci)));
        }
        gym_focus_box.append(gym_board.widget());

        let gym_right_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .width_request(370)
            .hexpand(false)
            .vexpand(true)
            .css_classes(["chess-surface"])
            .build();
        let gr = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_start(14)
            .margin_end(14)
            .margin_top(14)
            .margin_bottom(14)
            .vexpand(true)
            .build();
        let gym_mode_lbl = gtk::Label::builder()
            .label("TACTICS · White to move")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["chess-section-label"])
            .build();
        let gym_title_lbl = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(34)
            .css_classes(["caption", "dim-label"])
            .build();
        let gym_prompt_lbl = gtk::Label::builder()
            .label("Find the strongest continuation.")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(30)
            .css_classes(["title-4"])
            .build();

        let gym_verdict_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .css_classes(["chess-stat-card"])
            .visible(false)
            .build();
        let gym_verdict_title = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(32)
            .css_classes(["heading"])
            .build();
        let gym_verdict_body = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(36)
            .css_classes(["caption"])
            .build();
        let gym_verdict_cont = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(36)
            .visible(false)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        gym_verdict_box.append(&gym_verdict_title);
        gym_verdict_box.append(&gym_verdict_body);
        gym_verdict_box.append(&gym_verdict_cont);

        let gym_sol_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .visible(false)
            .build();
        let sol_prev = gtk::Button::builder()
            .icon_name("go-previous-symbolic")
            .tooltip_text("Previous solution ply")
            .build();
        let sol_next = gtk::Button::builder()
            .icon_name("go-next-symbolic")
            .tooltip_text("Next solution ply")
            .build();
        {
            let cb = Rc::clone(&on_action);
            sol_prev.connect_clicked(move |_| cb(TrainAction::GymStepSolution(-1)));
        }
        {
            let cb = Rc::clone(&on_action);
            sol_next.connect_clicked(move |_| cb(TrainAction::GymStepSolution(1)));
        }
        let gym_sol_lbl = gtk::Label::builder()
            .label("Step solution")
            .hexpand(true)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        let sol_grp = gtk::Box::builder().css_classes(["linked"]).build();
        sol_grp.append(&sol_prev);
        sol_grp.append(&sol_next);
        gym_sol_row.append(&gym_sol_lbl);
        gym_sol_row.append(&sol_grp);

        let post_btns = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let gym_replay_btn = gtk::Button::builder()
            .label("Replay")
            .tooltip_text("Unscored practice replay (excluded from stats)")
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            gym_replay_btn.connect_clicked(move |_| cb(TrainAction::GymReplay));
        }
        let gym_study_btn = gtk::Button::builder()
            .label("Open in Study")
            .tooltip_text("Inspect in Study (hidden moves stripped until revealed)")
            .build();
        {
            let cb = Rc::clone(&on_action);
            gym_study_btn.connect_clicked(move |_| cb(TrainAction::GymOpenInStudy));
        }
        let gym_next_btn = gtk::Button::builder()
            .label("Next position →")
            .css_classes(["suggested-action"])
            .hexpand(true)
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            gym_next_btn.connect_clicked(move |_| cb(TrainAction::GymNext));
        }
        let gym_restart_btn = gtk::Button::builder()
            .label("Restart line")
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            gym_restart_btn.connect_clicked(move |_| cb(TrainAction::GymRestart));
        }
        let gym_retry_btn = gtk::Button::builder()
            .label("Retry check")
            .css_classes(["suggested-action"])
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            gym_retry_btn.connect_clicked(move |_| cb(TrainAction::GymRetry));
        }
        post_btns.append(&gym_restart_btn);
        post_btns.append(&gym_retry_btn);
        post_btns.append(&gym_replay_btn);
        post_btns.append(&gym_next_btn);

        let util_btns = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .build();
        let gym_reveal_btn = gtk::Button::builder()
            .label("Reveal")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            gym_reveal_btn.connect_clicked(move |_| cb(TrainAction::GymReveal));
        }
        let gym_home_btn = gtk::Button::builder()
            .label("← Home")
            .tooltip_text("Back to Gym home")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            gym_home_btn.connect_clicked(move |_| cb(TrainAction::GymExitToHome));
        }
        util_btns.append(&gym_home_btn);
        util_btns.append(&gtk::Box::builder().hexpand(true).build());
        util_btns.append(&gym_reveal_btn);
        util_btns.append(&gym_study_btn);

        let gym_body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        gym_body.append(&gym_mode_lbl);
        gym_body.append(&gym_title_lbl);
        gym_body.append(&gym_prompt_lbl);
        gym_body.append(&gym_verdict_box);
        gym_body.append(&gym_sol_row);
        gym_body.append(&post_btns);
        let gym_body_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .vexpand(true)
            .child(&gym_body)
            .build();

        gr.append(&gym_body_scroll);
        gr.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        gr.append(&util_btns);
        gym_right_col.append(&gr);
        gym_focus_box.append(&gym_right_col);
        gym_stack.add_named(&gym_focus_box, Some("focus"));
        tab_stack.add_named(&gym_stack, Some(TrainTab::Gym.id()));

        // ═════════════════════════════════════════════════════════════════════
        // TAB 2: LICHESS PUZZLES (Live API + Offline Pack + Adaptive Rating)
        // ═════════════════════════════════════════════════════════════════════
        let puzzle_page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .hexpand(true)
            .vexpand(true)
            .build();

        let puzzle_toolbar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();

        let src_strip = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let puzzle_src_live_btn = gtk::ToggleButton::builder()
            .label("Live API")
            .tooltip_text("Fetch puzzles live from Lichess (no download needed)")
            .active(initial.puzzle_source == PuzzleSource::LiveApi)
            .can_focus(false)
            .build();
        let puzzle_src_offline_btn = gtk::ToggleButton::builder()
            .label("Offline")
            .tooltip_text("Use your downloaded local Lichess Puzzle Pack")
            .active(initial.puzzle_source == PuzzleSource::Offline)
            .can_focus(false)
            .build();
        puzzle_src_offline_btn.set_group(Some(&puzzle_src_live_btn));
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            puzzle_src_live_btn.connect_toggled(move |b| {
                if !g.get() && b.is_active() {
                    cb(TrainAction::PuzzleSetSource(PuzzleSource::LiveApi));
                }
            });
        }
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            puzzle_src_offline_btn.connect_toggled(move |b| {
                if !g.get() && b.is_active() {
                    cb(TrainAction::PuzzleSetSource(PuzzleSource::Offline));
                }
            });
        }
        src_strip.append(&puzzle_src_live_btn);
        src_strip.append(&puzzle_src_offline_btn);

        let mode_strip = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let puzzle_mode_adaptive_btn = gtk::ToggleButton::builder()
            .label("Adaptive")
            .tooltip_text("Rated mode: adapts puzzle difficulty to your local rating")
            .active(initial.puzzle_mode == PuzzleMode::Adaptive)
            .can_focus(false)
            .build();
        let puzzle_mode_custom_btn = gtk::ToggleButton::builder()
            .label("Custom")
            .tooltip_text("Practice mode: drill a custom rating band (unrated)")
            .active(initial.puzzle_mode == PuzzleMode::Custom)
            .can_focus(false)
            .build();
        puzzle_mode_custom_btn.set_group(Some(&puzzle_mode_adaptive_btn));
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            puzzle_mode_adaptive_btn.connect_toggled(move |b| {
                if !g.get() && b.is_active() {
                    cb(TrainAction::PuzzleSetMode(PuzzleMode::Adaptive));
                }
            });
        }
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            puzzle_mode_custom_btn.connect_toggled(move |b| {
                if !g.get() && b.is_active() {
                    cb(TrainAction::PuzzleSetMode(PuzzleMode::Custom));
                }
            });
        }
        mode_strip.append(&puzzle_mode_adaptive_btn);
        mode_strip.append(&puzzle_mode_custom_btn);

        let puzzle_range_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .visible(initial.puzzle_mode == PuzzleMode::Custom)
            .build();
        let puzzle_min_spin = gtk::SpinButton::with_range(600.0, 3000.0, 100.0);
        puzzle_min_spin.set_value(initial.puzzle_min_rating as f64);
        puzzle_min_spin.set_width_chars(4);
        puzzle_min_spin.set_tooltip_text(Some("Minimum puzzle rating"));
        let puzzle_max_spin = gtk::SpinButton::with_range(600.0, 3000.0, 100.0);
        puzzle_max_spin.set_value(initial.puzzle_max_rating as f64);
        puzzle_max_spin.set_width_chars(4);
        puzzle_max_spin.set_tooltip_text(Some("Maximum puzzle rating"));
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            let max_s = puzzle_max_spin.clone();
            puzzle_min_spin.connect_value_changed(move |s| {
                if g.get() {
                    return;
                }
                let lo = s.value().round() as i64;
                let hi = (max_s.value().round() as i64).max(lo);
                cb(TrainAction::PuzzleSetRatingRange { min: lo, max: hi });
            });
        }
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            let min_s = puzzle_min_spin.clone();
            puzzle_max_spin.connect_value_changed(move |s| {
                if g.get() {
                    return;
                }
                let hi = s.value().round() as i64;
                let lo = (min_s.value().round() as i64).min(hi);
                cb(TrainAction::PuzzleSetRatingRange { min: lo, max: hi });
            });
        }
        puzzle_range_box.append(&puzzle_min_spin);
        puzzle_range_box.append(
            &gtk::Label::builder()
                .label("–")
                .css_classes(["dim-label"])
                .build(),
        );
        puzzle_range_box.append(&puzzle_max_spin);

        // Multi-select Themes popover
        let themes_pop_outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(10)
            .margin_end(10)
            .margin_top(10)
            .margin_bottom(10)
            .width_request(210)
            .build();
        let themes_list_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .build();
        let mut puzzle_theme_checks: Vec<(&'static str, gtk::CheckButton)> = Vec::new();
        let mut last_group = "";
        for &(key, label, group) in puzzles::PUZZLE_THEMES {
            if group != last_group {
                if !last_group.is_empty() {
                    themes_list_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                }
                themes_list_box.append(
                    &gtk::Label::builder()
                        .label(group)
                        .xalign(0.0)
                        .margin_top(2)
                        .css_classes(["caption", "dim-label"])
                        .build(),
                );
                last_group = group;
            }
            let chk = gtk::CheckButton::builder()
                .label(label)
                .active(initial.has_puzzle_theme(key))
                .can_focus(false)
                .build();
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            chk.connect_toggled(move |c| {
                if g.get() {
                    return;
                }
                cb(TrainAction::PuzzleToggleTheme {
                    theme: key.to_string(),
                    active: c.is_active(),
                });
            });
            themes_list_box.append(&chk);
            puzzle_theme_checks.push((key, chk));
        }
        let themes_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .max_content_height(300)
            .propagate_natural_height(true)
            .child(&themes_list_box)
            .build();
        themes_pop_outer.append(&themes_scroll);
        themes_pop_outer.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let puzzle_themes_clear_btn = gtk::Button::builder()
            .label("All themes")
            .css_classes(["flat"])
            .halign(gtk::Align::Start)
            .sensitive(!initial.puzzle_themes.is_empty())
            .build();
        themes_pop_outer.append(&puzzle_themes_clear_btn);
        let themes_popover = gtk::Popover::builder().child(&themes_pop_outer).build();
        {
            let cb = Rc::clone(&on_action);
            let pop = themes_popover.clone();
            puzzle_themes_clear_btn.connect_clicked(move |_| {
                pop.popdown();
                cb(TrainAction::PuzzleClearThemes);
            });
        }
        let puzzle_themes_btn = gtk::MenuButton::builder()
            .label(initial.puzzle_themes_button_label())
            .popover(&themes_popover)
            .tooltip_text(initial.puzzle_themes_tooltip())
            .build();

        let puzzle_refresh_btn = gtk::Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text("Load a new puzzle matching current filters")
            .build();
        {
            let cb = Rc::clone(&on_action);
            puzzle_refresh_btn.connect_clicked(move |_| cb(TrainAction::PuzzleLoadNext));
        }
        let puzzle_daily_btn = gtk::Button::builder()
            .label("Daily Puzzle")
            .tooltip_text("Solve today's official Lichess Daily Puzzle")
            .build();
        {
            let cb = Rc::clone(&on_action);
            puzzle_daily_btn.connect_clicked(move |_| cb(TrainAction::PuzzleLoadDaily));
        }
        let puzzle_pack_btn = gtk::Button::builder()
            .label("Offline Pack")
            .tooltip_text(
                "Download Lichess CC0 puzzles locally for instant offline rating & theme filtering",
            )
            .build();
        {
            let cb = Rc::clone(&on_action);
            puzzle_pack_btn.connect_clicked(move |_| cb(TrainAction::PuzzleOpenPackDialog));
        }

        puzzle_toolbar.append(&src_strip);
        puzzle_toolbar.append(&mode_strip);
        puzzle_toolbar.append(&puzzle_range_box);
        puzzle_toolbar.append(&puzzle_themes_btn);
        puzzle_toolbar.append(&gtk::Box::builder().hexpand(true).build());
        puzzle_toolbar.append(&puzzle_refresh_btn);
        puzzle_toolbar.append(&puzzle_daily_btn);
        puzzle_toolbar.append(&puzzle_pack_btn);
        puzzle_page.append(&puzzle_toolbar);

        // Puzzles Board + Fixed-Width Right Column
        let puzzle_workspace = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(14)
            .hexpand(true)
            .vexpand(true)
            .build();
        let puzzle_board = BoardWidget::new(
            BoardRenderModel::with_defaults(
                chess::START_FEN.into(),
                "white".into(),
                false,
                vec![],
                Orientation::White,
                BoardInteraction::default(),
                palette.clone(),
                config.board_preset,
                config.piece_set,
                config.wood_grain,
                config.coords,
                false,
            ),
            Rc::clone(&assets),
        );
        {
            let cb = Rc::clone(&on_action);
            puzzle_board.connect_move(move |uci| cb(TrainAction::PuzzleMove(uci)));
        }
        puzzle_workspace.append(puzzle_board.widget());

        let puzzle_right_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .width_request(370)
            .hexpand(false)
            .vexpand(true)
            .css_classes(["chess-surface"])
            .build();
        let pr = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_start(14)
            .margin_end(14)
            .margin_top(14)
            .margin_bottom(14)
            .vexpand(true)
            .build();

        // Compact 3-KPI strip: Rating | Streak | Solved
        let kpi_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .homogeneous(true)
            .build();
        let mk_kpi = |caption: &str| {
            let b = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .css_classes(["chess-stat-card"])
                .build();
            b.append(
                &gtk::Label::builder()
                    .label(caption)
                    .xalign(0.0)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            b
        };
        let kpi_rating_box = mk_kpi("RATING");
        let rating_val_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        let puzzle_rating_val = gtk::Label::builder()
            .label("1500")
            .xalign(0.0)
            .css_classes(["title-4", "tabular-nums"])
            .build();
        let puzzle_delta_lbl = gtk::Label::builder()
            .label("")
            .visible(false)
            .valign(gtk::Align::Center)
            .css_classes(["caption", "chess-pill", "tabular-nums"])
            .build();
        rating_val_row.append(&puzzle_rating_val);
        rating_val_row.append(&puzzle_delta_lbl);
        kpi_rating_box.append(&rating_val_row);

        let kpi_streak_box = mk_kpi("STREAK");
        let puzzle_streak_val = gtk::Label::builder()
            .label("0")
            .xalign(0.0)
            .css_classes(["title-4", "tabular-nums"])
            .build();
        kpi_streak_box.append(&puzzle_streak_val);

        let kpi_solved_box = mk_kpi("SOLVED");
        let puzzle_solved_val = gtk::Label::builder()
            .label("0 / 0")
            .xalign(0.0)
            .css_classes(["title-4", "tabular-nums"])
            .build();
        kpi_solved_box.append(&puzzle_solved_val);

        kpi_row.append(&kpi_rating_box);
        kpi_row.append(&kpi_streak_box);
        kpi_row.append(&kpi_solved_box);
        pr.append(&kpi_row);

        let puzzle_kicker_lbl = gtk::Label::builder()
            .label("LICHESS PUZZLES")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["chess-section-label"])
            .build();
        let puzzle_meta_lbl = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(34)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        let puzzle_prompt_lbl = gtk::Label::builder()
            .label("Loading puzzle…")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(30)
            .css_classes(["title-4"])
            .build();

        let puzzle_verdict_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .css_classes(["chess-stat-card"])
            .visible(false)
            .build();
        let puzzle_verdict_title = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(32)
            .css_classes(["heading"])
            .build();
        let puzzle_verdict_body = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(36)
            .css_classes(["caption"])
            .build();
        let puzzle_verdict_line = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(36)
            .visible(false)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        puzzle_verdict_box.append(&puzzle_verdict_title);
        puzzle_verdict_box.append(&puzzle_verdict_body);
        puzzle_verdict_box.append(&puzzle_verdict_line);

        let puzzle_themes_flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(false)
            .halign(gtk::Align::Start)
            .row_spacing(4)
            .column_spacing(6)
            .max_children_per_line(6)
            .visible(false)
            .build();

        let puzzle_sol_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .visible(false)
            .build();
        let psol_prev = gtk::Button::builder()
            .icon_name("go-previous-symbolic")
            .tooltip_text("Previous solution ply")
            .build();
        let psol_next = gtk::Button::builder()
            .icon_name("go-next-symbolic")
            .tooltip_text("Next solution ply")
            .build();
        {
            let cb = Rc::clone(&on_action);
            psol_prev.connect_clicked(move |_| cb(TrainAction::PuzzleStepSolution(-1)));
        }
        {
            let cb = Rc::clone(&on_action);
            psol_next.connect_clicked(move |_| cb(TrainAction::PuzzleStepSolution(1)));
        }
        let puzzle_sol_lbl = gtk::Label::builder()
            .label("Step solution")
            .hexpand(true)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        let psol_grp = gtk::Box::builder().css_classes(["linked"]).build();
        psol_grp.append(&psol_prev);
        psol_grp.append(&psol_next);
        puzzle_sol_row.append(&puzzle_sol_lbl);
        puzzle_sol_row.append(&psol_grp);

        let puzzle_post_btns = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let puzzle_retry_btn = gtk::Button::builder()
            .label("Try again")
            .tooltip_text("Continue solving this puzzle (unscored)")
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            puzzle_retry_btn.connect_clicked(move |_| cb(TrainAction::PuzzleRetry));
        }
        let puzzle_replay_btn = gtk::Button::builder()
            .label("Replay")
            .tooltip_text("Restart this puzzle from move 1 (unscored)")
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            puzzle_replay_btn.connect_clicked(move |_| cb(TrainAction::PuzzleReplay));
        }
        let puzzle_next_btn = gtk::Button::builder()
            .label("Next puzzle →")
            .css_classes(["suggested-action"])
            .hexpand(true)
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            puzzle_next_btn.connect_clicked(move |_| cb(TrainAction::PuzzleLoadNext));
        }
        puzzle_post_btns.append(&puzzle_retry_btn);
        puzzle_post_btns.append(&puzzle_replay_btn);
        puzzle_post_btns.append(&puzzle_next_btn);

        let puzzle_body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        puzzle_body.append(&puzzle_kicker_lbl);
        puzzle_body.append(&puzzle_meta_lbl);
        puzzle_body.append(&puzzle_prompt_lbl);
        puzzle_body.append(&puzzle_verdict_box);
        puzzle_body.append(&puzzle_themes_flow);
        puzzle_body.append(&puzzle_sol_row);
        puzzle_body.append(&puzzle_post_btns);
        let puzzle_body_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .vexpand(true)
            .child(&puzzle_body)
            .build();

        let puzzle_util_btns = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .build();
        let puzzle_hint_btn = gtk::Button::builder()
            .label("Hint")
            .tooltip_text("Highlight the piece to move (disables rating gain)")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            puzzle_hint_btn.connect_clicked(move |_| cb(TrainAction::PuzzleHint));
        }
        let puzzle_reveal_btn = gtk::Button::builder()
            .label("Show solution")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            puzzle_reveal_btn.connect_clicked(move |_| cb(TrainAction::PuzzleReveal));
        }
        let puzzle_study_btn = gtk::Button::builder()
            .label("Open in Study")
            .tooltip_text("Inspect this puzzle in Study (solution hidden until solved or revealed)")
            .build();
        {
            let cb = Rc::clone(&on_action);
            puzzle_study_btn.connect_clicked(move |_| cb(TrainAction::PuzzleOpenInStudy));
        }
        puzzle_util_btns.append(&puzzle_hint_btn);
        puzzle_util_btns.append(&puzzle_reveal_btn);
        puzzle_util_btns.append(&gtk::Box::builder().hexpand(true).build());
        puzzle_util_btns.append(&puzzle_study_btn);

        pr.append(&puzzle_body_scroll);
        pr.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        pr.append(&puzzle_util_btns);
        puzzle_right_col.append(&pr);
        puzzle_workspace.append(&puzzle_right_col);
        puzzle_page.append(&puzzle_workspace);
        tab_stack.add_named(&puzzle_page, Some(TrainTab::Puzzles.id()));

        // ═════════════════════════════════════════════════════════════════════
        // TAB 2: GUESS THE MOVE (Picker + Active persisted session w/ recorder)
        // ═════════════════════════════════════════════════════════════════════
        let master_stack = gtk::Stack::builder()
            .hhomogeneous(false)
            .vhomogeneous(false)
            .hexpand(true)
            .vexpand(true)
            .build();

        let picker_page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();

        // Resumable saved session banner card
        let resume_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .css_classes(["chess-stat-card"])
            .visible(false)
            .build();
        let rc_text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .build();
        rc_text.append(
            &gtk::Label::builder()
                .label("Unfinished session saved")
                .xalign(0.0)
                .css_classes(["heading"])
                .build(),
        );
        let resume_sub_lbl = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        rc_text.append(&resume_sub_lbl);
        let resume_discard = gtk::Button::builder()
            .label("Discard")
            .css_classes(["flat", "destructive-action"])
            .valign(gtk::Align::Center)
            .build();
        {
            let cb = Rc::clone(&on_action);
            resume_discard.connect_clicked(move |_| cb(TrainAction::MasterDiscardSaved));
        }
        let resume_go = gtk::Button::builder()
            .label("Resume session")
            .css_classes(["suggested-action"])
            .valign(gtk::Align::Center)
            .build();
        {
            let cb = Rc::clone(&on_action);
            resume_go.connect_clicked(move |_| cb(TrainAction::MasterResumeSaved));
        }
        let resume_btns = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Center)
            .build();
        resume_btns.append(&resume_discard);
        resume_btns.append(&resume_go);
        resume_card.append(&rc_text);
        resume_card.append(&resume_btns);
        picker_page.append(&resume_card);

        // Setup strip: Row 1 (DB + Side + Start move / From position + Timer + Random)
        //              Row 2 (Filter by position + Opening selector + Search player/opening/ECO)
        let setup_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["chess-stat-card"])
            .build();
        let picker_db_names = Rc::new(RefCell::new(Vec::<String>::new()));
        let picker_db_dropdown = gtk::DropDown::from_strings(&["No database"]);
        {
            let names = Rc::clone(&picker_db_names);
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            picker_db_dropdown.connect_selected_notify(move |dd| {
                if g.get() {
                    return;
                }
                if let Some(n) = names.borrow().get(dd.selected() as usize).cloned() {
                    let cb = Rc::clone(&cb);
                    gtk::glib::idle_add_local_once(move || cb(TrainAction::PickerSelectDb(n)));
                }
            });
        }
        let side_grp = gtk::Box::builder()
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let picker_winner_btn = gtk::ToggleButton::builder()
            .label("Winner")
            .tooltip_text("Play as the winning player (auto-plays opponent's move first if needed)")
            .can_focus(false)
            .build();
        let picker_white_btn = gtk::ToggleButton::builder()
            .label("White")
            .can_focus(false)
            .build();
        let picker_black_btn = gtk::ToggleButton::builder()
            .label("Black")
            .can_focus(false)
            .build();
        picker_white_btn.set_group(Some(&picker_winner_btn));
        picker_black_btn.set_group(Some(&picker_winner_btn));
        syncing_ui.set(true);
        match initial.picker_side.as_str() {
            "white" => picker_white_btn.set_active(true),
            "black" => picker_black_btn.set_active(true),
            _ => picker_winner_btn.set_active(true),
        }
        syncing_ui.set(false);
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            picker_winner_btn.connect_toggled(move |b| {
                if !g.get() && b.is_active() {
                    cb(TrainAction::PickerSetSide("winner".into()));
                }
            });
        }
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            picker_white_btn.connect_toggled(move |b| {
                if !g.get() && b.is_active() {
                    cb(TrainAction::PickerSetSide("white".into()));
                }
            });
        }
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            picker_black_btn.connect_toggled(move |b| {
                if !g.get() && b.is_active() {
                    cb(TrainAction::PickerSetSide("black".into()));
                }
            });
        }
        side_grp.append(&picker_winner_btn);
        side_grp.append(&picker_white_btn);
        side_grp.append(&picker_black_btn);

        let picker_move_spin = gtk::SpinButton::with_range(1.0, 40.0, 1.0);
        picker_move_spin.set_value(f64::from(initial.picker_start_move.max(1)));
        picker_move_spin.set_width_chars(3);
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            picker_move_spin.connect_value_changed(move |sp| {
                if !g.get() {
                    cb(TrainAction::PickerSetStartMove(sp.value().round() as u32));
                }
            });
        }
        let picker_start_move_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        picker_start_move_box.append(
            &gtk::Label::builder()
                .label("Start move")
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        picker_start_move_box.append(&picker_move_spin);

        let picker_from_pos_pill = gtk::Label::builder()
            .label("Starts at filtered position")
            .visible(false)
            .valign(gtk::Align::Center)
            .css_classes(["caption", "chess-pill"])
            .build();

        let picker_sec_spin = gtk::SpinButton::with_range(0.0, 600.0, 15.0);
        picker_sec_spin.set_value(initial.picker_seconds.min(600) as f64);
        picker_sec_spin.set_width_chars(4);
        picker_sec_spin.set_tooltip_text(Some(
            "Minimum thinking countdown before moves unlock (default 120s; 0 = no wait)",
        ));
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            picker_sec_spin.connect_value_changed(move |sp| {
                if !g.get() {
                    cb(TrainAction::PickerSetSeconds(sp.value().round() as u64));
                }
            });
        }
        let picker_random_btn = gtk::Button::builder()
            .label("Random game")
            .tooltip_text("Start a random matching game without spoiling players or result")
            .css_classes(["suggested-action"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            picker_random_btn.connect_clicked(move |_| cb(TrainAction::MasterStartRandom));
        }

        let picker_pos_toggle = gtk::ToggleButton::builder()
            .label("Filter by position")
            .tooltip_text(
                "Play out moves on a mini-board to find games reaching that exact position",
            )
            .active(initial.picker_position_open)
            .can_focus(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            picker_pos_toggle.connect_toggled(move |b| {
                if !g.get() {
                    cb(TrainAction::PickerTogglePosition(b.is_active()));
                }
            });
        }

        // Searchable Opening Family popover
        let opening_pop_outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(10)
            .margin_end(10)
            .margin_top(10)
            .margin_bottom(10)
            .width_request(280)
            .build();
        let opening_filter_entry = gtk::SearchEntry::builder()
            .placeholder_text("Search opening…")
            .build();
        let opening_list_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .build();
        let opening_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .max_content_height(300)
            .propagate_natural_height(true)
            .child(&opening_list_box)
            .build();
        opening_pop_outer.append(&opening_filter_entry);
        opening_pop_outer.append(&opening_scroll);
        let opening_popover = gtk::Popover::builder().child(&opening_pop_outer).build();

        let populate_openings = {
            let list_box = opening_list_box.clone();
            let pop = opening_popover.clone();
            let cb = Rc::clone(&on_action);
            Rc::new(move |query: &str| {
                clear_box(&list_box);
                let needle = chess_core::openings::normalize_key(query);
                if needle.is_empty() {
                    let all_btn = gtk::Button::builder()
                        .label("All openings")
                        .can_focus(false)
                        .css_classes(["flat", "chess-row-btn"])
                        .build();
                    let cb_all = Rc::clone(&cb);
                    let pop_all = pop.clone();
                    all_btn.connect_clicked(move |_| {
                        pop_all.popdown();
                        cb_all(TrainAction::PickerSetOpening(None));
                    });
                    list_box.append(&all_btn);
                    list_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                }
                let mut shown = 0usize;
                for fam in openings::OPENING_FAMILIES {
                    let matches = needle.is_empty()
                        || openings::normalize_key(fam.name).contains(&needle)
                        || fam.aliases.contains(&needle)
                        || fam.eco_from.to_ascii_lowercase().contains(&needle)
                        || fam.eco_to.to_ascii_lowercase().contains(&needle);
                    if !matches {
                        continue;
                    }
                    shown += 1;
                    let eco_tag = if fam.eco_from == fam.eco_to {
                        fam.eco_from.to_string()
                    } else {
                        format!("{}–{}", fam.eco_from, fam.eco_to)
                    };
                    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                    row.append(
                        &gtk::Label::builder()
                            .label(fam.name)
                            .xalign(0.0)
                            .hexpand(true)
                            .ellipsize(gtk::pango::EllipsizeMode::End)
                            .build(),
                    );
                    row.append(
                        &gtk::Label::builder()
                            .label(&eco_tag)
                            .css_classes(["caption", "dim-label", "tabular-nums"])
                            .build(),
                    );
                    let btn = gtk::Button::builder()
                        .child(&row)
                        .can_focus(false)
                        .css_classes(["flat", "chess-row-btn"])
                        .build();
                    let filter = PickerOpeningFilter {
                        name: fam.name.to_string(),
                        eco_from: fam.eco_from.to_string(),
                        eco_to: fam.eco_to.to_string(),
                    };
                    let cb_f = Rc::clone(&cb);
                    let pop_f = pop.clone();
                    btn.connect_clicked(move |_| {
                        pop_f.popdown();
                        cb_f(TrainAction::PickerSetOpening(Some(filter.clone())));
                    });
                    list_box.append(&btn);
                }
                if shown == 0 {
                    list_box.append(
                        &gtk::Label::builder()
                            .label("No matching opening family")
                            .margin_top(12)
                            .margin_bottom(12)
                            .css_classes(["caption", "dim-label"])
                            .build(),
                    );
                }
            })
        };
        populate_openings("");
        {
            let pop_fn = Rc::clone(&populate_openings);
            opening_filter_entry.connect_search_changed(move |e| {
                pop_fn(e.text().as_str());
            });
        }
        let picker_opening_btn = gtk::MenuButton::builder()
            .label("All openings")
            .popover(&opening_popover)
            .tooltip_text("Filter games by opening family & ECO range")
            .build();

        let picker_search = gtk::SearchEntry::builder()
            .placeholder_text("Filter player, opening, or ECO…")
            .hexpand(true)
            .build();
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            picker_search.connect_search_changed(move |e| {
                if !g.get() {
                    cb(TrainAction::PickerSearchChanged(e.text().to_string()));
                }
            });
        }
        let setup_row_a = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        setup_row_a.append(&picker_db_dropdown);
        setup_row_a.append(&side_grp);
        setup_row_a.append(&picker_start_move_box);
        setup_row_a.append(&picker_from_pos_pill);
        setup_row_a.append(
            &gtk::Label::builder()
                .label("Think timer (s)")
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        setup_row_a.append(&picker_sec_spin);
        setup_row_a.append(&gtk::Box::builder().hexpand(true).build());
        setup_row_a.append(&picker_random_btn);

        let setup_row_b = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        setup_row_b.append(&picker_pos_toggle);
        setup_row_b.append(&picker_opening_btn);
        setup_row_b.append(&picker_search);

        setup_card.append(&setup_row_a);
        setup_card.append(&setup_row_b);
        picker_page.append(&setup_card);

        let picker_chips_box = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(false)
            .halign(gtk::Align::Start)
            .row_spacing(4)
            .column_spacing(6)
            .max_children_per_line(8)
            .visible(false)
            .build();
        picker_page.append(&picker_chips_box);

        // Collapsible inline position board (left) + Matching games list (right)
        let picker_body_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .hexpand(true)
            .vexpand(true)
            .build();

        let picker_pos_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .width_request(360)
            .hexpand(false)
            .vexpand(true)
            .visible(initial.picker_position_open)
            .css_classes(["chess-surface"])
            .build();
        let pos_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_start(12)
            .margin_end(12)
            .margin_top(10)
            .margin_bottom(12)
            .vexpand(true)
            .build();
        pos_inner.append(
            &gtk::Label::builder()
                .label("PLAY OUT A POSITION")
                .xalign(0.0)
                .css_classes(["chess-section-label"])
                .build(),
        );
        let picker_pos_opening_lbl = gtk::Label::builder()
            .label("Starting position — play moves to filter games")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(38)
            .css_classes(["caption", "dim-label"])
            .build();
        pos_inner.append(&picker_pos_opening_lbl);
        let picker_board = BoardWidget::new(
            BoardRenderModel::with_defaults(
                chess::START_FEN.to_string(),
                "white".to_string(),
                false,
                initial.picker_position.board_state.legal_moves.clone(),
                Orientation::White,
                BoardInteraction::default(),
                palette.clone(),
                config.board_preset,
                config.piece_set,
                config.wood_grain,
                config.coords,
                false,
            ),
            Rc::clone(&assets),
        );
        picker_board.widget().set_size_request(300, 300);
        {
            let cb = Rc::clone(&on_action);
            picker_board.connect_move(move |uci| cb(TrainAction::PickerPositionMove(uci)));
        }
        pos_inner.append(picker_board.widget());
        let picker_pos_line_lbl = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(38)
            .visible(false)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        pos_inner.append(&picker_pos_line_lbl);

        let pos_btns = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        let pos_nav_grp = gtk::Box::builder().css_classes(["linked"]).build();
        let picker_pos_back_btn = gtk::Button::builder()
            .icon_name("go-previous-symbolic")
            .tooltip_text("Take back move")
            .sensitive(false)
            .build();
        let picker_pos_fwd_btn = gtk::Button::builder()
            .icon_name("go-next-symbolic")
            .tooltip_text("Step forward")
            .sensitive(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            picker_pos_back_btn.connect_clicked(move |_| cb(TrainAction::PickerPositionStep(-1)));
        }
        {
            let cb = Rc::clone(&on_action);
            picker_pos_fwd_btn.connect_clicked(move |_| cb(TrainAction::PickerPositionStep(1)));
        }
        pos_nav_grp.append(&picker_pos_back_btn);
        pos_nav_grp.append(&picker_pos_fwd_btn);
        let picker_pos_flip_btn = gtk::Button::builder()
            .label("Flip")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            picker_pos_flip_btn.connect_clicked(move |_| cb(TrainAction::PickerPositionFlip));
        }
        let picker_pos_reset_btn = gtk::Button::builder()
            .label("Reset")
            .css_classes(["flat"])
            .sensitive(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            picker_pos_reset_btn.connect_clicked(move |_| cb(TrainAction::PickerPositionReset));
        }
        pos_btns.append(&pos_nav_grp);
        pos_btns.append(&picker_pos_flip_btn);
        pos_btns.append(&gtk::Box::builder().hexpand(true).build());
        pos_btns.append(&picker_pos_reset_btn);
        pos_inner.append(&pos_btns);
        picker_pos_col.append(&pos_inner);

        let picker_surface = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["chess-surface"])
            .hexpand(true)
            .vexpand(true)
            .build();
        let picker_header_lbl = gtk::Label::builder()
            .label("PICK A GAME TO START — SESSION PERSISTS AUTOMATICALLY IN SQLITE")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .margin_start(14)
            .margin_end(14)
            .margin_top(10)
            .margin_bottom(4)
            .css_classes(["chess-section-label"])
            .build();
        picker_surface.append(&picker_header_lbl);
        picker_surface.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let picker_rows_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .margin_start(10)
            .margin_end(10)
            .margin_top(6)
            .margin_bottom(10)
            .build();
        let picker_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&picker_rows_box)
            .build();
        picker_surface.append(&picker_scroll);
        picker_body_box.append(&picker_pos_col);
        picker_body_box.append(&picker_surface);
        picker_page.append(&picker_body_box);
        master_stack.add_named(&picker_page, Some("picker"));

        // Active Guess-the-Move session board + recorder panel
        let master_active_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(16)
            .hexpand(true)
            .vexpand(true)
            .build();
        let master_board = BoardWidget::new(
            BoardRenderModel::with_defaults(
                chess::START_FEN.to_string(),
                "w".to_string(),
                false,
                Vec::new(),
                Orientation::White,
                BoardInteraction::default(),
                palette.clone(),
                config.board_preset,
                config.piece_set,
                config.wood_grain,
                config.coords,
                false,
            ),
            assets,
        );
        {
            let cb = Rc::clone(&on_action);
            master_board.connect_move(move |uci| cb(TrainAction::MasterGuessMove(uci)));
        }
        master_active_box.append(master_board.widget());

        let master_right_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .width_request(380)
            .hexpand(false)
            .vexpand(true)
            .css_classes(["chess-surface"])
            .build();
        let mr = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_start(16)
            .margin_end(16)
            .margin_top(14)
            .margin_bottom(14)
            .vexpand(true)
            .build();

        let mr_top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let master_header_lbl = gtk::Label::builder()
            .label("GUESS THE MOVE")
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["chess-section-label", "tabular-nums"])
            .build();
        let master_timer_lbl = gtk::Label::builder()
            .label("02:00")
            .css_classes(["caption", "chess-pill", "tabular-nums"])
            .build();
        mr_top.append(&master_header_lbl);
        mr_top.append(&master_timer_lbl);
        let master_title_lbl = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(34)
            .css_classes(["caption", "dim-label"])
            .build();
        let master_status_lbl = gtk::Label::builder()
            .label("Play your candidate move on the board.")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(30)
            .css_classes(["title-4"])
            .build();

        // Thinking countdown lock card (prevents hasty, impulsive moves until timer finishes)
        let master_think_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .css_classes(["chess-stat-card"])
            .visible(false)
            .build();
        let master_think_countdown_lbl = gtk::Label::builder()
            .label("Board locked · 02:00 remaining")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(32)
            .css_classes(["heading", "tabular-nums"])
            .build();
        let master_think_hint_lbl = gtk::Label::builder()
            .label("Calculate candidate moves and replies before playing. You can right-click to draw calculation arrows while thinking.")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(36)
            .css_classes(["caption", "dim-label"])
            .build();
        master_think_card.append(&master_think_countdown_lbl);
        master_think_card.append(&master_think_hint_lbl);

        // Explaining phase card + inline voice note recorder
        let master_explain_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["chess-stat-card"])
            .visible(false)
            .build();
        let explain_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        let master_guess_lbl = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let undo_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .build();
        undo_inner.append(
            &gtk::Image::builder()
                .icon_name("edit-undo-symbolic")
                .pixel_size(14)
                .build(),
        );
        undo_inner.append(&gtk::Label::new(Some("Change move")));
        let master_undo_btn = gtk::Button::builder()
            .child(&undo_inner)
            .tooltip_text("Undo candidate move and choose a different one (keeps your notes)")
            .can_focus(false)
            .css_classes(["flat", "caption"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            master_undo_btn.connect_clicked(move |_| cb(TrainAction::MasterUndoGuess));
        }
        explain_hdr.append(&master_guess_lbl);
        explain_hdr.append(&master_undo_btn);

        let note_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        let note_hdr_lbl = gtk::Label::builder()
            .label("EXPLANATION")
            .xalign(0.0)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .css_classes(["chess-section-label"])
            .build();
        let master_note_dictate_btn = gtk::Button::builder()
            .icon_name("audio-input-microphone-symbolic")
            .tooltip_text("Dictate explanation with Superwhisper")
            .can_focus(false)
            .visible(false)
            .css_classes(["flat", "chess-nag-btn"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            master_note_dictate_btn.connect_clicked(move |_| cb(TrainAction::MasterToggleDictate));
        }
        let master_note_clear_btn = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Clear explanation note")
            .can_focus(false)
            .sensitive(false)
            .css_classes(["flat", "chess-nag-btn"])
            .build();
        note_hdr.append(&note_hdr_lbl);
        note_hdr.append(&master_note_dictate_btn);
        note_hdr.append(&master_note_clear_btn);

        let master_note_view = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .left_margin(8)
            .right_margin(8)
            .top_margin(6)
            .bottom_margin(6)
            .hexpand(true)
            .vexpand(false)
            .css_classes(["chess-note-view"])
            .build();
        master_note_view.update_property(&[gtk::accessible::Property::Label("Move explanation")]);
        let master_note_placeholder = gtk::Label::builder()
            .label("Write or dictate your idea, or record audio below…")
            .xalign(0.0)
            .yalign(0.0)
            .margin_start(9)
            .margin_top(6)
            .can_target(false)
            .css_classes(["dim-label", "caption"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            let ph = master_note_placeholder.clone();
            let clr = master_note_clear_btn.clone();
            master_note_view.buffer().connect_changed(move |buf| {
                let text = buf
                    .text(&buf.start_iter(), &buf.end_iter(), false)
                    .to_string();
                let empty = text.is_empty();
                ph.set_visible(empty);
                let has_text = !text.trim().is_empty();
                clr.set_sensitive(has_text);
                if has_text {
                    clr.add_css_class("destructive-action");
                } else {
                    clr.remove_css_class("destructive-action");
                }
                if !g.get() {
                    cb(TrainAction::MasterNoteChanged(text));
                }
            });
        }
        {
            let view_ref = master_note_view.clone();
            master_note_clear_btn.connect_clicked(move |_| {
                view_ref.buffer().set_text("");
            });
        }
        let master_note_overlay = gtk::Overlay::builder().child(&master_note_view).build();
        master_note_overlay.add_overlay(&master_note_placeholder);
        let master_note_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .height_request(104)
            .hexpand(true)
            .vexpand(false)
            .propagate_natural_height(false)
            .css_classes(["chess-note-scroll"])
            .child(&master_note_overlay)
            .build();

        // Inline PipeWire/ALSA recorder bar
        let rec_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let rec_btn = gtk::Button::builder()
            .label("● Record")
            .tooltip_text("Record a 16 kHz mono WAV voice explanation")
            .build();
        {
            let cb = Rc::clone(&on_action);
            rec_btn.connect_clicked(move |_| cb(TrainAction::MasterToggleRecord));
        }
        let rec_meter_state = Rc::new(RefCell::new((0.0f32, false, palette.clone())));
        let rec_meter = gtk::DrawingArea::builder()
            .hexpand(true)
            .content_height(16)
            .height_request(16)
            .valign(gtk::Align::Center)
            .build();
        {
            let ms = Rc::clone(&rec_meter_state);
            rec_meter.set_draw_func(move |_, cr, w, h| {
                let (lvl, active, ref pal) = *ms.borrow();
                draw_rms_meter(cr, f64::from(w), f64::from(h), lvl, active, pal);
            });
        }
        let rec_time_lbl = gtk::Label::builder()
            .label("0:00")
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .width_chars(5)
            .xalign(1.0)
            .build();
        rec_row.append(&rec_btn);
        rec_row.append(&rec_meter);
        rec_row.append(&rec_time_lbl);

        // Ready audio note chip
        let audio_chip_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .visible(false)
            .build();
        let chip_top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let play_audio_btn = gtk::Button::builder()
            .icon_name("media-playback-start-symbolic")
            .tooltip_text("Play voice note")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            play_audio_btn.connect_clicked(move |_| cb(TrainAction::MasterPlayPendingAudio));
        }
        let audio_chip_lbl = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["caption", "tabular-nums"])
            .build();
        let audio_transcribe_btn = gtk::Button::builder()
            .label("Transcribe")
            .tooltip_text("Transcribe voice note with Superwhisper or whisper-cli")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            audio_transcribe_btn.connect_clicked(move |_| cb(TrainAction::MasterTranscribePending));
        }
        let drop_audio_btn = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Discard voice note")
            .css_classes(["flat", "destructive-action"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            drop_audio_btn.connect_clicked(move |_| cb(TrainAction::MasterDiscardPendingAudio));
        }
        chip_top.append(&play_audio_btn);
        chip_top.append(&audio_chip_lbl);
        chip_top.append(&audio_transcribe_btn);
        chip_top.append(&drop_audio_btn);
        let audio_transcript_lbl = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(34)
            .visible(false)
            .css_classes(["caption", "dim-label"])
            .build();
        audio_chip_box.append(&chip_top);
        audio_chip_box.append(&audio_transcript_lbl);

        let master_reveal_btn = gtk::Button::builder()
            .label("Reveal master move")
            .css_classes(["suggested-action"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            master_reveal_btn.connect_clicked(move |_| cb(TrainAction::MasterReveal));
        }

        master_explain_box.append(&explain_hdr);
        master_explain_box.append(&note_hdr);
        master_explain_box.append(&master_note_scroll);
        master_explain_box.append(&rec_row);
        master_explain_box.append(&audio_chip_box);
        master_explain_box.append(&master_reveal_btn);

        // Revealed phase comparison box
        let master_result_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .css_classes(["chess-stat-card"])
            .visible(false)
            .build();
        let master_result_title = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(32)
            .css_classes(["heading"])
            .build();
        let master_result_detail = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(36)
            .css_classes(["caption"])
            .build();
        let master_result_eval = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(36)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        master_result_box.append(&master_result_title);
        master_result_box.append(&master_result_detail);
        master_result_box.append(&master_result_eval);

        let mr_act = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let master_next_btn = gtk::Button::builder()
            .label("Next move →")
            .css_classes(["suggested-action"])
            .hexpand(true)
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            master_next_btn.connect_clicked(move |_| cb(TrainAction::MasterNextTurn));
        }
        let master_finish_btn = gtk::Button::builder()
            .label("Save to History")
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            master_finish_btn.connect_clicked(move |_| cb(TrainAction::MasterFinishAndSave));
        }
        mr_act.append(&master_finish_btn);
        mr_act.append(&master_next_btn);

        let mr_foot = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let abandon_btn = gtk::Button::builder()
            .label("Pause / Picker")
            .tooltip_text("Returns to picker — session stays saved in SQLite")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            abandon_btn.connect_clicked(move |_| cb(TrainAction::MasterAbandonActive));
        }
        let study_m_btn = gtk::Button::builder()
            .label("Open in Study")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            study_m_btn.connect_clicked(move |_| cb(TrainAction::MasterOpenInStudy));
        }
        mr_foot.append(&abandon_btn);
        mr_foot.append(&gtk::Box::builder().hexpand(true).build());
        mr_foot.append(&study_m_btn);

        let master_body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        master_body.append(&mr_top);
        master_body.append(&master_title_lbl);
        master_body.append(&master_status_lbl);
        master_body.append(&master_think_card);
        master_body.append(&master_explain_box);
        master_body.append(&master_result_box);
        master_body.append(&mr_act);
        let master_body_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .vexpand(true)
            .child(&master_body)
            .build();

        mr.append(&master_body_scroll);
        mr.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        mr.append(&mr_foot);
        master_right_col.append(&mr);
        master_active_box.append(&master_right_col);
        master_stack.add_named(&master_active_box, Some("active"));
        tab_stack.add_named(&master_stack, Some(TrainTab::GuessMove.id()));

        // ═════════════════════════════════════════════════════════════════════
        // TAB 3: HISTORY (Saved sessions, WAV playback & annotated PGN export)
        // ═════════════════════════════════════════════════════════════════════
        let history_root = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(14)
            .hexpand(true)
            .vexpand(true)
            .build();
        let history_sidebar = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .width_request(290)
            .css_classes(["chess-surface"])
            .build();
        history_sidebar.append(
            &gtk::Label::builder()
                .label("SAVED SESSIONS")
                .xalign(0.0)
                .margin_start(12)
                .margin_top(10)
                .css_classes(["chess-section-label"])
                .build(),
        );
        history_sidebar.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let history_list_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(8)
            .margin_end(8)
            .margin_top(4)
            .margin_bottom(10)
            .build();
        history_sidebar.append(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vexpand(true)
                .child(&history_list_box)
                .build(),
        );
        let history_detail_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_start(14)
            .margin_end(14)
            .margin_top(12)
            .margin_bottom(14)
            .build();
        let history_detail_wrap = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["chess-surface"])
            .build();
        history_detail_wrap.append(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vexpand(true)
                .child(&history_detail_box)
                .build(),
        );
        history_root.append(&history_sidebar);
        history_root.append(&history_detail_wrap);
        tab_stack.add_named(&history_root, Some(TrainTab::History.id()));

        root.append(&tab_stack);

        Self {
            root,
            tab_buttons: [
                (TrainTab::Gym, t_gym),
                (TrainTab::Puzzles, t_puzzles),
                (TrainTab::GuessMove, t_guess),
                (TrainTab::History, t_hist),
            ],
            tab_stack,
            gym_stack,
            gym_acct_row,
            gym_acct_dropdown,
            gym_acct_ids,
            gym_acct_labels: RefCell::new(vec!["No account".into()]),
            gym_cards_flow,
            gym_discovery_lbl,
            gym_empty_box,
            gym_focus_box,
            gym_board,
            gym_right_col,
            gym_mode_lbl,
            gym_title_lbl,
            gym_prompt_lbl,
            gym_verdict_box,
            gym_verdict_title,
            gym_verdict_body,
            gym_verdict_cont,
            gym_sol_row,
            gym_sol_lbl,
            gym_replay_btn,
            gym_study_btn,
            gym_next_btn,
            gym_restart_btn,
            gym_reveal_btn,
            gym_retry_btn,
            last_gym_key: RefCell::new((None, String::new(), 0, None, String::new())),
            puzzle_toolbar,
            puzzle_src_live_btn,
            puzzle_src_offline_btn,
            puzzle_mode_adaptive_btn,
            puzzle_mode_custom_btn,
            puzzle_range_box,
            puzzle_min_spin,
            puzzle_max_spin,
            puzzle_themes_btn,
            puzzle_theme_checks,
            puzzle_themes_clear_btn,
            puzzle_refresh_btn,
            puzzle_daily_btn,
            puzzle_pack_btn,
            puzzle_workspace,
            puzzle_board,
            puzzle_right_col,
            puzzle_rating_val,
            puzzle_delta_lbl,
            puzzle_streak_val,
            puzzle_solved_val,
            puzzle_kicker_lbl,
            puzzle_meta_lbl,
            puzzle_prompt_lbl,
            puzzle_verdict_box,
            puzzle_verdict_title,
            puzzle_verdict_body,
            puzzle_verdict_line,
            puzzle_themes_flow,
            puzzle_sol_row,
            puzzle_sol_lbl,
            puzzle_retry_btn,
            puzzle_replay_btn,
            puzzle_next_btn,
            puzzle_hint_btn,
            puzzle_reveal_btn,
            puzzle_study_btn,
            last_puzzle_key: RefCell::new((None, 0, None, String::new(), 0, false)),
            master_stack,
            resume_card,
            resume_sub_lbl,
            setup_card,
            picker_db_dropdown,
            picker_db_names,
            picker_db_labels: RefCell::new(vec!["No database".into()]),
            picker_search,
            picker_winner_btn,
            picker_white_btn,
            picker_black_btn,
            picker_start_move_box,
            picker_from_pos_pill,
            picker_move_spin,
            picker_sec_spin,
            picker_random_btn,
            picker_pos_toggle,
            picker_opening_btn,
            picker_chips_box,
            picker_body_box,
            picker_pos_col,
            picker_pos_opening_lbl,
            picker_pos_line_lbl,
            picker_board,
            picker_pos_back_btn,
            picker_pos_fwd_btn,
            picker_pos_reset_btn,
            last_picker_pos_key: RefCell::new((0, chess::START_FEN.into(), Orientation::White)),
            picker_header_lbl,
            picker_rows_box,
            master_active_box,
            master_board,
            master_right_col,
            master_header_lbl,
            master_title_lbl,
            master_timer_lbl,
            master_status_lbl,
            master_think_card,
            master_think_countdown_lbl,
            master_explain_box,
            master_guess_lbl,
            master_undo_btn,
            master_note_view,
            master_note_placeholder,
            master_note_dictate_btn,
            master_note_clear_btn,
            rec_btn,
            rec_meter,
            rec_meter_state,
            rec_time_lbl,
            audio_chip_box,
            audio_chip_lbl,
            audio_transcript_lbl,
            audio_transcribe_btn,
            master_reveal_btn,
            master_result_box,
            master_result_title,
            master_result_detail,
            master_result_eval,
            master_next_btn,
            master_finish_btn,
            last_master_key: RefCell::new((None, 0, String::new(), String::new())),
            history_root,
            history_sidebar,
            history_list_box,
            history_detail_box,
            syncing_ui,
            on_action,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn gym_board(&self) -> &BoardWidget {
        &self.gym_board
    }

    pub fn puzzle_board(&self) -> &BoardWidget {
        &self.puzzle_board
    }

    pub fn picker_board(&self) -> &BoardWidget {
        &self.picker_board
    }

    pub fn master_board(&self) -> &BoardWidget {
        &self.master_board
    }

    pub fn disable_transitions_for_capture(&self) {
        self.tab_stack
            .set_transition_type(gtk::StackTransitionType::None);
    }

    pub fn set_layout(&self, stacked: bool, compact: bool) {
        if stacked {
            self.root.set_margin_start(10);
            self.root.set_margin_end(10);
            self.resume_card.set_orientation(gtk::Orientation::Vertical);
            self.setup_card.set_orientation(gtk::Orientation::Vertical);
            self.picker_body_box
                .set_orientation(gtk::Orientation::Vertical);
            self.picker_pos_col.set_width_request(-1);
            self.picker_pos_col.set_hexpand(true);
            self.gym_focus_box
                .set_orientation(gtk::Orientation::Vertical);
            self.gym_right_col.set_width_request(-1);
            self.gym_right_col.set_height_request(160);
            self.gym_right_col.set_hexpand(true);
            self.puzzle_toolbar
                .set_orientation(gtk::Orientation::Vertical);
            self.puzzle_workspace
                .set_orientation(gtk::Orientation::Vertical);
            self.puzzle_right_col.set_width_request(-1);
            self.puzzle_right_col.set_height_request(180);
            self.puzzle_right_col.set_hexpand(true);
            self.master_active_box
                .set_orientation(gtk::Orientation::Vertical);
            self.master_right_col.set_width_request(-1);
            self.master_right_col.set_height_request(180);
            self.master_right_col.set_hexpand(true);
            self.history_root
                .set_orientation(gtk::Orientation::Vertical);
            self.history_sidebar.set_width_request(-1);
            self.history_sidebar.set_height_request(184);
            self.history_sidebar.set_vexpand(false);
        } else {
            let m = if compact { 10 } else { 16 };
            self.root.set_margin_start(m);
            self.root.set_margin_end(m);
            self.resume_card
                .set_orientation(gtk::Orientation::Horizontal);
            self.setup_card.set_orientation(gtk::Orientation::Vertical);
            self.picker_body_box
                .set_orientation(gtk::Orientation::Horizontal);
            self.picker_pos_col
                .set_width_request(if compact { 310 } else { 360 });
            self.picker_pos_col.set_hexpand(false);
            self.gym_focus_box
                .set_orientation(gtk::Orientation::Horizontal);
            self.gym_right_col
                .set_width_request(if compact { 320 } else { 370 });
            self.gym_right_col.set_height_request(-1);
            self.gym_right_col.set_hexpand(false);
            self.puzzle_toolbar
                .set_orientation(gtk::Orientation::Horizontal);
            self.puzzle_workspace
                .set_orientation(gtk::Orientation::Horizontal);
            self.puzzle_right_col
                .set_width_request(if compact { 320 } else { 370 });
            self.puzzle_right_col.set_height_request(-1);
            self.puzzle_right_col.set_hexpand(false);
            self.master_active_box
                .set_orientation(gtk::Orientation::Horizontal);
            self.master_right_col
                .set_width_request(if compact { 310 } else { 380 });
            self.master_right_col.set_height_request(-1);
            self.master_right_col.set_hexpand(false);
            self.history_root
                .set_orientation(gtk::Orientation::Horizontal);
            self.history_sidebar
                .set_width_request(if compact { 220 } else { 290 });
            self.history_sidebar.set_height_request(-1);
            self.history_sidebar.set_vexpand(true);
        }
    }

    /// Lightweight 30 Hz audio meter update without rebuilding any widgets.
    pub fn update_meter(&self, active: bool, level: f32, secs: f64, palette: &OmarchyPalette) {
        *self.rec_meter_state.borrow_mut() = (level, active, palette.clone());
        self.rec_meter.queue_draw();
        let total = secs.floor().max(0.0) as u64;
        self.rec_time_lbl
            .set_label(&format!("{}:{:02}", total / 60, total % 60));
    }

    /// Lightweight 1 Hz thinking countdown label update.
    pub fn update_timer_label(&self, secs_left: u64) {
        self.master_timer_lbl.remove_css_class("grade-best");
        if secs_left == 0 {
            self.master_timer_lbl.set_label("Ready");
            self.master_timer_lbl.add_css_class("grade-best");
            self.master_think_card.set_visible(false);
        } else {
            let formatted = format!("{:02}:{:02}", secs_left / 60, secs_left % 60);
            self.master_timer_lbl.set_label(&formatted);
            self.master_think_countdown_lbl
                .set_label(&format!("Board locked · {formatted} remaining"));
        }
    }

    pub fn focus_master_note(&self) {
        if !self.master_note_view.has_focus() {
            self.master_note_view.grab_focus();
        }
    }

    pub fn current_master_note_text(&self) -> String {
        let buf = self.master_note_view.buffer();
        buf.text(&buf.start_iter(), &buf.end_iter(), false)
            .to_string()
    }

    pub fn insert_dictated_master_note(&self, dictated: &str) {
        let buf = self.master_note_view.buffer();
        let insert_mark = buf.get_insert();
        let mut iter = buf.iter_at_mark(&insert_mark);
        let before = buf.text(&buf.start_iter(), &iter, false).to_string();
        let after = buf.text(&iter, &buf.end_iter(), false).to_string();
        let chunk = crate::superwhisper::format_insertion(&before, &after, dictated);
        if !chunk.is_empty() {
            buf.insert(&mut iter, &chunk);
        }
        self.master_note_view.grab_focus();
    }

    pub fn set_dictation_ui(&self, available: bool, phase: &str, shortcut: Option<&str>) {
        self.master_note_dictate_btn.set_visible(available);
        if !available {
            return;
        }
        self.master_note_dictate_btn
            .remove_css_class("destructive-action");
        match phase {
            "recording" => {
                self.master_note_dictate_btn
                    .set_icon_name("media-playback-stop-symbolic");
                self.master_note_dictate_btn
                    .add_css_class("destructive-action");
                self.master_note_dictate_btn.set_sensitive(true);
                self.master_note_dictate_btn
                    .set_tooltip_text(Some("Stop Superwhisper dictation"));
            }
            "transcribing" => {
                self.master_note_dictate_btn
                    .set_icon_name("audio-input-microphone-symbolic");
                self.master_note_dictate_btn.set_sensitive(false);
                self.master_note_dictate_btn
                    .set_tooltip_text(Some("Transcribing with Superwhisper…"));
            }
            _ => {
                self.master_note_dictate_btn
                    .set_icon_name("audio-input-microphone-symbolic");
                self.master_note_dictate_btn.set_sensitive(true);
                let tip = match shortcut {
                    Some(sc) if !sc.is_empty() => format!("Dictate with Superwhisper ({sc})"),
                    _ => "Dictate with Superwhisper".into(),
                };
                self.master_note_dictate_btn.set_tooltip_text(Some(&tip));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &self,
        st: &TrainState,
        accounts: &[ChesscomAccount],
        databases: &[(String, u64)],
        config: &AppConfig,
        palette: &OmarchyPalette,
        has_engine: bool,
        has_whisper: bool,
        job_busy: bool,
    ) {
        self.syncing_ui.set(true);

        self.tab_stack.set_visible_child_name(st.active_tab.id());
        for (tab, btn) in &self.tab_buttons {
            if *tab == st.active_tab {
                btn.set_active(true);
            }
        }

        match st.active_tab {
            TrainTab::Gym => self.render_gym(st, accounts, config, palette, has_engine, job_busy),
            TrainTab::Puzzles => self.render_puzzles(st, config, palette, job_busy),
            TrainTab::GuessMove => {
                self.render_master(st, databases, config, palette, has_whisper);
            }
            TrainTab::History => self.render_history(st, has_whisper),
        }

        self.syncing_ui.set(false);
    }

    fn render_gym(
        &self,
        st: &TrainState,
        accounts: &[ChesscomAccount],
        config: &AppConfig,
        palette: &OmarchyPalette,
        has_engine: bool,
        job_busy: bool,
    ) {
        if let Some(ref view) = st.active_attempt {
            self.gym_stack.set_visible_child_name("focus");
            let fen = st.gym_board_fen().to_string();
            let bs = chess::board_state(&fen).unwrap_or_else(|_| view.board.clone());
            let key = (
                Some(view.id),
                view.state.clone(),
                view.cursor,
                st.gym_solution_node,
                fen.clone(),
            );
            let pos_changed = {
                let mut prev = self.last_gym_key.borrow_mut();
                if *prev != key {
                    *prev = key;
                    true
                } else {
                    false
                }
            };
            let orient = if view.side == "black" {
                Orientation::Black
            } else {
                Orientation::White
            };
            let locked =
                view.state != "choosing" || st.gym_checking || st.gym_solution_node.is_some();
            self.gym_board.update(pos_changed, |m| {
                m.fen = fen;
                m.turn = bs.turn.clone();
                m.in_check = bs.check;
                m.legal_moves = bs.legal_moves;
                m.orientation = orient;
                if pos_changed {
                    m.interaction = st.gym_interaction.clone();
                }
                m.palette = palette.clone();
                m.preset = config.board_preset;
                m.piece_set = config.piece_set;
                m.wood_grain = config.wood_grain;
                m.coords = config.coords;
                m.show_eval_bar = false;
                m.eval_score = None;
                m.engine_arrow = None;
                m.input_locked = locked;
            });

            let replay_tag = if view.replay {
                " · UNSCORED REPLAY"
            } else {
                ""
            };
            let turn_word = if view.side == "black" {
                "Black"
            } else {
                "White"
            };
            self.gym_mode_lbl.set_label(&format!(
                "{} · {turn_word} to move{replay_tag}",
                view.label.to_uppercase()
            ));
            self.gym_title_lbl.set_label(&view.title);

            match view.state.as_str() {
                "choosing" => {
                    let msg = if view.mode == "tactics" {
                        if view.cursor > 0 {
                            "Good move! Continue the forcing line."
                        } else {
                            "Find the forcing tactical continuation."
                        }
                    } else {
                        "Avoid the costly mistake from your game."
                    };
                    self.gym_prompt_lbl.set_label(msg);
                    self.gym_verdict_box.set_visible(false);
                }
                "checking" | "preparing" => {
                    self.gym_prompt_lbl.set_label("Checking with Stockfish…");
                    self.gym_verdict_box.set_visible(false);
                }
                "failed" => {
                    self.gym_prompt_lbl.set_label("Engine check interrupted");
                    self.gym_verdict_box.set_visible(true);
                    self.gym_verdict_title.set_label("Could not verify move");
                    self.gym_verdict_body.set_label(&view.error);
                    self.gym_verdict_cont.set_visible(false);
                }
                "complete" => {
                    if let Some(ref fb) = view.feedback {
                        self.gym_prompt_lbl.set_label(if fb.correct {
                            "Solved!"
                        } else if fb.revealed {
                            "Solution revealed"
                        } else {
                            "Missed"
                        });
                        self.gym_verdict_box.set_visible(true);
                        self.gym_verdict_title.remove_css_class("grade-best");
                        self.gym_verdict_title.remove_css_class("grade-blunder");
                        self.gym_verdict_title.add_css_class(if fb.correct {
                            "grade-best"
                        } else {
                            "grade-blunder"
                        });
                        let headline = if fb.chosen.is_empty() {
                            if !fb.best.is_empty() {
                                format!("Best move: {}", fb.best)
                            } else {
                                "Solution revealed".into()
                            }
                        } else if fb.correct && fb.chosen.ends_with('#') {
                            format!("Played {} · Checkmate", fb.chosen)
                        } else if fb.correct
                            && (fb.best.is_empty()
                                || fb.chosen == fb.best
                                || view.mode == "tactics")
                        {
                            format!("Played {} · Correct", fb.chosen)
                        } else if !fb.best.is_empty() {
                            format!("Played {} · Best {}", fb.chosen, fb.best)
                        } else {
                            format!("Played {}", fb.chosen)
                        };
                        self.gym_verdict_title.set_label(&headline);
                        self.gym_verdict_body.set_label(&fb.explanation);
                        if !fb.continuation.is_empty() {
                            self.gym_verdict_cont
                                .set_label(&format!("Line: {}", fb.continuation));
                            self.gym_verdict_cont.set_visible(true);
                        } else {
                            self.gym_verdict_cont.set_visible(false);
                        }
                    }
                }
                _ => {
                    self.gym_prompt_lbl.set_label("Exercise unavailable");
                    self.gym_verdict_box.set_visible(false);
                }
            }

            let has_sol = view.solution.is_some();
            self.gym_sol_row.set_visible(has_sol);
            if let Some(ref sol) = view.solution {
                let main = sol.mainline();
                let cur_idx = st
                    .gym_solution_node
                    .and_then(|nid| main.iter().position(|x| *x == nid))
                    .unwrap_or(main.len().saturating_sub(1));
                self.gym_sol_lbl.set_label(&format!(
                    "Step solution ({}/{})",
                    cur_idx,
                    main.len().saturating_sub(1)
                ));
            }
            let is_complete = view.state == "complete";
            let revealed = view.feedback.as_ref().is_some_and(|f| f.revealed);
            self.gym_replay_btn.set_visible(is_complete);
            self.gym_next_btn
                .set_visible(is_complete || view.state == "unavailable");
            self.gym_restart_btn
                .set_visible(view.state == "choosing" && view.cursor > 0);
            self.gym_reveal_btn
                .set_visible(view.state == "choosing" || (is_complete && !revealed));
            self.gym_retry_btn.set_visible(view.state == "failed");
            self.gym_study_btn.set_visible(true);
            return;
        }

        // Gym Home (2 cards: Tactics & Blunder Avoidance)
        self.gym_stack.set_visible_child_name("home");
        clear_flowbox(&self.gym_cards_flow);
        clear_box(&self.gym_empty_box);

        let (labels, idx) = {
            let mut ids = self.gym_acct_ids.borrow_mut();
            ids.clear();
            if accounts.is_empty() {
                (vec!["No Chess.com account".into()], 0u32)
            } else {
                let labels: Vec<String> = accounts
                    .iter()
                    .map(|a| {
                        ids.push(a.id);
                        format!("{} ({} games)", a.username, a.games)
                    })
                    .collect();
                let idx = st
                    .gym_owner_id
                    .and_then(|oid| ids.iter().position(|x| *x == oid))
                    .unwrap_or(0) as u32;
                (labels, idx)
            }
        };
        if *self.gym_acct_labels.borrow() != labels {
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            self.gym_acct_dropdown
                .set_model(Some(&gtk::StringList::new(&refs)));
            *self.gym_acct_labels.borrow_mut() = labels;
        }
        if self.gym_acct_dropdown.selected() != idx {
            self.gym_acct_dropdown.set_selected(idx);
        }
        self.gym_acct_row.set_visible(!accounts.is_empty());

        if accounts.is_empty() {
            self.gym_discovery_lbl.set_visible(false);
            self.gym_empty_box.set_visible(true);
            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(10)
                .css_classes(["chess-stat-card"])
                .build();
            card.append(
                &gtk::Label::builder()
                    .label("Personalized Tactics & Blunder Gym")
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["title-4"])
                    .build(),
            );
            card.append(
                &gtk::Label::builder()
                    .label("Connect a public Chess.com profile to pull tactics and costly blunders straight out of your own recent games. You can already use Guess the Move with any local PGN database!")
                    .xalign(0.0)
                    .wrap(true)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            let btn = gtk::Button::builder()
                .label("Connect Chess.com…")
                .halign(gtk::Align::Start)
                .css_classes(["suggested-action"])
                .build();
            {
                let cb = Rc::clone(&self.on_action);
                btn.connect_clicked(move |_| cb(TrainAction::OpenAccountsDialog));
            }
            card.append(&btn);
            self.gym_empty_box.append(&card);
            return;
        }
        self.gym_empty_box.set_visible(false);

        if let Some(ref prog) = st.discovery {
            let txt = match prog.state.as_str() {
                "searching" => format!(
                    "Discovery running: {}/{} games scanned · {} verified tactics saved",
                    prog.done, prog.total, prog.saved
                ),
                "complete" => format!(
                    "Last tactics scan complete: {}/{} games · {} tactics saved",
                    prog.done, prog.total, prog.saved
                ),
                _ => format!("Last tactics scan stopped: {}", prog.error),
            };
            self.gym_discovery_lbl.set_label(&txt);
            self.gym_discovery_lbl.set_visible(true);
        } else {
            self.gym_discovery_lbl.set_visible(false);
        }

        // Card 1: Tactics
        let t_stat = st.gym_stat("tactics");
        let t_avail = t_stat.map(|s| s.available).unwrap_or(0);
        let t_unseen = t_stat.map(|s| s.unseen).unwrap_or(0);
        let t_ans = t_stat.map(|s| s.answered).unwrap_or(0);
        let t_ok = t_stat.map(|s| s.correct).unwrap_or(0);
        let t_resume = t_stat.is_some_and(|s| s.resumable);
        let t_card = gym_mode_card(
            "TACTICS",
            "Full-line forced wins extracted and verified from your recent games.",
            &format!("{t_avail} saved · {t_unseen} unseen"),
            &format!("{t_ok} / {t_ans} solved"),
        );
        let find_btn = gtk::Button::builder()
            .label("Find tactics (latest 40)")
            .sensitive(has_engine && !job_busy)
            .build();
        {
            let cb = Rc::clone(&self.on_action);
            find_btn.connect_clicked(move |_| cb(TrainAction::GymDiscoverTactics));
        }
        let play_t = gtk::Button::builder()
            .label(if t_resume {
                "Resume tactics"
            } else {
                "Practise saved tactics"
            })
            .sensitive(t_avail > 0)
            .css_classes(["suggested-action"])
            .build();
        {
            let cb = Rc::clone(&self.on_action);
            play_t.connect_clicked(move |_| cb(TrainAction::GymStart("tactics".into())));
        }
        let t_btns = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_top(6)
            .build();
        t_btns.append(&play_t);
        t_btns.append(&find_btn);
        t_card.append(&t_btns);
        self.gym_cards_flow.insert(&t_card, -1);

        // Card 2: Blunder Avoidance
        let a_stat = st.gym_stat("avoidance");
        let a_avail = a_stat.map(|s| s.available).unwrap_or(0);
        let a_unseen = a_stat.map(|s| s.unseen).unwrap_or(0);
        let a_ans = a_stat.map(|s| s.answered).unwrap_or(0);
        let a_ok = a_stat.map(|s| s.correct).unwrap_or(0);
        let a_resume = a_stat.is_some_and(|s| s.resumable);
        let a_card = gym_mode_card(
            "BLUNDER AVOIDANCE",
            "Revisit your costly moves from reviewed games and find a safe alternative.",
            &format!("{a_avail} positions · {a_unseen} unseen"),
            &format!("{a_ok} / {a_ans} solved"),
        );
        let play_a = gtk::Button::builder()
            .label(if a_resume {
                "Resume blunders"
            } else {
                "Practise blunders"
            })
            .sensitive(a_avail > 0)
            .css_classes(["suggested-action"])
            .halign(gtk::Align::Start)
            .margin_top(6)
            .build();
        {
            let cb = Rc::clone(&self.on_action);
            play_a.connect_clicked(move |_| cb(TrainAction::GymStart("avoidance".into())));
        }
        a_card.append(&play_a);
        self.gym_cards_flow.insert(&a_card, -1);
    }

    fn render_puzzles(
        &self,
        st: &TrainState,
        config: &AppConfig,
        palette: &OmarchyPalette,
        job_busy: bool,
    ) {
        // 1. Toolbar controls
        self.puzzle_src_live_btn
            .set_active(st.puzzle_source == PuzzleSource::LiveApi);
        self.puzzle_src_offline_btn
            .set_active(st.puzzle_source == PuzzleSource::Offline);
        let offline_lbl = if st.puzzle_pack.total > 0 {
            format!("Offline ({})", st.puzzle_pack.total)
        } else {
            "Offline".into()
        };
        if self.puzzle_src_offline_btn.label().as_deref() != Some(offline_lbl.as_str()) {
            self.puzzle_src_offline_btn.set_label(&offline_lbl);
        }

        self.puzzle_mode_adaptive_btn
            .set_active(st.puzzle_mode == PuzzleMode::Adaptive);
        self.puzzle_mode_custom_btn
            .set_active(st.puzzle_mode == PuzzleMode::Custom);
        self.puzzle_range_box
            .set_visible(st.puzzle_mode == PuzzleMode::Custom);
        if self.puzzle_min_spin.value().round() as i64 != st.puzzle_min_rating {
            self.puzzle_min_spin.set_value(st.puzzle_min_rating as f64);
        }
        if self.puzzle_max_spin.value().round() as i64 != st.puzzle_max_rating {
            self.puzzle_max_spin.set_value(st.puzzle_max_rating as f64);
        }

        let themes_lbl = st.puzzle_themes_button_label();
        if self.puzzle_themes_btn.label().as_deref() != Some(themes_lbl.as_str()) {
            self.puzzle_themes_btn.set_label(&themes_lbl);
        }
        self.puzzle_themes_btn
            .set_tooltip_text(Some(&st.puzzle_themes_tooltip()));
        for (key, chk) in &self.puzzle_theme_checks {
            let want = st.has_puzzle_theme(key);
            if chk.is_active() != want {
                chk.set_active(want);
            }
        }
        self.puzzle_themes_clear_btn
            .set_sensitive(!st.puzzle_themes.is_empty());

        let daily_lbl = if st.puzzle_profile.is_daily_solved_today() {
            "Daily ✓"
        } else {
            "Daily Puzzle"
        };
        if self.puzzle_daily_btn.label().as_deref() != Some(daily_lbl) {
            self.puzzle_daily_btn.set_label(daily_lbl);
        }
        self.puzzle_refresh_btn.set_sensitive(!st.puzzle_loading);
        self.puzzle_daily_btn.set_sensitive(!st.puzzle_loading);
        self.puzzle_pack_btn.set_sensitive(!job_busy);

        // 2. Profile KPIs
        self.puzzle_rating_val
            .set_label(&st.puzzle_profile.rounded_rating().to_string());
        self.puzzle_streak_val
            .set_label(&st.puzzle_profile.streak.to_string());
        self.puzzle_streak_val.set_tooltip_text(Some(&format!(
            "Current streak: {} · Best streak: {}",
            st.puzzle_profile.streak, st.puzzle_profile.best_streak
        )));
        self.puzzle_solved_val.set_label(&format!(
            "{} / {}",
            st.puzzle_profile.solved,
            st.puzzle_profile.total_attempts()
        ));

        let delta = st.active_puzzle.as_ref().and_then(|ap| match ap.phase {
            PuzzlePhase::Solved {
                rated: true,
                rating_delta,
            }
            | PuzzlePhase::Failed {
                rated: true,
                rating_delta,
                ..
            }
            | PuzzlePhase::Revealed {
                rated: true,
                rating_delta,
            } if rating_delta != 0 => Some(rating_delta),
            _ => None,
        });
        self.puzzle_delta_lbl.remove_css_class("grade-best");
        self.puzzle_delta_lbl.remove_css_class("grade-blunder");
        if let Some(d) = delta {
            let text = if d > 0 {
                format!("+{d}")
            } else {
                format!("{d}")
            };
            self.puzzle_delta_lbl.set_label(&text);
            self.puzzle_delta_lbl
                .add_css_class(if d > 0 { "grade-best" } else { "grade-blunder" });
            self.puzzle_delta_lbl.set_visible(true);
        } else {
            self.puzzle_delta_lbl.set_visible(false);
        }

        // 3. Active puzzle board + side panel
        clear_flowbox(&self.puzzle_themes_flow);
        let Some(ref ap) = st.active_puzzle else {
            let key = (None, 0, None, chess::START_FEN.to_string(), 0, false);
            let changed = {
                let mut prev = self.last_puzzle_key.borrow_mut();
                if *prev != key {
                    *prev = key;
                    true
                } else {
                    false
                }
            };
            let bs = chess::board_state(chess::START_FEN).expect("START_FEN");
            self.puzzle_board.update(changed, |m| {
                m.fen = bs.fen.clone();
                m.turn = bs.turn.clone();
                m.in_check = bs.check;
                m.legal_moves = bs.legal_moves;
                m.orientation = Orientation::White;
                if changed {
                    m.interaction = BoardInteraction::default();
                }
                m.palette = palette.clone();
                m.preset = config.board_preset;
                m.piece_set = config.piece_set;
                m.wood_grain = config.wood_grain;
                m.coords = config.coords;
                m.show_eval_bar = false;
                m.eval_score = None;
                m.engine_arrow = None;
                m.input_locked = true;
            });

            self.puzzle_kicker_lbl.set_label("LICHESS PUZZLES");
            self.puzzle_meta_lbl.set_label(if st.puzzle_pack.total > 0 {
                "Choose Offline or Live API, pick themes, and solve."
            } else {
                "Works live via Lichess API, or download an Offline Pack for instant rating & theme filtering."
            });
            if st.puzzle_loading {
                self.puzzle_prompt_lbl.set_label("Loading puzzle…");
                self.puzzle_verdict_box.set_visible(false);
            } else if let Some(ref err) = st.puzzle_error {
                self.puzzle_prompt_lbl.set_label("Could not load puzzle");
                self.puzzle_verdict_box.set_visible(true);
                self.puzzle_verdict_title.remove_css_class("grade-best");
                self.puzzle_verdict_title.add_css_class("grade-blunder");
                self.puzzle_verdict_title.set_label("Load error");
                self.puzzle_verdict_body.set_label(err);
                self.puzzle_verdict_line.set_visible(false);
            } else {
                self.puzzle_prompt_lbl
                    .set_label("Ready for your next Lichess puzzle.");
                self.puzzle_verdict_box.set_visible(false);
            }
            self.puzzle_themes_flow.set_visible(false);
            self.puzzle_sol_row.set_visible(false);
            self.puzzle_retry_btn.set_visible(false);
            self.puzzle_replay_btn.set_visible(false);
            self.puzzle_next_btn.set_visible(!st.puzzle_loading);
            self.puzzle_next_btn.set_label("Load puzzle →");
            self.puzzle_hint_btn.set_visible(false);
            self.puzzle_reveal_btn.set_visible(false);
            self.puzzle_study_btn.set_sensitive(false);
            return;
        };

        let fen = ap.display_fen().to_string();
        let bs = chess::board_state(&fen).unwrap_or_else(|_| ap.board_state.clone());
        let complete = ap.is_complete();
        let key = (
            Some(ap.puzzle.id.clone()),
            ap.step,
            ap.solution_cursor,
            fen.clone(),
            ap.interaction.highlights.len(),
            complete,
        );
        let pos_changed = {
            let mut prev = self.last_puzzle_key.borrow_mut();
            if *prev != key {
                *prev = key;
                true
            } else {
                false
            }
        };
        let locked = st.puzzle_loading || ap.phase != PuzzlePhase::Solving;
        let display_last = ap.display_last_move().and_then(parse_uci_squares);
        self.puzzle_board.update(pos_changed, |m| {
            m.fen = fen;
            m.turn = bs.turn.clone();
            m.in_check = bs.check;
            m.legal_moves = bs.legal_moves;
            m.orientation = ap.orientation();
            if pos_changed {
                let mut inter = ap.interaction.clone();
                inter.last_move = display_last;
                m.interaction = inter;
            }
            m.palette = palette.clone();
            m.preset = config.board_preset;
            m.piece_set = config.piece_set;
            m.wood_grain = config.wood_grain;
            m.coords = config.coords;
            m.show_eval_bar = false;
            m.eval_score = None;
            m.engine_arrow = None;
            m.input_locked = locked;
        });

        let side_word = ap.solver_side_label();
        let kicker = if let Some(ref d) = ap.puzzle.daily_date
            && ap.is_daily
        {
            format!("DAILY PUZZLE · {d} · {} TO MOVE", side_word.to_uppercase())
        } else {
            format!(
                "LICHESS PUZZLE #{} · {} TO MOVE",
                ap.puzzle.id,
                side_word.to_uppercase()
            )
        };
        self.puzzle_kicker_lbl.set_label(&kicker);

        let show_spoilers = complete || matches!(ap.phase, PuzzlePhase::Failed { .. });
        let mode_word = if ap.rated && !ap.hint_used {
            "Rated"
        } else if ap.hint_used {
            "Hint used · Unrated"
        } else {
            "Practice · Unrated"
        };
        let meta = if show_spoilers || !ap.rated {
            if ap.puzzle.plays > 0 {
                format!(
                    "{mode_word} · Rating {} · {} plays",
                    ap.puzzle.rating, ap.puzzle.plays
                )
            } else {
                format!("{mode_word} · Rating {}", ap.puzzle.rating)
            }
        } else {
            format!("{mode_word} · Puzzle rating revealed on completion")
        };
        self.puzzle_meta_lbl.set_label(&meta);

        self.puzzle_verdict_title.remove_css_class("grade-best");
        self.puzzle_verdict_title.remove_css_class("grade-blunder");
        match &ap.phase {
            PuzzlePhase::Solving => {
                if st.puzzle_loading {
                    self.puzzle_prompt_lbl.set_label("Loading next puzzle…");
                } else if ap.step > 0 {
                    self.puzzle_prompt_lbl
                        .set_label("Good move! Keep the sequence going.");
                } else {
                    self.puzzle_prompt_lbl
                        .set_label(&format!("Find the best move for {side_word}."));
                }
                if let Some(ref err) = st.puzzle_error {
                    self.puzzle_verdict_box.set_visible(true);
                    self.puzzle_verdict_title.add_css_class("grade-blunder");
                    self.puzzle_verdict_title.set_label("Network notice");
                    self.puzzle_verdict_body.set_label(err);
                    self.puzzle_verdict_line.set_visible(false);
                } else {
                    self.puzzle_verdict_box.set_visible(false);
                }
            }
            PuzzlePhase::WaitingReply => {
                self.puzzle_prompt_lbl
                    .set_label("Good move! Opponent responding…");
                self.puzzle_verdict_box.set_visible(false);
            }
            PuzzlePhase::Failed {
                wrong_san,
                rated,
                rating_delta,
            } => {
                self.puzzle_prompt_lbl.set_label("Not quite");
                self.puzzle_verdict_box.set_visible(true);
                self.puzzle_verdict_title.add_css_class("grade-blunder");
                let suffix = if *rated && *rating_delta != 0 {
                    format!(" ({rating_delta})")
                } else {
                    String::new()
                };
                self.puzzle_verdict_title
                    .set_label(&format!("{wrong_san} isn't the best move{suffix}"));
                self.puzzle_verdict_body.set_label(
                    "Try another idea on the board, ask for a hint, or show the full solution.",
                );
                self.puzzle_verdict_line.set_visible(false);
            }
            PuzzlePhase::Solved {
                rated,
                rating_delta,
            } => {
                self.puzzle_prompt_lbl.set_label("Solved!");
                self.puzzle_verdict_box.set_visible(true);
                self.puzzle_verdict_title.add_css_class("grade-best");
                let suffix = if *rated && *rating_delta > 0 {
                    format!(" (+{rating_delta})")
                } else if *rated && *rating_delta < 0 {
                    format!(" ({rating_delta})")
                } else {
                    String::new()
                };
                self.puzzle_verdict_title
                    .set_label(&format!("Puzzle complete{suffix}"));
                self.puzzle_verdict_body.set_label(if *rated {
                    "Clean solve — rating and streak updated."
                } else {
                    "Solved in practice mode."
                });
                self.puzzle_verdict_line
                    .set_label(&format!("Line: {}", ap.solution_san_text()));
                self.puzzle_verdict_line.set_visible(true);
            }
            PuzzlePhase::Revealed {
                rated,
                rating_delta,
            } => {
                self.puzzle_prompt_lbl.set_label("Solution revealed");
                self.puzzle_verdict_box.set_visible(true);
                self.puzzle_verdict_title.add_css_class("grade-blunder");
                let suffix = if *rated && *rating_delta != 0 {
                    format!(" ({rating_delta})")
                } else {
                    String::new()
                };
                self.puzzle_verdict_title
                    .set_label(&format!("Winning sequence{suffix}"));
                self.puzzle_verdict_body
                    .set_label("Step through the moves below or open in Study to inspect lines.");
                self.puzzle_verdict_line
                    .set_label(&format!("Line: {}", ap.solution_san_text()));
                self.puzzle_verdict_line.set_visible(true);
            }
        }

        // Theme pills (revealed once the puzzle is finished or missed so they never spoil solving)
        if show_spoilers && !ap.puzzle.themes.is_empty() {
            for t in ap.puzzle.themes.iter().take(6) {
                let pill = gtk::Label::builder()
                    .label(puzzles::theme_label(t))
                    .css_classes(["caption", "chess-pill"])
                    .build();
                self.puzzle_themes_flow.insert(&pill, -1);
            }
            self.puzzle_themes_flow.set_visible(true);
        } else {
            self.puzzle_themes_flow.set_visible(false);
        }

        // Solution stepper
        let total_plies = ap.solution_frames.len().saturating_sub(1);
        if complete && total_plies > 0 {
            let cur = ap.solution_cursor.unwrap_or(total_plies).min(total_plies);
            self.puzzle_sol_lbl
                .set_label(&format!("Step solution ({cur}/{total_plies})"));
            self.puzzle_sol_row.set_visible(true);
        } else {
            self.puzzle_sol_row.set_visible(false);
        }

        let is_failed = matches!(ap.phase, PuzzlePhase::Failed { .. });
        let is_solving = ap.phase == PuzzlePhase::Solving;
        self.puzzle_retry_btn.set_visible(is_failed);
        self.puzzle_replay_btn.set_visible(complete);
        self.puzzle_next_btn.set_label("Next puzzle →");
        self.puzzle_next_btn.set_visible(complete || is_failed);
        self.puzzle_next_btn.set_sensitive(!st.puzzle_loading);
        self.puzzle_hint_btn.set_visible(is_solving);
        self.puzzle_hint_btn.set_sensitive(!st.puzzle_loading);
        self.puzzle_reveal_btn.set_visible(is_solving || is_failed);
        self.puzzle_study_btn.set_sensitive(true);
    }

    fn render_master(
        &self,
        st: &TrainState,
        databases: &[(String, u64)],
        config: &AppConfig,
        palette: &OmarchyPalette,
        has_whisper: bool,
    ) {
        if let Some(ref s) = st.active_master {
            self.master_stack.set_visible_child_name("active");
            let fen = s.display_fen().to_string();
            let phase_tag = match &s.phase {
                MasterPhase::Choosing => "choose",
                MasterPhase::Explaining { .. } => "explain",
                MasterPhase::Revealed => "reveal",
                MasterPhase::Complete => "done",
            };
            let key = (
                Some(s.id.clone()),
                s.cursor,
                phase_tag.to_string(),
                fen.clone(),
            );
            let pos_changed = {
                let mut prev = self.last_master_key.borrow_mut();
                if *prev != key {
                    *prev = key;
                    true
                } else {
                    false
                }
            };
            self.master_board.update(pos_changed, |m| {
                m.fen = fen;
                m.turn = s.board_state.turn.clone();
                m.in_check = s.board_state.check;
                m.legal_moves = s.board_state.legal_moves.clone();
                m.orientation = s.orientation();
                if pos_changed {
                    m.interaction = s.interaction.clone();
                }
                m.palette = palette.clone();
                m.preset = config.board_preset;
                m.piece_set = config.piece_set;
                m.wood_grain = config.wood_grain;
                m.coords = config.coords;
                m.show_eval_bar = false;
                m.engine_arrow = None;
                m.input_locked = !matches!(s.phase, MasterPhase::Choosing) || s.seconds_left > 0;
            });

            self.master_header_lbl.set_label(&format!(
                "MOVE {} · {}/{} MATCHED",
                s.current_move_number(),
                s.matched_count(),
                s.entries.len()
            ));
            self.master_title_lbl.set_label(&format!(
                "{} · Playing {}",
                s.title,
                if s.side == "black" { "Black" } else { "White" }
            ));
            self.update_timer_label(s.seconds_left);
            self.update_meter(
                st.recording_active,
                st.recording_level,
                st.recording_secs,
                palette,
            );

            match &s.phase {
                MasterPhase::Choosing => {
                    let locked_thinking = s.is_thinking_locked();
                    if locked_thinking {
                        if s.entries.is_empty()
                            && let Some(ref intro) = s.intro_opponent_move
                        {
                            self.master_status_lbl.set_label(&format!(
                                "Opponent played {intro} — calculate before moving"
                            ));
                        } else {
                            self.master_status_lbl
                                .set_label("Thinking time — calculate before moving");
                        }
                    } else if s.has_explanation() {
                        self.master_status_lbl
                            .set_label("Choose a different move (your explanation is kept)");
                    } else if s.entries.is_empty()
                        && let Some(ref intro) = s.intro_opponent_move
                    {
                        self.master_status_lbl
                            .set_label(&format!("Opponent played {intro} — choose your move"));
                    } else {
                        self.master_status_lbl
                            .set_label("Choose your move on the board");
                    }
                    self.master_think_card.set_visible(locked_thinking);
                    self.master_explain_box.set_visible(false);
                    self.master_result_box.set_visible(false);
                    self.master_next_btn.set_visible(false);
                    self.master_finish_btn.set_visible(!s.entries.is_empty());
                }
                MasterPhase::Explaining { guess_san, .. } => {
                    self.master_think_card.set_visible(false);
                    self.master_status_lbl.set_label("Explain your move");
                    self.master_explain_box.set_visible(true);
                    self.master_guess_lbl
                        .set_label(&format!("Candidate: {guess_san}"));
                    self.master_undo_btn
                        .set_sensitive(!st.recording_active && !s.checking_eval);
                    let buf = self.master_note_view.buffer();
                    let cur_text = buf
                        .text(&buf.start_iter(), &buf.end_iter(), false)
                        .to_string();
                    if (pos_changed || !self.master_note_view.has_focus())
                        && cur_text != s.pending_note
                    {
                        buf.set_text(&s.pending_note);
                    }
                    let visible_text = if self.master_note_view.has_focus() && !pos_changed {
                        cur_text
                    } else {
                        s.pending_note.clone()
                    };
                    self.master_note_placeholder
                        .set_visible(visible_text.is_empty());
                    let has_note = !visible_text.trim().is_empty();
                    self.master_note_clear_btn.set_sensitive(has_note);
                    if has_note {
                        self.master_note_clear_btn
                            .add_css_class("destructive-action");
                    } else {
                        self.master_note_clear_btn
                            .remove_css_class("destructive-action");
                    }
                    self.rec_btn.set_label(if st.recording_active {
                        "■ Stop"
                    } else {
                        "● Record"
                    });
                    if st.recording_active {
                        self.rec_btn.add_css_class("destructive-action");
                    } else {
                        self.rec_btn.remove_css_class("destructive-action");
                    }
                    self.rec_btn
                        .set_sensitive(config.record_audio || st.recording_active);
                    if let Some(ref audio) = s.pending_audio {
                        self.audio_chip_box.set_visible(true);
                        self.audio_chip_lbl
                            .set_label(&format!("Voice note · {:.1}s", audio.duration_secs));
                        let busy_tr = st.transcribing_id.as_deref() == Some(&audio.recording_id);
                        self.audio_transcribe_btn
                            .set_visible(has_whisper && audio.transcript.is_none());
                        self.audio_transcribe_btn.set_sensitive(!busy_tr);
                        self.audio_transcribe_btn.set_label(if busy_tr {
                            "Transcribing…"
                        } else {
                            "Transcribe"
                        });
                        if let Some(ref tr) = audio.transcript {
                            self.audio_transcript_lbl.set_label(tr);
                            self.audio_transcript_lbl.set_visible(true);
                        } else {
                            self.audio_transcript_lbl.set_visible(false);
                        }
                    } else {
                        self.audio_chip_box.set_visible(false);
                    }
                    let has_explanation = has_note || s.pending_audio.is_some();
                    let can_reveal = has_explanation && !st.recording_active && !s.checking_eval;
                    self.master_reveal_btn.set_sensitive(can_reveal);
                    if can_reveal {
                        self.master_reveal_btn.add_css_class("suggested-action");
                    } else {
                        self.master_reveal_btn.remove_css_class("suggested-action");
                    }
                    self.master_reveal_btn.set_label(if s.checking_eval {
                        "Checking with Stockfish…"
                    } else if !has_explanation {
                        "Explain via text or audio to reveal"
                    } else {
                        "Reveal master move"
                    });
                    self.master_reveal_btn
                        .set_tooltip_text(Some(if st.recording_active {
                            "Stop recording before revealing the master move"
                        } else if !has_explanation {
                            "Write a note or record a voice explanation before revealing"
                        } else {
                            "Reveal the master move and compare your idea"
                        }));
                    self.master_result_box.set_visible(false);
                    self.master_next_btn.set_visible(false);
                    self.master_finish_btn.set_visible(false);
                }
                MasterPhase::Revealed => {
                    self.master_think_card.set_visible(false);
                    self.master_explain_box.set_visible(false);
                    if let Some(last) = s.entries.last() {
                        self.master_status_lbl.set_label(if last.matched_master {
                            "Matched the master!"
                        } else {
                            "Different choice"
                        });
                        self.master_result_box.set_visible(true);
                        self.master_result_title.remove_css_class("grade-best");
                        self.master_result_title.remove_css_class("grade-great");
                        self.master_result_title
                            .add_css_class(if last.matched_master {
                                "grade-best"
                            } else {
                                "grade-great"
                            });
                        self.master_result_title.set_label(&format!(
                            "{} You: {} · Master: {}",
                            last.move_label, last.played_san, last.master_san
                        ));
                        let mut bits = Vec::new();
                        if !last.note.is_empty() {
                            bits.push(format!("Note: {}", last.note));
                        }
                        if let Some(ref a) = last.audio {
                            if let Some(ref tr) = a.transcript {
                                bits.push(format!("Voice: {tr}"));
                            } else {
                                bits.push(format!("Voice note saved ({:.1}s)", a.duration_secs));
                            }
                        }
                        self.master_result_detail.set_label(&bits.join("\n"));
                        self.master_result_detail.set_visible(!bits.is_empty());
                        self.master_result_eval.set_label(&last.eval_note);
                        self.master_result_eval
                            .set_visible(!last.eval_note.is_empty());
                    }
                    self.master_next_btn.set_visible(true);
                    self.master_finish_btn.set_visible(true);
                }
                MasterPhase::Complete => {
                    self.master_think_card.set_visible(false);
                    self.master_status_lbl.set_label(&format!(
                        "Session complete · {}/{} matched",
                        s.matched_count(),
                        s.entries.len()
                    ));
                    self.master_explain_box.set_visible(false);
                    self.master_result_box.set_visible(false);
                    self.master_next_btn.set_visible(false);
                    self.master_finish_btn.set_visible(true);
                }
            }
            return;
        }

        // Picker view — ensure board is cleanly unlocked & stale session state cleared on exit
        *self.last_master_key.borrow_mut() = (None, 0, String::new(), String::new());
        self.master_think_card.set_visible(false);
        self.master_board.update(true, |m| {
            m.input_locked = false;
            m.interaction = BoardInteraction::default();
        });
        self.master_stack.set_visible_child_name("picker");
        if let Some((ref rec, ref title)) = st.resumable_session {
            self.resume_card.set_visible(true);
            let done_n: usize = serde_json::from_str::<Vec<serde_json::Value>>(&rec.review_json)
                .map(|v| v.len())
                .unwrap_or(0);
            let move_word = if done_n == 1 { "move" } else { "moves" };
            self.resume_sub_lbl.set_label(&format!(
                "{title} · {} · ply {} · {done_n} {move_word} graded",
                if rec.side == "black" {
                    "Black"
                } else {
                    "White"
                },
                rec.cursor
            ));
        } else {
            self.resume_card.set_visible(false);
        }

        let (labels, idx) = {
            let mut names = self.picker_db_names.borrow_mut();
            names.clear();
            if databases.is_empty() {
                (vec!["No database (import PGN)".into()], 0u32)
            } else {
                let labels: Vec<String> = databases
                    .iter()
                    .map(|(n, c)| {
                        names.push(n.clone());
                        format!("{n} ({c})")
                    })
                    .collect();
                let idx = st
                    .picker_db
                    .as_deref()
                    .and_then(|cur| names.iter().position(|n| n == cur))
                    .unwrap_or(0) as u32;
                (labels, idx)
            }
        };
        if *self.picker_db_labels.borrow() != labels {
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            self.picker_db_dropdown
                .set_model(Some(&gtk::StringList::new(&refs)));
            *self.picker_db_labels.borrow_mut() = labels;
        }
        if self.picker_db_dropdown.selected() != idx {
            self.picker_db_dropdown.set_selected(idx);
        }
        self.picker_db_dropdown.set_sensitive(!databases.is_empty());

        self.picker_winner_btn.set_active(
            st.picker_side == "winner" || (st.picker_side != "white" && st.picker_side != "black"),
        );
        self.picker_white_btn.set_active(st.picker_side == "white");
        self.picker_black_btn.set_active(st.picker_side == "black");

        let pos_filtered = st.picker_position.is_filtered();
        self.picker_start_move_box.set_visible(!pos_filtered);
        self.picker_from_pos_pill.set_visible(pos_filtered);
        if self.picker_move_spin.value().round() as u32 != st.picker_start_move {
            self.picker_move_spin
                .set_value(f64::from(st.picker_start_move));
        }
        if self.picker_sec_spin.value().round() as u64 != st.picker_seconds {
            self.picker_sec_spin.set_value(st.picker_seconds as f64);
        }
        if self.picker_search.text().as_str() != st.picker_query {
            self.picker_search.set_text(&st.picker_query);
        }
        self.picker_pos_toggle.set_active(st.picker_position_open);
        self.picker_pos_col.set_visible(st.picker_position_open);
        let opening_lbl = st
            .picker_opening
            .as_ref()
            .map(|o| o.name.as_str())
            .unwrap_or("All openings");
        if self.picker_opening_btn.label().as_deref() != Some(opening_lbl) {
            self.picker_opening_btn.set_label(opening_lbl);
        }
        self.picker_random_btn
            .set_sensitive(!st.picker_games.is_empty() && !st.picker_loading);

        // Active filter chips (Position + Opening)
        clear_flowbox(&self.picker_chips_box);
        let mut chip_count = 0usize;
        if pos_filtered {
            chip_count += 1;
            let btn = gtk::Button::builder()
                .label(format!("{} ×", st.picker_position.chip_label()))
                .can_focus(false)
                .css_classes(["flat", "chess-chip"])
                .tooltip_text("Click to clear position filter")
                .build();
            let cb = Rc::clone(&self.on_action);
            btn.connect_clicked(move |_| cb(TrainAction::PickerPositionReset));
            self.picker_chips_box.insert(&btn, -1);
        }
        if let Some(ref op) = st.picker_opening {
            chip_count += 1;
            let eco_tag = if op.eco_from == op.eco_to {
                op.eco_from.clone()
            } else {
                format!("{}–{}", op.eco_from, op.eco_to)
            };
            let btn = gtk::Button::builder()
                .label(format!("Opening: {} ({eco_tag}) ×", op.name))
                .can_focus(false)
                .css_classes(["flat", "chess-chip"])
                .tooltip_text("Click to clear opening filter")
                .build();
            let cb = Rc::clone(&self.on_action);
            btn.connect_clicked(move |_| cb(TrainAction::PickerSetOpening(None)));
            self.picker_chips_box.insert(&btn, -1);
        }
        if chip_count > 1 {
            let clear = gtk::Button::builder()
                .label("Clear all")
                .can_focus(false)
                .css_classes(["flat", "caption"])
                .build();
            let cb = Rc::clone(&self.on_action);
            clear.connect_clicked(move |_| cb(TrainAction::PickerClearFilters));
            self.picker_chips_box.insert(&clear, -1);
        }
        self.picker_chips_box.set_visible(chip_count > 0);

        // Sync inline position mini-board when open
        if st.picker_position_open {
            let pp = &st.picker_position;
            let pfen = pp.current_fen().to_string();
            let pkey = (pp.current_node, pfen.clone(), pp.orientation);
            let pos_changed = {
                let mut prev = self.last_picker_pos_key.borrow_mut();
                if *prev != pkey {
                    *prev = pkey;
                    true
                } else {
                    false
                }
            };
            self.picker_board.update(pos_changed, |m| {
                m.fen = pfen;
                m.turn = pp.board_state.turn.clone();
                m.in_check = pp.board_state.check;
                m.legal_moves = pp.board_state.legal_moves.clone();
                m.orientation = pp.orientation;
                if pos_changed {
                    m.interaction = pp.interaction.clone();
                }
                m.palette = palette.clone();
                m.preset = config.board_preset;
                m.piece_set = config.piece_set;
                m.wood_grain = config.wood_grain;
                m.coords = config.coords;
                m.show_eval_bar = false;
                m.eval_score = None;
                m.engine_arrow = None;
                m.input_locked = false;
            });
            self.picker_pos_opening_lbl.set_label(&pp.opening_label());
            let line_txt = pp.line_san();
            self.picker_pos_line_lbl.set_label(&line_txt);
            self.picker_pos_line_lbl.set_visible(!line_txt.is_empty());
            self.picker_pos_back_btn.set_sensitive(pp.can_step_back());
            self.picker_pos_fwd_btn.set_sensitive(pp.can_step_forward());
            self.picker_pos_reset_btn.set_sensitive(pp.is_filtered());
        }

        // Dynamic picker list header
        let hdr_text = if st.picker_loading {
            "SEARCHING MATCHING GAMES…".to_string()
        } else if pos_filtered {
            format!(
                "{} MATCHING GAMES · STARTS AT FILTERED POSITION",
                st.picker_total
            )
        } else if st.picker_total > 0 {
            format!(
                "{} MATCHING GAMES · PICK ONE OR CLICK RANDOM GAME",
                st.picker_total
            )
        } else {
            "PICK A GAME TO START — SESSION PERSISTS AUTOMATICALLY IN SQLITE".to_string()
        };
        self.picker_header_lbl.set_label(&hdr_text);

        clear_box(&self.picker_rows_box);
        if st.picker_loading && st.picker_games.is_empty() {
            self.picker_rows_box.append(
                &gtk::Label::builder()
                    .label("Searching database…")
                    .halign(gtk::Align::Center)
                    .margin_top(42)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            return;
        }
        if st.picker_games.is_empty() {
            let empty_msg = if databases.is_empty() {
                "Import a PGN database or connect Chess.com in the Games hub to practise Guess the Move."
            } else if pos_filtered
                || st.picker_opening.is_some()
                || !st.picker_query.trim().is_empty()
            {
                "No games match the current position or opening filter — take back a move or clear filters."
            } else {
                "No games with at least 6 moves in this database."
            };
            self.picker_rows_box.append(
                &gtk::Label::builder()
                    .label(empty_msg)
                    .wrap(true)
                    .halign(gtk::Align::Center)
                    .margin_top(42)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            return;
        }
        for g in &st.picker_games {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let left_col = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .hexpand(true)
                .build();
            left_col.append(
                &gtk::Label::builder()
                    .label(format!("{} – {}", g.white, g.black))
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            let opening_sub = if !g.opening.trim().is_empty() {
                if !g.eco.is_empty() {
                    format!("{} · {}", g.eco, g.opening.trim())
                } else {
                    g.opening.trim().to_string()
                }
            } else if !g.eco.is_empty() {
                g.eco.clone()
            } else {
                String::new()
            };
            if !opening_sub.is_empty() {
                left_col.append(
                    &gtk::Label::builder()
                        .label(&opening_sub)
                        .xalign(0.0)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .css_classes(["caption", "dim-label"])
                        .build(),
                );
            }
            line.append(&left_col);
            let res = if g.result == "1/2-1/2" {
                "½-½"
            } else {
                g.result.as_str()
            };
            let year = g.date.get(..4).unwrap_or("");
            let meta_lbl = if !year.is_empty() && year != "????" {
                format!("{res} · {} moves · {year}", g.plies.div_ceil(2))
            } else {
                format!("{res} · {} moves", g.plies.div_ceil(2))
            };
            line.append(
                &gtk::Label::builder()
                    .label(meta_lbl)
                    .valign(gtk::Align::Center)
                    .css_classes(["caption", "dim-label", "tabular-nums"])
                    .build(),
            );
            line.append(&gtk::Image::from_icon_name("media-playback-start-symbolic"));
            let btn = gtk::Button::builder()
                .child(&line)
                .can_focus(false)
                .css_classes(["flat", "chess-row-btn"])
                .build();
            let gid = g.id;
            let node = g.node;
            let cb = Rc::clone(&self.on_action);
            btn.connect_clicked(move |_| cb(TrainAction::MasterStartGame { game_id: gid, node }));
            self.picker_rows_box.append(&btn);
        }
    }

    fn render_history(&self, st: &TrainState, has_whisper: bool) {
        clear_box(&self.history_list_box);
        clear_box(&self.history_detail_box);

        if st.reviews.is_empty() {
            self.history_list_box.append(
                &gtk::Label::builder()
                    .label("No completed sessions yet.")
                    .halign(gtk::Align::Center)
                    .margin_top(28)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            self.history_detail_box.append(
                &gtk::Label::builder()
                    .label("Complete a Guess the Move session to replay voice notes, transcribe them with Superwhisper or whisper-cli, and export annotated PGNs.")
                    .wrap(true)
                    .halign(gtk::Align::Center)
                    .margin_top(60)
                    .css_classes(["dim-label"])
                    .build(),
            );
            return;
        }

        for r in &st.reviews {
            let inner = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(3)
                .build();
            inner.append(
                &gtk::Label::builder()
                    .label(&r.title)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["heading"])
                    .build(),
            );
            let audio_txt = if r.audio_count > 0 {
                format!(" · {} voice", r.audio_count)
            } else {
                String::new()
            };
            inner.append(
                &gtk::Label::builder()
                    .label(format!(
                        "{} · {}/{} matched{audio_txt}",
                        r.date_label(),
                        r.matched,
                        r.total
                    ))
                    .xalign(0.0)
                    .css_classes(["caption", "dim-label", "tabular-nums"])
                    .build(),
            );
            let mut cls = vec!["flat", "chess-key-moment"];
            if st.selected_review_id.as_deref() == Some(r.id.as_str()) {
                cls.push("move-current");
            }
            let btn = gtk::Button::builder()
                .child(&inner)
                .can_focus(false)
                .css_classes(cls)
                .build();
            let id = r.id.clone();
            let cb = Rc::clone(&self.on_action);
            btn.connect_clicked(move |_| cb(TrainAction::HistorySelect(id.clone())));
            self.history_list_box.append(&btn);
        }

        let Some(sel) = st.selected_review().or_else(|| st.reviews.first()) else {
            return;
        };
        let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let tc = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .build();
        tc.append(
            &gtk::Label::builder()
                .label(&sel.title)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["title-4"])
                .build(),
        );
        tc.append(
            &gtk::Label::builder()
                .label(format!(
                    "{} · Playing {} · {}/{} matched master",
                    sel.date_label(),
                    if sel.side == "black" {
                        "Black"
                    } else {
                        "White"
                    },
                    sel.matched,
                    sel.total
                ))
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "dim-label", "tabular-nums"])
                .build(),
        );
        let export_btn = gtk::Button::builder()
            .label("Export annotated PGN…")
            .css_classes(["suggested-action"])
            .valign(gtk::Align::Center)
            .build();
        {
            let id = sel.id.clone();
            let cb = Rc::clone(&self.on_action);
            export_btn.connect_clicked(move |_| cb(TrainAction::HistoryExportPgn(id.clone())));
        }
        let del_btn = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete session")
            .css_classes(["flat", "destructive-action"])
            .valign(gtk::Align::Center)
            .build();
        {
            let id = sel.id.clone();
            let cb = Rc::clone(&self.on_action);
            del_btn.connect_clicked(move |_| cb(TrainAction::HistoryDelete(id.clone())));
        }
        hdr.append(&tc);
        hdr.append(&export_btn);
        hdr.append(&del_btn);
        self.history_detail_box.append(&hdr);
        self.history_detail_box
            .append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        for e in &sel.entries {
            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .css_classes(["chess-stat-card"])
                .build();
            let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            top.append(
                &gtk::Label::builder()
                    .label(format!(
                        "{} Played {} · Master {}",
                        e.move_label, e.played_san, e.master_san
                    ))
                    .xalign(0.0)
                    .hexpand(true)
                    .css_classes(["heading", "tabular-nums"])
                    .build(),
            );
            top.append(
                &gtk::Label::builder()
                    .label(if e.matched_master { "Match" } else { "Alt" })
                    .css_classes([
                        "caption",
                        "chess-pill",
                        if e.matched_master {
                            "grade-best"
                        } else {
                            "grade-great"
                        },
                    ])
                    .build(),
            );
            card.append(&top);
            if !e.eval_note.is_empty() {
                card.append(
                    &gtk::Label::builder()
                        .label(&e.eval_note)
                        .xalign(0.0)
                        .css_classes(["caption", "dim-label", "tabular-nums"])
                        .build(),
                );
            }
            if !e.note.is_empty() {
                card.append(
                    &gtk::Label::builder()
                        .label(&e.note)
                        .xalign(0.0)
                        .wrap(true)
                        .css_classes(["caption"])
                        .build(),
                );
            }
            if let Some(ref a) = e.audio {
                let arow = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let play = gtk::Button::builder()
                    .label(format!("▶ Voice ({:.1}s)", a.duration_secs))
                    .css_classes(["flat", "chess-example-pill"])
                    .build();
                {
                    let rid = a.recording_id.clone();
                    let cb = Rc::clone(&self.on_action);
                    play.connect_clicked(move |_| cb(TrainAction::HistoryPlayAudio(rid.clone())));
                }
                arow.append(&play);
                if has_whisper && a.transcript.is_none() {
                    let busy = st.transcribing_id.as_deref() == Some(a.recording_id.as_str());
                    let tr_btn = gtk::Button::builder()
                        .label(if busy {
                            "Transcribing…"
                        } else {
                            "Transcribe"
                        })
                        .sensitive(!busy)
                        .css_classes(["flat", "caption"])
                        .build();
                    let rid = a.recording_id.clone();
                    let cb = Rc::clone(&self.on_action);
                    tr_btn.connect_clicked(move |_| {
                        cb(TrainAction::HistoryTranscribe {
                            recording_id: rid.clone(),
                        })
                    });
                    arow.append(&tr_btn);
                }
                card.append(&arow);
                if let Some(ref tr) = a.transcript {
                    card.append(
                        &gtk::Label::builder()
                            .label(format!("“{tr}”"))
                            .xalign(0.0)
                            .wrap(true)
                            .css_classes(["caption", "dim-label"])
                            .build(),
                    );
                }
            }
            self.history_detail_box.append(&card);
        }
    }
}

fn gym_mode_card(kicker: &str, desc: &str, stat1: &str, stat2: &str) -> gtk::Box {
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .css_classes(["chess-kpi-card"])
        .build();
    card.append(
        &gtk::Label::builder()
            .label(kicker)
            .xalign(0.0)
            .css_classes(["chess-section-label"])
            .build(),
    );
    card.append(
        &gtk::Label::builder()
            .label(desc)
            .xalign(0.0)
            .wrap(true)
            .css_classes(["body"])
            .build(),
    );
    card.append(
        &gtk::Label::builder()
            .label(stat1)
            .xalign(0.0)
            .margin_top(6)
            .css_classes(["heading", "tabular-nums"])
            .build(),
    );
    card.append(
        &gtk::Label::builder()
            .label(stat2)
            .xalign(0.0)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build(),
    );
    card
}

fn draw_rms_meter(
    cr: &cairo::Context,
    w: f64,
    h: f64,
    level: f32,
    active: bool,
    palette: &OmarchyPalette,
) {
    if w < 8.0 || h < 6.0 {
        return;
    }
    let tokens = palette.semantic();
    let (br, bg, bb) = tokens.surface_overlay.to_floats();
    cr.set_source_rgb(br, bg, bb);
    cr.rectangle(0.0, h * 0.25, w, h * 0.5);
    let _ = cr.fill();

    if active {
        let boosted = (f64::from(level) * 2.8).clamp(0.04, 1.0);
        let (ar, ag, ab) = tokens.accent.to_floats();
        cr.set_source_rgba(ar, ag, ab, 0.92);
        cr.rectangle(0.0, h * 0.22, w * boosted, h * 0.56);
        let _ = cr.fill();
    }
}

fn clear_box(box_: &gtk::Box) {
    while let Some(child) = box_.first_child() {
        box_.remove(&child);
    }
}

fn clear_flowbox(fb: &gtk::FlowBox) {
    while let Some(child) = fb.first_child() {
        fb.remove(&child);
    }
}
