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
use chess_core::chess;
use chess_state::{
    board::{BoardInteraction, Orientation},
    config::AppConfig,
    eval::EvalScore,
    games::ChesscomAccount,
    train::{MasterPhase, TrainState, TrainTab},
};
use chess_theme::OmarchyPalette;
use gtk4::{self as gtk, cairo};
use libadwaita as adw;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

type GymBoardKey = (Option<i64>, String, usize, Option<usize>, String);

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

    // Guess the Move
    PickerSelectDb(String),
    PickerSearchChanged(String),
    PickerSetSide(String),
    PickerSetStartMove(u32),
    PickerSetSeconds(u64),
    MasterStartGame(i64),
    MasterResumeSaved,
    MasterDiscardSaved,
    MasterGuessMove(String),
    MasterNoteChanged(String),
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
    tab_buttons: [(TrainTab, gtk::ToggleButton); 3],
    tab_stack: gtk::Stack,

    // ── Gym ──
    gym_stack: gtk::Stack,
    gym_acct_row: gtk::Box,
    gym_acct_dropdown: gtk::DropDown,
    gym_acct_ids: Rc<RefCell<Vec<i64>>>,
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

    // ── Guess the Move ──
    master_stack: gtk::Stack,
    resume_card: gtk::Box,
    resume_sub_lbl: gtk::Label,
    setup_card: gtk::Box,
    picker_db_dropdown: gtk::DropDown,
    picker_db_names: Rc<RefCell<Vec<String>>>,
    picker_search: gtk::SearchEntry,
    picker_white_btn: gtk::ToggleButton,
    picker_black_btn: gtk::ToggleButton,
    picker_move_spin: gtk::SpinButton,
    picker_sec_spin: gtk::SpinButton,
    picker_rows_box: gtk::Box,

    master_active_box: gtk::Box,
    master_board: BoardWidget,
    master_right_col: gtk::Box,
    master_header_lbl: gtk::Label,
    master_title_lbl: gtk::Label,
    master_timer_lbl: gtk::Label,
    master_status_lbl: gtk::Label,
    master_explain_box: gtk::Box,
    master_guess_lbl: gtk::Label,
    master_note_entry: gtk::Entry,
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
        let t_guess = mk_tab(TrainTab::GuessMove);
        let t_hist = mk_tab(TrainTab::History);
        t_guess.set_group(Some(&t_gym));
        t_hist.set_group(Some(&t_gym));
        syncing_ui.set(true);
        match initial.active_tab {
            TrainTab::Gym => t_gym.set_active(true),
            TrainTab::GuessMove => t_guess.set_active(true),
            TrainTab::History => t_hist.set_active(true),
        }
        syncing_ui.set(false);
        for b in [&t_gym, &t_guess, &t_hist] {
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
                    cb(TrainAction::GymSelectAccount(id));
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
            .margin_start(16)
            .margin_end(16)
            .margin_top(14)
            .margin_bottom(14)
            .vexpand(true)
            .build();
        let gym_mode_lbl = gtk::Label::builder()
            .label("TACTICS · White to move")
            .xalign(0.0)
            .css_classes(["chess-section-label"])
            .build();
        let gym_title_lbl = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label"])
            .build();
        let gym_prompt_lbl = gtk::Label::builder()
            .label("Find the strongest continuation.")
            .xalign(0.0)
            .wrap(true)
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
            .css_classes(["heading"])
            .build();
        let gym_verdict_body = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption"])
            .build();
        let gym_verdict_cont = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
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
        post_btns.append(&gym_replay_btn);
        post_btns.append(&gym_next_btn);

        let util_btns = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        let gym_restart_btn = gtk::Button::builder()
            .label("Restart")
            .css_classes(["flat"])
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            gym_restart_btn.connect_clicked(move |_| cb(TrainAction::GymRestart));
        }
        let gym_reveal_btn = gtk::Button::builder()
            .label("Reveal")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            gym_reveal_btn.connect_clicked(move |_| cb(TrainAction::GymReveal));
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
        let gym_home_btn = gtk::Button::builder()
            .label("← Gym home")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            gym_home_btn.connect_clicked(move |_| cb(TrainAction::GymExitToHome));
        }
        util_btns.append(&gym_home_btn);
        util_btns.append(&gtk::Box::builder().hexpand(true).build());
        util_btns.append(&gym_restart_btn);
        util_btns.append(&gym_reveal_btn);
        util_btns.append(&gym_retry_btn);
        util_btns.append(&gym_study_btn);

        gr.append(&gym_mode_lbl);
        gr.append(&gym_title_lbl);
        gr.append(&gym_prompt_lbl);
        gr.append(&gym_verdict_box);
        gr.append(&gym_sol_row);
        gr.append(&post_btns);
        gr.append(&gtk::Box::builder().vexpand(true).build());
        gr.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        gr.append(&util_btns);
        gym_right_col.append(&gr);
        gym_focus_box.append(&gym_right_col);
        gym_stack.add_named(&gym_focus_box, Some("focus"));
        tab_stack.add_named(&gym_stack, Some(TrainTab::Gym.id()));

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

        // Setup strip: DB + Side + Start move + Timer + Search
        let setup_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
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
                    cb(TrainAction::PickerSelectDb(n));
                }
            });
        }
        let side_grp = gtk::Box::builder().css_classes(["linked"]).build();
        let picker_white_btn = gtk::ToggleButton::builder().label("White").build();
        let picker_black_btn = gtk::ToggleButton::builder().label("Black").build();
        picker_black_btn.set_group(Some(&picker_white_btn));
        syncing_ui.set(true);
        picker_white_btn.set_active(true);
        syncing_ui.set(false);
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
        let picker_sec_spin = gtk::SpinButton::with_range(15.0, 600.0, 15.0);
        picker_sec_spin.set_value(initial.picker_seconds.max(15) as f64);
        picker_sec_spin.set_width_chars(4);
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            picker_sec_spin.connect_value_changed(move |sp| {
                if !g.get() {
                    cb(TrainAction::PickerSetSeconds(sp.value().round() as u64));
                }
            });
        }
        let picker_search = gtk::SearchEntry::builder()
            .placeholder_text("Filter player…")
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

        let setup_row_b = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        setup_row_b.append(
            &gtk::Label::builder()
                .label("Start move")
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        setup_row_b.append(&picker_move_spin);
        setup_row_b.append(
            &gtk::Label::builder()
                .label("Timer (s)")
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        setup_row_b.append(&picker_sec_spin);

        setup_card.append(&setup_row_a);
        setup_card.append(&setup_row_b);
        setup_card.append(&picker_search);
        picker_page.append(&setup_card);

        let picker_surface = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["chess-surface"])
            .vexpand(true)
            .build();
        picker_surface.append(
            &gtk::Label::builder()
                .label("PICK A GAME TO START — SESSION PERSISTS AUTOMATICALLY IN SQLITE")
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .margin_start(14)
                .margin_end(14)
                .margin_top(10)
                .margin_bottom(4)
                .css_classes(["chess-section-label"])
                .build(),
        );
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
        picker_page.append(&picker_surface);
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
            .css_classes(["caption", "dim-label"])
            .build();
        let master_status_lbl = gtk::Label::builder()
            .label("Play your candidate move on the board.")
            .xalign(0.0)
            .wrap(true)
            .css_classes(["title-4"])
            .build();

        // Explaining phase card + inline voice note recorder
        let master_explain_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["chess-stat-card"])
            .visible(false)
            .build();
        let master_guess_lbl = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["heading"])
            .build();
        let master_note_entry = gtk::Entry::builder()
            .placeholder_text("Explain your idea before revealing (optional)…")
            .build();
        {
            let cb = Rc::clone(&on_action);
            let g = Rc::clone(&syncing_ui);
            master_note_entry.connect_changed(move |e| {
                if !g.get() {
                    cb(TrainAction::MasterNoteChanged(e.text().to_string()));
                }
            });
        }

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
            .tooltip_text("Run local whisper-cli transcription")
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

        master_explain_box.append(&master_guess_lbl);
        master_explain_box.append(&master_note_entry);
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
            .css_classes(["heading"])
            .build();
        let master_result_detail = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption"])
            .build();
        let master_result_eval = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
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

        mr.append(&mr_top);
        mr.append(&master_title_lbl);
        mr.append(&master_status_lbl);
        mr.append(&master_explain_box);
        mr.append(&master_result_box);
        mr.append(&mr_act);
        mr.append(&gtk::Box::builder().vexpand(true).build());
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
                (TrainTab::GuessMove, t_guess),
                (TrainTab::History, t_hist),
            ],
            tab_stack,
            gym_stack,
            gym_acct_row,
            gym_acct_dropdown,
            gym_acct_ids,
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
            master_stack,
            resume_card,
            resume_sub_lbl,
            setup_card,
            picker_db_dropdown,
            picker_db_names,
            picker_search,
            picker_white_btn,
            picker_black_btn,
            picker_move_spin,
            picker_sec_spin,
            picker_rows_box,
            master_active_box,
            master_board,
            master_right_col,
            master_header_lbl,
            master_title_lbl,
            master_timer_lbl,
            master_status_lbl,
            master_explain_box,
            master_guess_lbl,
            master_note_entry,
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
            self.gym_focus_box
                .set_orientation(gtk::Orientation::Vertical);
            self.gym_right_col.set_width_request(-1);
            self.gym_right_col.set_height_request(160);
            self.gym_right_col.set_hexpand(true);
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
            self.setup_card.set_orientation(if compact {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            });
            self.gym_focus_box
                .set_orientation(gtk::Orientation::Horizontal);
            self.gym_right_col
                .set_width_request(if compact { 300 } else { 370 });
            self.gym_right_col.set_height_request(-1);
            self.gym_right_col.set_hexpand(false);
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
        self.master_timer_lbl
            .set_label(&format!("{:02}:{:02}", secs_left / 60, secs_left % 60));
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
            let show_eval = st.gym_show_eval_bar();
            let eval_score = if show_eval {
                Some(EvalScore::default())
            } else {
                None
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
                m.show_eval_bar = show_eval;
                m.eval_score = eval_score;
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
                        let headline = if !fb.best.is_empty() {
                            format!("Played {} · Best {}", fb.chosen, fb.best)
                        } else {
                            format!("Played {} ({})", fb.chosen, fb.grade)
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
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        self.gym_acct_dropdown
            .set_model(Some(&gtk::StringList::new(&refs)));
        self.gym_acct_dropdown.set_selected(idx);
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
            let fen = s.current_fen().to_string();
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
                m.input_locked = !matches!(s.phase, MasterPhase::Choosing);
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
                    self.master_status_lbl
                        .set_label("Choose your move on the board");
                    self.master_explain_box.set_visible(false);
                    self.master_result_box.set_visible(false);
                    self.master_next_btn.set_visible(false);
                    self.master_finish_btn.set_visible(!s.entries.is_empty());
                }
                MasterPhase::Explaining { guess_san, .. } => {
                    self.master_status_lbl
                        .set_label("Explain your move (optional)");
                    self.master_explain_box.set_visible(true);
                    self.master_guess_lbl
                        .set_label(&format!("Candidate locked: {guess_san}"));
                    if self.master_note_entry.text().as_str() != s.pending_note {
                        self.master_note_entry.set_text(&s.pending_note);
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
                    self.master_reveal_btn
                        .set_sensitive(!st.recording_active && !s.checking_eval);
                    self.master_reveal_btn.set_label(if s.checking_eval {
                        "Checking with Stockfish…"
                    } else {
                        "Reveal master move"
                    });
                    self.master_result_box.set_visible(false);
                    self.master_next_btn.set_visible(false);
                    self.master_finish_btn.set_visible(false);
                }
                MasterPhase::Revealed => {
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

        // Picker view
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
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        self.picker_db_dropdown
            .set_model(Some(&gtk::StringList::new(&refs)));
        self.picker_db_dropdown.set_selected(idx);
        self.picker_db_dropdown.set_sensitive(!databases.is_empty());

        self.picker_white_btn.set_active(st.picker_side != "black");
        self.picker_black_btn.set_active(st.picker_side == "black");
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

        clear_box(&self.picker_rows_box);
        if st.picker_games.is_empty() {
            self.picker_rows_box.append(
                &gtk::Label::builder()
                    .label("Import a PGN database or connect Chess.com in the Games hub to practise Guess the Move.")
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
            line.append(
                &gtk::Label::builder()
                    .label(format!("{} – {}", g.white, g.black))
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            let res = if g.result == "1/2-1/2" {
                "½-½"
            } else {
                g.result.as_str()
            };
            line.append(
                &gtk::Label::builder()
                    .label(format!(
                        "{res} · {} moves · {}",
                        g.plies.div_ceil(2),
                        if g.eco.is_empty() {
                            "—"
                        } else {
                            g.eco.as_str()
                        }
                    ))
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
            let cb = Rc::clone(&self.on_action);
            btn.connect_clicked(move |_| cb(TrainAction::MasterStartGame(gid)));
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
                    .label("Complete a Guess the Move session to replay voice notes, run optional whisper-cli transcription, and export annotated PGNs.")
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
