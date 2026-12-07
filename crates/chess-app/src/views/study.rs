//! Hub 1 — Unified Study Workspace (`Board` + `Moves` | `Explorer` | `Engine` | `Review`).

use crate::{
    assets::AssetCache,
    widgets::{
        board::{BoardRenderModel, BoardWidget},
        charts::EvalChartWidget,
        eval_bar::EvalBarWidget,
        moves::MovesWidget,
    },
};
use adw::prelude::*;
use chess_state::{
    EngineWorkerState, ExplorerScope, StudyTab,
    board::{PieceColor, parse_uci_squares},
    config::AppConfig,
    eval::{EvalScore, GradeCounts},
    study::{PlayVsEngine, StudyState},
};
use chess_theme::OmarchyPalette;
use gtk4::{self as gtk, cairo};
use libadwaita as adw;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Debug)]
pub enum StudyAction {
    PlayUci(String),
    SelectNode(usize),
    StepFirst,
    StepPrev,
    StepNext,
    StepLast,
    FlipBoard,
    ToggleEvalBar,
    SwitchTab(StudyTab),
    NewBoard,
    PromptSetFen,
    CopyFen,
    ImportPgn,
    ExportPgn,
    SaveLineToRepertoire,
    CommentChanged(String),
    ExplorerSelectDb(String),
    ExplorerSetScope(ExplorerScope),
    ExplorerToggleVariations(bool),
    ExplorerOpenGame(i64, usize),
    EngineToggle(bool),
    EngineSetMultiPv(usize),
    EngineAppendPv(Vec<String>),
    PlayVsEngineStart(PlayVsEngine),
    PlayVsEngineStop,
    StartGameReview,
    BackClicked,
}

pub struct StudyView {
    root: gtk::Box,
    board_col: gtk::Box,
    tool_col: gtk::Box,
    back_btn: gtk::Button,
    top_player: gtk::Label,
    top_result: gtk::Label,
    bottom_player: gtk::Label,
    eval_bar: EvalBarWidget,
    board: BoardWidget,
    eval_toggle: gtk::ToggleButton,
    tab_stack: gtk::Stack,
    tab_buttons: [(StudyTab, gtk::ToggleButton); 4],

    // Moves tab
    opening_label: gtk::Label,
    opening_help: gtk::MenuButton,
    moves_widget: MovesWidget,
    comment_entry: gtk::Entry,
    personal_record_label: gtk::Label,

    // Explorer tab
    explorer_db_dropdown: gtk::DropDown,
    explorer_db_names: Rc<RefCell<Vec<String>>>,
    explorer_scope_pos: gtk::ToggleButton,
    explorer_scope_eco: gtk::ToggleButton,
    explorer_vars_check: gtk::CheckButton,
    explorer_summary: gtk::Label,
    explorer_cont_box: gtk::Box,
    explorer_games_box: gtk::Box,

    // Engine tab
    engine_switch: gtk::Switch,
    engine_status_label: gtk::Label,
    multipv_buttons: [(usize, gtk::ToggleButton); 3],
    engine_lines_box: gtk::Box,
    play_btn: gtk::Button,
    play_side_white: gtk::ToggleButton,
    play_elo_spin: gtk::SpinButton,
    play_elo_check: gtk::CheckButton,
    play_status_label: gtk::Label,

    // Review tab
    review_empty_box: gtk::Box,
    review_start_btn: gtk::Button,
    review_hint_label: gtk::Label,
    review_content_box: gtk::Box,
    eval_chart: EvalChartWidget,
    key_moments_box: gtk::Box,
    review_details_box: gtk::Box,

    syncing_ui: Rc<Cell<bool>>,
    on_action: Rc<dyn Fn(StudyAction)>,
}

impl StudyView {
    pub fn new<F>(
        initial: &StudyState,
        config: &AppConfig,
        palette: &OmarchyPalette,
        assets: Rc<RefCell<AssetCache>>,
        on_action: F,
    ) -> Self
    where
        F: Fn(StudyAction) + 'static,
    {
        let on_action: Rc<dyn Fn(StudyAction)> = Rc::new(on_action);
        let syncing_ui = Rc::new(Cell::new(false));

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(14)
            .margin_start(12)
            .margin_end(12)
            .margin_top(10)
            .margin_bottom(10)
            .hexpand(true)
            .vexpand(true)
            .build();

        // ── Left Column: Board & Compact Controls ────────────────────────────
        let board_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .hexpand(true)
            .vexpand(true)
            .build();

        let back_btn = gtk::Button::builder()
            .label("← Back")
            .halign(gtk::Align::Start)
            .visible(false)
            .css_classes(["flat", "chess-back-pill"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            back_btn.connect_clicked(move |_| cb(StudyAction::BackClicked));
        }
        board_col.append(&back_btn);

        let top_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let top_player = gtk::Label::builder()
            .label("○ Black")
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let top_result = gtk::Label::builder()
            .label("*")
            .css_classes(["chess-pill", "tabular-nums", "dim-label"])
            .build();
        top_bar.append(&top_player);
        top_bar.append(&top_result);
        board_col.append(&top_bar);

        let board_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .hexpand(true)
            .vexpand(true)
            .build();
        let eval_bar = EvalBarWidget::new(palette.clone());
        eval_bar.set_visible(initial.show_eval_bar);

        let board = BoardWidget::new(
            BoardRenderModel {
                fen: initial.current_fen().to_string(),
                turn: initial.board_state.turn.clone(),
                in_check: initial.board_state.check,
                legal_moves: initial.board_state.legal_moves.clone(),
                orientation: initial.orientation,
                interaction: initial.interaction.clone(),
                palette: palette.clone(),
                preset: config.board_preset,
                piece_set: config.piece_set,
                wood_grain: config.wood_grain,
                coords: config.coords,
                engine_arrow: None,
            },
            assets,
        );
        {
            let cb = Rc::clone(&on_action);
            board.connect_move(move |uci| cb(StudyAction::PlayUci(uci)));
        }
        board_row.append(eval_bar.widget());
        board_row.append(board.widget());
        board_col.append(&board_row);

        let bottom_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let bottom_player = gtk::Label::builder()
            .label("● White")
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let flip_btn = gtk::Button::builder()
            .icon_name("object-flip-vertical-symbolic")
            .tooltip_text("Flip board (F)")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            flip_btn.connect_clicked(move |_| cb(StudyAction::FlipBoard));
        }
        bottom_bar.append(&bottom_player);
        bottom_bar.append(&flip_btn);
        board_col.append(&bottom_bar);

        // Single-row compact controls below board
        let nav_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .build();
        let nav_group = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked"])
            .build();
        for (icon, tip, action) in [
            (
                "go-first-symbolic",
                "First position (Home)",
                StudyAction::StepFirst,
            ),
            (
                "go-previous-symbolic",
                "Previous move (← / h)",
                StudyAction::StepPrev,
            ),
            (
                "go-next-symbolic",
                "Next move (→ / l)",
                StudyAction::StepNext,
            ),
            (
                "go-last-symbolic",
                "Last position (End)",
                StudyAction::StepLast,
            ),
        ] {
            let btn = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .build();
            let cb = Rc::clone(&on_action);
            btn.connect_clicked(move |_| cb(action.clone()));
            nav_group.append(&btn);
        }
        nav_bar.append(&nav_group);
        nav_bar.append(&gtk::Box::builder().hexpand(true).build());

        let eval_toggle = gtk::ToggleButton::builder()
            .label("Eval")
            .tooltip_text("Show/hide evaluation bar")
            .active(initial.show_eval_bar)
            .build();
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            eval_toggle.connect_toggled(move |_| {
                if !guard.get() {
                    cb(StudyAction::ToggleEvalBar);
                }
            });
        }
        nav_bar.append(&eval_toggle);

        // Overflow menu (secondary actions tucked cleanly away)
        let more_popover = build_board_more_popover(Rc::clone(&on_action));
        let more_btn = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Board & PGN actions")
            .popover(&more_popover)
            .build();
        nav_bar.append(&more_btn);
        board_col.append(&nav_bar);

        // ── Right Column: Tabbed Tool Pane ───────────────────────────────────
        let tool_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .width_request(330)
            .hexpand(false)
            .vexpand(true)
            .css_classes(["chess-surface"])
            .build();

        let tab_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .homogeneous(true)
            .margin_start(8)
            .margin_end(8)
            .margin_top(8)
            .css_classes(["linked"])
            .build();
        let make_tab_btn = |tab: StudyTab, active: bool| {
            let btn = gtk::ToggleButton::builder()
                .label(tab.title())
                .active(active)
                .build();
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            btn.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(StudyAction::SwitchTab(tab));
                }
            });
            btn
        };
        let b_moves = make_tab_btn(StudyTab::Moves, initial.active_tab == StudyTab::Moves);
        let b_explorer = make_tab_btn(StudyTab::Explorer, initial.active_tab == StudyTab::Explorer);
        let b_engine = make_tab_btn(StudyTab::Engine, initial.active_tab == StudyTab::Engine);
        let b_review = make_tab_btn(StudyTab::Review, initial.active_tab == StudyTab::Review);
        b_explorer.set_group(Some(&b_moves));
        b_engine.set_group(Some(&b_moves));
        b_review.set_group(Some(&b_moves));
        for b in [&b_moves, &b_explorer, &b_engine, &b_review] {
            tab_bar.append(b);
        }
        tool_col.append(&tab_bar);

        let tab_stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(120)
            .vexpand(true)
            .hexpand(true)
            .build();

        // Tab 1: Moves
        let moves_page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(8)
            .margin_end(8)
            .margin_bottom(8)
            .build();
        let opening_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let opening_label = gtk::Label::builder()
            .label("Starting position")
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        let opening_help = help_popover_button(
            "Opening recognition matches the deepest known position in the built-in 150-line ECO reference table, falling back to PGN headers.",
        );
        opening_row.append(&opening_label);
        opening_row.append(&opening_help);
        moves_page.append(&opening_row);

        let moves_widget = MovesWidget::new();
        moves_page.append(moves_widget.widget());

        moves_page.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let comment_entry = gtk::Entry::builder()
            .placeholder_text("Add a note at current move…")
            .build();
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            comment_entry.connect_changed(move |entry| {
                if !guard.get() {
                    cb(StudyAction::CommentChanged(entry.text().to_string()));
                }
            });
        }
        moves_page.append(&comment_entry);

        let personal_record_label = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .visible(false)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        moves_page.append(&personal_record_label);
        tab_stack.add_named(&moves_page, Some(StudyTab::Moves.id()));

        // Tab 2: Explorer
        let explorer_page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_start(8)
            .margin_end(8)
            .margin_bottom(8)
            .build();
        let explorer_db_names: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let explorer_db_dropdown = gtk::DropDown::from_strings(&["No database"]);
        explorer_db_dropdown.set_hexpand(true);
        {
            let names = Rc::clone(&explorer_db_names);
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            explorer_db_dropdown.connect_selected_notify(move |dd| {
                if guard.get() {
                    return;
                }
                if let Some(name) = names.borrow().get(dd.selected() as usize) {
                    cb(StudyAction::ExplorerSelectDb(name.clone()));
                }
            });
        }
        explorer_page.append(&explorer_db_dropdown);

        let scope_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let scope_group = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked"])
            .build();
        let explorer_scope_pos = gtk::ToggleButton::builder()
            .label("Position")
            .active(true)
            .build();
        let explorer_scope_eco = gtk::ToggleButton::builder().label("Opening ECO").build();
        explorer_scope_eco.set_group(Some(&explorer_scope_pos));
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            explorer_scope_pos.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(StudyAction::ExplorerSetScope(ExplorerScope::Position));
                }
            });
        }
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            explorer_scope_eco.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(StudyAction::ExplorerSetScope(ExplorerScope::OpeningEco));
                }
            });
        }
        scope_group.append(&explorer_scope_pos);
        scope_group.append(&explorer_scope_eco);
        scope_row.append(&scope_group);

        let explorer_vars_check = gtk::CheckButton::builder()
            .label("Variations")
            .halign(gtk::Align::End)
            .hexpand(true)
            .build();
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            explorer_vars_check.connect_toggled(move |c| {
                if !guard.get() {
                    cb(StudyAction::ExplorerToggleVariations(c.is_active()));
                }
            });
        }
        scope_row.append(&explorer_vars_check);
        explorer_page.append(&scope_row);

        let explorer_summary = gtk::Label::builder()
            .label("Select or import a database to explore continuations.")
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        explorer_page.append(&explorer_summary);

        let explorer_scroll_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        let explorer_cont_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .build();
        let explorer_games_heading = gtk::Label::builder()
            .label("Matching games")
            .xalign(0.0)
            .css_classes(["caption", "dim-label"])
            .build();
        let explorer_games_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .build();
        explorer_scroll_inner.append(&explorer_cont_box);
        explorer_scroll_inner.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        explorer_scroll_inner.append(&explorer_games_heading);
        explorer_scroll_inner.append(&explorer_games_box);
        let explorer_scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&explorer_scroll_inner)
            .build();
        explorer_page.append(&explorer_scroll);
        tab_stack.add_named(&explorer_page, Some(StudyTab::Explorer.id()));

        // Tab 3: Engine
        let engine_page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_start(10)
            .margin_end(10)
            .margin_bottom(10)
            .build();
        let engine_top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let engine_lbl = gtk::Label::builder()
            .label("Live engine")
            .css_classes(["heading"])
            .xalign(0.0)
            .build();
        let engine_switch = gtk::Switch::builder()
            .valign(gtk::Align::Center)
            .tooltip_text("Toggle live evaluation (E)")
            .build();
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            engine_switch.connect_active_notify(move |sw| {
                if !guard.get() {
                    cb(StudyAction::EngineToggle(sw.is_active()));
                }
            });
        }
        engine_top.append(&engine_lbl);
        engine_top.append(&engine_switch);
        engine_top.append(&gtk::Box::builder().hexpand(true).build());

        let mpv_group = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .tooltip_text("Number of principal variations (MultiPV)")
            .css_classes(["linked"])
            .build();
        let make_mpv = |n: usize, active: bool| {
            let b = gtk::ToggleButton::builder()
                .label(n.to_string())
                .active(active)
                .build();
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            b.connect_toggled(move |btn| {
                if !guard.get() && btn.is_active() {
                    cb(StudyAction::EngineSetMultiPv(n));
                }
            });
            b
        };
        let m1 = make_mpv(1, config.engine_multipv == 1);
        let m2 = make_mpv(2, config.engine_multipv == 2);
        let m3 = make_mpv(3, config.engine_multipv == 3);
        m2.set_group(Some(&m1));
        m3.set_group(Some(&m1));
        for b in [&m1, &m2, &m3] {
            mpv_group.append(b);
        }
        engine_top.append(&mpv_group);
        engine_page.append(&engine_top);

        let engine_status_label = gtk::Label::builder()
            .label("Engine off · press E to start")
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        engine_page.append(&engine_status_label);

        let engine_lines_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        let engine_scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&engine_lines_box)
            .build();
        engine_page.append(&engine_scroll);

        // Inline Play from here card
        let play_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .css_classes(["chess-card"])
            .build();
        let play_head = gtk::Label::builder()
            .label("Play from this position")
            .xalign(0.0)
            .css_classes(["heading"])
            .build();
        play_card.append(&play_head);

        let play_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let side_group = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked"])
            .build();
        let play_side_white = gtk::ToggleButton::builder()
            .label("White")
            .active(true)
            .build();
        let play_side_black = gtk::ToggleButton::builder().label("Black").build();
        play_side_black.set_group(Some(&play_side_white));
        side_group.append(&play_side_white);
        side_group.append(&play_side_black);
        play_row.append(&side_group);

        let play_elo_check = gtk::CheckButton::builder()
            .label("Elo")
            .active(true)
            .build();
        let play_elo_spin = gtk::SpinButton::with_range(1320.0, 3190.0, 50.0);
        play_elo_spin.set_value(1600.0);
        play_elo_spin.set_width_chars(5);
        {
            let spin = play_elo_spin.clone();
            play_elo_check.connect_toggled(move |c| spin.set_sensitive(c.is_active()));
        }
        play_row.append(&play_elo_check);
        play_row.append(&play_elo_spin);
        play_card.append(&play_row);

        let play_footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let play_status_label = gtk::Label::builder()
            .label("Spar against local Stockfish")
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["caption", "dim-label"])
            .build();
        let play_btn = gtk::Button::builder().label("Play").build();
        {
            let cb = Rc::clone(&on_action);
            let white_btn = play_side_white.clone();
            let elo_chk = play_elo_check.clone();
            let elo_sp = play_elo_spin.clone();
            play_btn.connect_clicked(move |btn| {
                if btn.label().as_deref() == Some("Stop") {
                    cb(StudyAction::PlayVsEngineStop);
                } else {
                    let human_side = if white_btn.is_active() {
                        PieceColor::White
                    } else {
                        PieceColor::Black
                    };
                    let elo = elo_chk.is_active().then(|| elo_sp.value().round() as u32);
                    cb(StudyAction::PlayVsEngineStart(PlayVsEngine {
                        human_side,
                        elo,
                    }));
                }
            });
        }
        play_footer.append(&play_status_label);
        play_footer.append(&play_btn);
        play_card.append(&play_footer);
        engine_page.append(&play_card);
        tab_stack.add_named(&engine_page, Some(StudyTab::Engine.id()));

        // Tab 4: Review (Eval graph + 3–5 Key Moments + collapsed Details expander)
        let review_page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_start(10)
            .margin_end(10)
            .margin_bottom(10)
            .build();

        let review_empty_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .valign(gtk::Align::Center)
            .halign(gtk::Align::Center)
            .vexpand(true)
            .margin_start(12)
            .margin_end(12)
            .build();
        let review_title = gtk::Label::builder()
            .label("No saved review")
            .css_classes(["title-4"])
            .build();
        let review_hint_label = gtk::Label::builder()
            .label("Open a game from Explorer and run a local Stockfish review to see the evaluation graph and Key Moments.")
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["dim-label"])
            .build();
        let review_start_btn = gtk::Button::builder()
            .label("Review this game")
            .halign(gtk::Align::Center)
            .css_classes(["pill", "suggested-action"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            review_start_btn.connect_clicked(move |_| cb(StudyAction::StartGameReview));
        }
        review_empty_box.append(&review_title);
        review_empty_box.append(&review_hint_label);
        review_empty_box.append(&review_start_btn);
        review_page.append(&review_empty_box);

        let review_content_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .visible(false)
            .vexpand(true)
            .build();
        let chart_head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        chart_head.append(
            &gtk::Label::builder()
                .label("Evaluation (−6 to +6)")
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        chart_head.append(&help_popover_button(
            "Local Stockfish analysis uses 100,000 nodes per position with full game history. Centipawn losses are clamped to ±2,000 cp and floored at zero. Forced mates are tracked separately. This is not Chess.com Accuracy.",
        ));
        review_content_box.append(&chart_head);

        let eval_chart = EvalChartWidget::new(palette.clone());
        {
            let cb = Rc::clone(&on_action);
            eval_chart.connect_select(move |node| cb(StudyAction::SelectNode(node)));
        }
        review_content_box.append(eval_chart.widget());

        let moments_head = gtk::Label::builder()
            .label("Key moments")
            .xalign(0.0)
            .css_classes(["heading"])
            .build();
        review_content_box.append(&moments_head);

        let review_scroll_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .build();
        let key_moments_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        review_scroll_inner.append(&key_moments_box);

        let review_details_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(6)
            .build();
        let details_expander = gtk::Expander::builder()
            .label("Details & grade counts")
            .expanded(false)
            .child(&review_details_box)
            .build();
        review_scroll_inner.append(&details_expander);

        let review_scroller = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&review_scroll_inner)
            .build();
        review_content_box.append(&review_scroller);
        review_page.append(&review_content_box);
        tab_stack.add_named(&review_page, Some(StudyTab::Review.id()));

        tool_col.append(&tab_stack);

        root.append(&board_col);
        root.append(&tool_col);

        Self {
            root,
            board_col,
            tool_col,
            back_btn,
            top_player,
            top_result,
            bottom_player,
            eval_bar,
            board,
            eval_toggle,
            tab_stack,
            tab_buttons: [
                (StudyTab::Moves, b_moves),
                (StudyTab::Explorer, b_explorer),
                (StudyTab::Engine, b_engine),
                (StudyTab::Review, b_review),
            ],
            opening_label,
            opening_help,
            moves_widget,
            comment_entry,
            personal_record_label,
            explorer_db_dropdown,
            explorer_db_names,
            explorer_scope_pos,
            explorer_scope_eco,
            explorer_vars_check,
            explorer_summary,
            explorer_cont_box,
            explorer_games_box,
            engine_switch,
            engine_status_label,
            multipv_buttons: [(1, m1), (2, m2), (3, m3)],
            engine_lines_box,
            play_btn,
            play_side_white,
            play_elo_spin,
            play_elo_check,
            play_status_label,
            review_empty_box,
            review_start_btn,
            review_hint_label,
            review_content_box,
            eval_chart,
            key_moments_box,
            review_details_box,
            syncing_ui,
            on_action,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn board_has_focus(&self) -> bool {
        self.board.has_focus()
    }

    pub fn escape_board_layer(&self) -> bool {
        self.board.escape_layer()
    }

    /// Switches between side-by-side (`>= 760px`) and vertical Hyprland narrow
    /// tile layout (`< 760px`).
    pub fn set_stacked(&self, stacked: bool) {
        if stacked {
            self.root.set_orientation(gtk::Orientation::Vertical);
            self.tool_col.set_width_request(-1);
            self.tool_col.set_hexpand(true);
            self.tool_col.set_height_request(240);
            self.board_col.set_vexpand(true);
        } else {
            self.root.set_orientation(gtk::Orientation::Horizontal);
            self.tool_col.set_width_request(330);
            self.tool_col.set_hexpand(false);
            self.tool_col.set_height_request(-1);
            self.board_col.set_vexpand(true);
        }
    }

    pub fn set_databases(&self, dbs: &[(String, u64)], selected: Option<&str>) {
        self.syncing_ui.set(true);
        let mut names = self.explorer_db_names.borrow_mut();
        names.clear();
        let labels: Vec<String> = if dbs.is_empty() {
            vec!["No database (import PGN)".into()]
        } else {
            dbs.iter()
                .map(|(n, count)| {
                    names.push(n.clone());
                    format!("{n} ({count})")
                })
                .collect()
        };
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let model = gtk::StringList::new(&refs);
        self.explorer_db_dropdown.set_model(Some(&model));
        let idx = selected
            .and_then(|s| names.iter().position(|n| n == s))
            .unwrap_or(0) as u32;
        self.explorer_db_dropdown.set_selected(idx);
        self.explorer_db_dropdown.set_sensitive(!dbs.is_empty());
        self.syncing_ui.set(false);
    }

    pub fn sync(
        &self,
        st: &StudyState,
        config: &AppConfig,
        palette: &OmarchyPalette,
        rebuild_moves: bool,
    ) {
        self.syncing_ui.set(true);

        // Back pill
        if let Some(ref link) = st.back_link {
            self.back_btn.set_label(&format!("← {}", link.label));
            self.back_btn.set_visible(true);
        } else {
            self.back_btn.set_visible(false);
        }

        // Player banners
        let (top, bottom) = st.player_banners();
        let format_banner = |b: &chess_state::study::PlayerBanner| {
            let dot = if b.side == PieceColor::White {
                "●"
            } else {
                "○"
            };
            match &b.elo {
                Some(elo) => format!("{dot} {} ({elo})", b.name),
                None => format!("{dot} {}", b.name),
            }
        };
        self.top_player.set_label(&format_banner(&top));
        self.bottom_player.set_label(&format_banner(&bottom));
        self.top_result.set_label(st.result_tag());

        // Eval bar
        self.eval_toggle.set_active(st.show_eval_bar);
        self.eval_bar.set_visible(st.show_eval_bar);
        self.eval_bar
            .update(st.displayed_eval(), st.orientation, palette);

        // Board widget
        let engine_arrow = if st.engine_enabled {
            st.engine_result
                .as_ref()
                .and_then(|r| parse_uci_squares(&r.best_move))
        } else {
            None
        };
        self.board.update(|m| {
            m.fen = st.current_fen().to_string();
            m.turn = st.board_state.turn.clone();
            m.in_check = st.board_state.check;
            m.legal_moves = st.board_state.legal_moves.clone();
            m.orientation = st.orientation;
            m.interaction = st.interaction.clone();
            m.palette = palette.clone();
            m.preset = config.board_preset;
            m.piece_set = config.piece_set;
            m.wood_grain = config.wood_grain;
            m.coords = config.coords;
            m.engine_arrow = engine_arrow;
        });

        // Active right-pane tab
        self.tab_stack.set_visible_child_name(st.active_tab.id());
        for (tab, btn) in &self.tab_buttons {
            if *tab == st.active_tab {
                btn.set_active(true);
            }
        }

        // Opening label & comment
        let opening = st
            .header_opening_label()
            .unwrap_or_else(|| "Starting position".into());
        self.opening_label.set_label(&opening);
        self.opening_help.set_visible(true);

        if self.comment_entry.text().as_str() != st.current_comment() {
            self.comment_entry.set_text(st.current_comment());
        }
        if let Some(ref headline) = st.personal_record {
            self.personal_record_label.set_label(headline);
            self.personal_record_label.set_visible(true);
        } else {
            self.personal_record_label.set_visible(false);
        }

        if rebuild_moves {
            let rows = st.move_rows();
            let cb = Rc::clone(&self.on_action);
            self.moves_widget.render(
                &rows,
                st.current_node,
                Rc::new(move |node_id| cb(StudyAction::SelectNode(node_id))),
            );
        }

        // Explorer tab
        self.explorer_scope_pos
            .set_active(st.explorer_scope == ExplorerScope::Position);
        self.explorer_scope_eco
            .set_active(st.explorer_scope == ExplorerScope::OpeningEco);
        self.explorer_vars_check.set_active(st.explorer_variations);
        self.render_explorer(st, palette);

        // Engine tab
        self.engine_switch.set_active(st.engine_enabled);
        for (n, btn) in &self.multipv_buttons {
            if *n == st.multipv {
                btn.set_active(true);
            }
        }
        self.render_engine(st);

        // Play vs engine controls
        if let Some(mode) = st.play_vs_engine {
            self.play_btn.set_label("Stop");
            let side_str = if mode.human_side == PieceColor::White {
                "White"
            } else {
                "Black"
            };
            let elo_str = mode
                .elo
                .map(|e| format!(" · {e} Elo"))
                .unwrap_or_else(|| " · full strength".into());
            self.play_status_label
                .set_label(&format!("Playing as {side_str}{elo_str}"));
            self.play_side_white.set_sensitive(false);
            self.play_elo_check.set_sensitive(false);
            self.play_elo_spin.set_sensitive(false);
        } else {
            self.play_btn.set_label("Play");
            self.play_status_label
                .set_label("Spar against local Stockfish");
            self.play_side_white.set_sensitive(true);
            self.play_elo_check.set_sensitive(true);
            self.play_elo_spin
                .set_sensitive(self.play_elo_check.is_active());
        }

        // Review tab
        self.render_review(st, palette);

        self.syncing_ui.set(false);
    }

    fn render_explorer(&self, st: &StudyState, palette: &OmarchyPalette) {
        clear_box(&self.explorer_cont_box);
        clear_box(&self.explorer_games_box);

        if let Some(ref err) = st.explorer_error {
            self.explorer_summary.set_label(err);
            return;
        }
        let Some(ref res) = st.explorer_result else {
            if st.explorer_db.is_none() {
                self.explorer_summary
                    .set_label("Import a PGN database to explore moves and games.");
            } else {
                self.explorer_summary.set_label("Searching database…");
            }
            return;
        };

        let total = res.total;
        self.explorer_summary.set_label(&format!(
            "{total} games · W {} · D {} · B {} ({:.0} ms)",
            res.outcomes.white, res.outcomes.draws, res.outcomes.black, res.elapsed_ms
        ));

        if res.continuations.is_empty() {
            self.explorer_cont_box.append(
                &gtk::Label::builder()
                    .label("No recorded continuations from this position.")
                    .xalign(0.0)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        } else {
            for cont in res.continuations.iter().take(12) {
                let row_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .build();
                let san = gtk::Label::builder()
                    .label(&cont.san)
                    .width_chars(6)
                    .xalign(0.0)
                    .css_classes(["heading", "tabular-nums"])
                    .build();
                let count = gtk::Label::builder()
                    .label(cont.games.to_string())
                    .width_chars(6)
                    .xalign(1.0)
                    .css_classes(["chess-wdl-label", "dim-label"])
                    .build();
                let bar = make_wdl_bar(cont.white, cont.draws, cont.black, palette.clone());
                row_box.append(&san);
                row_box.append(&count);
                row_box.append(&bar);

                let btn = gtk::Button::builder()
                    .css_classes(["flat"])
                    .child(&row_box)
                    .build();
                let uci = cont.uci.clone();
                let cb = Rc::clone(&self.on_action);
                btn.connect_clicked(move |_| cb(StudyAction::PlayUci(uci.clone())));
                self.explorer_cont_box.append(&btn);
            }
        }

        if res.games.is_empty() {
            self.explorer_games_box.append(
                &gtk::Label::builder()
                    .label("No matching games.")
                    .xalign(0.0)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        } else {
            for g in res.games.iter().take(20) {
                let line = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(6)
                    .build();
                let title = gtk::Label::builder()
                    .label(format!(
                        "{}{} – {}",
                        if g.reviewed { "✓ " } else { "" },
                        g.white,
                        g.black
                    ))
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build();
                let meta = gtk::Label::builder()
                    .label(format!(
                        "{} · {}",
                        g.result,
                        g.date.get(..4).unwrap_or(&g.date)
                    ))
                    .css_classes(["caption", "dim-label", "tabular-nums"])
                    .build();
                line.append(&title);
                line.append(&meta);

                let btn = gtk::Button::builder()
                    .css_classes(["flat"])
                    .child(&line)
                    .build();
                let gid = g.id;
                let node = g.node;
                let cb = Rc::clone(&self.on_action);
                btn.connect_clicked(move |_| cb(StudyAction::ExplorerOpenGame(gid, node)));
                self.explorer_games_box.append(&btn);
            }
        }
    }

    fn render_engine(&self, st: &StudyState) {
        clear_box(&self.engine_lines_box);
        match &st.engine_state {
            EngineWorkerState::Unset => {
                self.engine_status_label.set_label(
                    "Stockfish not configured — open Preferences (Ctrl+,) or install stockfish.",
                );
                return;
            }
            EngineWorkerState::Error { message } => {
                self.engine_status_label
                    .set_label(&format!("Engine error: {message}"));
                return;
            }
            EngineWorkerState::Analyzing { .. } => {
                self.engine_status_label.set_label("Analyzing position…");
            }
            EngineWorkerState::Stopping { .. } => {
                self.engine_status_label.set_label("Stopping…");
            }
            EngineWorkerState::Idle => {
                if !st.engine_enabled {
                    self.engine_status_label
                        .set_label("Engine off · toggle switch or press E");
                    return;
                }
            }
        }

        let Some(ref res) = st.engine_result else {
            return;
        };
        let top_eval = EvalScore::from_turn_score(res.score_cp, res.mate, &st.board_state.turn);
        self.engine_status_label.set_label(&format!(
            "Depth {} · {} · {} ms",
            res.depth,
            top_eval.format_label(),
            res.elapsed_ms
        ));

        let variations = if res.variations.is_empty() {
            vec![chess_core::engine::EngineVariation {
                depth: res.depth,
                score_cp: res.score_cp,
                mate: res.mate,
                pv: res.pv.clone(),
            }]
        } else {
            res.variations.clone()
        };

        for var in variations.iter().take(st.multipv) {
            let score = EvalScore::from_turn_score(var.score_cp, var.mate, &st.board_state.turn);
            let san_line = st.format_pv_san(&var.pv, 8);
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .css_classes(["chess-key-moment"])
                .build();
            let badge = gtk::Label::builder()
                .label(score.format_label())
                .width_chars(6)
                .valign(gtk::Align::Start)
                .css_classes(["chess-pill", "tabular-nums"])
                .build();
            let pv_btn = gtk::Button::builder()
                .hexpand(true)
                .css_classes(["flat"])
                .tooltip_text("Click to play first move")
                .child(
                    &gtk::Label::builder()
                        .label(&san_line)
                        .xalign(0.0)
                        .wrap(true)
                        .css_classes(["tabular-nums"])
                        .build(),
                )
                .build();
            if let Some(first_uci) = var.pv.first().cloned() {
                let cb = Rc::clone(&self.on_action);
                pv_btn.connect_clicked(move |_| cb(StudyAction::PlayUci(first_uci.clone())));
            }
            let append_btn = gtk::Button::builder()
                .icon_name("list-add-symbolic")
                .tooltip_text("Append line as variation")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let pv_clone = var.pv.clone();
            let cb = Rc::clone(&self.on_action);
            append_btn.connect_clicked(move |_| cb(StudyAction::EngineAppendPv(pv_clone.clone())));

            row.append(&badge);
            row.append(&pv_btn);
            row.append(&append_btn);
            self.engine_lines_box.append(&row);
        }
    }

    fn render_review(&self, st: &StudyState, palette: &OmarchyPalette) {
        let Some(ref summary) = st.review_summary else {
            self.review_empty_box.set_visible(true);
            self.review_content_box.set_visible(false);
            let can_review =
                st.game_id.is_some() && !matches!(st.engine_state, EngineWorkerState::Unset);
            self.review_start_btn.set_sensitive(can_review);
            self.review_hint_label.set_label(if st.game_id.is_none() {
                "Open a saved database game from Explorer to run and store a full-game review."
            } else if matches!(st.engine_state, EngineWorkerState::Unset) {
                "Configure Stockfish in Preferences (Ctrl+,) to review this game."
            } else {
                "Runs local Stockfish analysis (100k nodes/position) and surfaces 3–5 Key Moments."
            });
            return;
        };

        self.review_empty_box.set_visible(false);
        self.review_content_box.set_visible(true);
        self.eval_chart
            .update(summary.points.clone(), st.current_node, palette);

        clear_box(&self.key_moments_box);
        if summary.key_moments.is_empty() {
            self.key_moments_box.append(
                &gtk::Label::builder()
                    .label("Clean game — no major mistakes, blunders, or sacrifices flagged.")
                    .wrap(true)
                    .xalign(0.0)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        } else {
            for moment in &summary.key_moments {
                let card = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .build();
                let grade_pill = gtk::Label::builder()
                    .label(moment.grade.label())
                    .valign(gtk::Align::Center)
                    .css_classes([moment.grade.css_class(), "caption"])
                    .build();
                let text_col = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(1)
                    .hexpand(true)
                    .build();
                text_col.append(
                    &gtk::Label::builder()
                        .label(&moment.move_label)
                        .xalign(0.0)
                        .css_classes(["heading", "tabular-nums"])
                        .build(),
                );
                text_col.append(
                    &gtk::Label::builder()
                        .label(&moment.detail)
                        .xalign(0.0)
                        .wrap(true)
                        .css_classes(["caption", "dim-label"])
                        .build(),
                );
                card.append(&grade_pill);
                card.append(&text_col);

                let btn = gtk::Button::builder()
                    .css_classes(["flat", "chess-key-moment"])
                    .tooltip_text("Jump to pre-move position")
                    .child(&card)
                    .build();
                let target = moment.pre_node;
                let cb = Rc::clone(&self.on_action);
                btn.connect_clicked(move |_| cb(StudyAction::SelectNode(target)));
                self.key_moments_box.append(&btn);
            }
        }

        clear_box(&self.review_details_box);
        let fmt_cp = |v: Option<f64>| {
            v.map(|n| format!("{n:.1} cp"))
                .unwrap_or_else(|| "—".into())
        };
        self.review_details_box.append(&detail_row(
            "Avg CP loss",
            &fmt_cp(summary.white_avg_cp_loss),
            &fmt_cp(summary.black_avg_cp_loss),
        ));
        let rows: &[(&str, fn(&GradeCounts) -> usize)] = &[
            ("Brilliant", |c| c.brilliant),
            ("Great", |c| c.great),
            ("Best", |c| c.best),
            ("Excellent", |c| c.excellent),
            ("Good", |c| c.good),
            ("Inaccuracy", |c| c.inaccuracy),
            ("Mistake", |c| c.mistake),
            ("Blunder", |c| c.blunder),
        ];
        for (label, pick) in rows {
            let w = pick(&summary.white_grades);
            let b = pick(&summary.black_grades);
            if w > 0 || b > 0 {
                self.review_details_box
                    .append(&detail_row(label, &w.to_string(), &b.to_string()));
            }
        }
    }
}

fn detail_row(name: &str, white: &str, black: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.append(
        &gtk::Label::builder()
            .label(white)
            .width_chars(8)
            .xalign(0.0)
            .css_classes(["caption", "tabular-nums"])
            .build(),
    );
    row.append(
        &gtk::Label::builder()
            .label(name)
            .hexpand(true)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    row.append(
        &gtk::Label::builder()
            .label(black)
            .width_chars(8)
            .xalign(1.0)
            .css_classes(["caption", "tabular-nums"])
            .build(),
    );
    row
}

fn build_board_more_popover(on_action: Rc<dyn Fn(StudyAction)>) -> gtk::Popover {
    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_start(6)
        .margin_end(6)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    let popover = gtk::Popover::builder().child(&box_).build();

    let items: &[(&str, StudyAction)] = &[
        ("New board", StudyAction::NewBoard),
        ("Set FEN position…", StudyAction::PromptSetFen),
        ("Copy FEN", StudyAction::CopyFen),
        ("Import PGN file…", StudyAction::ImportPgn),
        ("Export PGN…", StudyAction::ExportPgn),
        (
            "Save line to repertoire…",
            StudyAction::SaveLineToRepertoire,
        ),
        ("Review this game", StudyAction::StartGameReview),
    ];
    for (label, action) in items {
        let btn = gtk::Button::builder()
            .label(*label)
            .css_classes(["flat"])
            .build();
        if let Some(child) = btn.child().and_downcast::<gtk::Label>() {
            child.set_xalign(0.0);
        }
        let cb = Rc::clone(&on_action);
        let pop = popover.clone();
        let act = action.clone();
        btn.connect_clicked(move |_| {
            pop.popdown();
            cb(act.clone());
        });
        box_.append(&btn);
    }
    popover
}

fn help_popover_button(text: &str) -> gtk::MenuButton {
    let label = gtk::Label::builder()
        .label(text)
        .wrap(true)
        .max_width_chars(38)
        .margin_start(10)
        .margin_end(10)
        .margin_top(8)
        .margin_bottom(8)
        .css_classes(["caption"])
        .build();
    let pop = gtk::Popover::builder().child(&label).build();
    gtk::MenuButton::builder()
        .icon_name("help-about-symbolic")
        .tooltip_text("Methodology")
        .popover(&pop)
        .css_classes(["flat", "circular"])
        .build()
}

fn make_wdl_bar(white: u64, draws: u64, black: u64, palette: OmarchyPalette) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .hexpand(true)
        .content_height(12)
        .height_request(12)
        .valign(gtk::Align::Center)
        .build();
    let total = (white + draws + black).max(1) as f64;
    let wf = white as f64 / total;
    let df = draws as f64 / total;
    area.set_tooltip_text(Some(&format!(
        "White {:.0}% · Draw {:.0}% · Black {:.0}%",
        wf * 100.0,
        df * 100.0,
        (black as f64 / total) * 100.0
    )));
    area.set_draw_func(move |_, cr: &cairo::Context, w, h| {
        let wf_px = f64::from(w) * wf;
        let df_px = f64::from(w) * df;
        let bf_px = (f64::from(w) - wf_px - df_px).max(0.0);
        let tokens = palette.semantic();
        let (wr, wg, wb) = tokens.eval_bar.white_fill.to_floats();
        cr.set_source_rgb(wr, wg, wb);
        cr.rectangle(0.0, 0.0, wf_px, f64::from(h));
        let _ = cr.fill();

        let (dr, dg, db) = tokens.text_muted.to_floats();
        cr.set_source_rgba(dr, dg, db, 0.55);
        cr.rectangle(wf_px, 0.0, df_px, f64::from(h));
        let _ = cr.fill();

        let (br, bg, bb) = tokens.eval_bar.black_fill.to_floats();
        cr.set_source_rgb(br, bg, bb);
        cr.rectangle(wf_px + df_px, 0.0, bf_px, f64::from(h));
        let _ = cr.fill();

        let (fr, fg, fb) = palette.foreground.to_floats();
        cr.set_source_rgba(fr, fg, fb, 0.18);
        cr.set_line_width(1.0);
        cr.rectangle(0.5, 0.5, f64::from(w) - 1.0, f64::from(h) - 1.0);
        let _ = cr.stroke();
    });
    area
}

fn clear_box(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
