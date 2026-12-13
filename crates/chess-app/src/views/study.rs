//! Hub 1 — Unified Study Workspace (`Board` + `Moves` | `Explorer` | `Engine` | `Review`).

use crate::{
    assets::AssetCache,
    widgets::{
        board::{BoardRenderModel, BoardWidget},
        charts::{EvalChartWidget, TimeChartWidget},
        moves::{MoveContextAction, MovesWidget},
    },
};
use chess_state::{
    EngineWorkerState, ExplorerScope, ExplorerSource, PieceSet, StudyTab,
    board::{AnnotationColor, Arrow, Highlight, Piece, PieceColor, PieceRole, parse_uci_squares},
    config::AppConfig,
    eval::{EvalScore, GradeCounts, MoveGrade},
    study::{PlayVsEngine, StudyState},
};
use chess_theme::OmarchyPalette;
use gtk4::{self as gtk, cairo, prelude::*};
use libadwaita as adw;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct SyncFlags {
    pub rebuild_moves: bool,
    pub explorer: bool,
    pub engine: bool,
    pub review: bool,
}

impl SyncFlags {
    pub const ALL: Self = Self {
        rebuild_moves: true,
        explorer: true,
        engine: true,
        review: true,
    };

    pub const THEME: Self = Self {
        rebuild_moves: false,
        explorer: true,
        engine: false,
        review: true,
    };

    pub const BOARD_ONLY: Self = Self {
        rebuild_moves: false,
        explorer: false,
        engine: false,
        review: false,
    };
}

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
    SaveCopyAsStudy,
    OpenLinkedStudy(i64),
    RenameActiveStudy,
    SaveLineToRepertoire,
    CommentChanged(String),
    ClearComment,
    ToggleDictateComment,
    ToggleInlineComments,
    ToggleMoveNag(u8),
    BoardAnnotationsChanged(Vec<Highlight>, Vec<Arrow>),
    ClearBoardAnnotations,
    SetAnnotationColor(AnnotationColor),
    ToggleDrawMode(bool),
    PromoteVariation(usize),
    MakeMainline(usize),
    DeleteFromNode(usize),
    ClearNodeComment(usize),
    ClearNodeBoardMarks(usize),
    CopyNodeFen(usize),
    EnterVariation,
    ExitVariation,
    PlayBestEngineMove,
    ExplorerSetSource(ExplorerSource),
    ExplorerSelectDb(String),
    ExplorerSetScope(ExplorerScope),
    ExplorerToggleVariations(bool),
    ExplorerOpenGame(i64, usize),
    ExplorerOpenMasterGame(String),
    ExplorerGuessFromPosition,
    ExplorerGuessGame(i64, usize),
    ExplorerGuessMasterGame(String),
    EngineToggle(bool),
    EngineSetMultiPv(usize),
    EngineAppendPv(Vec<String>),
    ReviewStepMoment {
        node: usize,
        pv_root: usize,
        pv: Vec<String>,
        max_plies: usize,
        start_in_pv: bool,
    },
    PlayVsEngineStart(PlayVsEngine),
    PlayVsEngineStop,
    StartGameReview,
    BackClicked,
}

type CaptureSlot = Rc<RefCell<(Vec<PieceRole>, PieceColor, PieceSet, bool)>>;

struct KeyMomentPvLineRef {
    pv_root: usize,
    pv: Vec<String>,
    max_plies: usize,
    prefix: &'static str,
    tokens: Vec<String>,
    label: gtk::Label,
}

struct KeyMomentCardRef {
    node: usize,
    card: gtk::Box,
    refutation: Option<KeyMomentPvLineRef>,
    best: Option<KeyMomentPvLineRef>,
}

pub struct StudyView {
    root: gtk::Box,
    board_col: gtk::Box,
    tool_col: gtk::Box,
    context_bar: gtk::Box,
    back_btn: gtk::Button,
    study_badge_btn: gtk::Button,
    study_badge_lbl: gtk::Label,
    open_linked_study_btn: gtk::Button,
    linked_study_id: Rc<Cell<Option<i64>>>,
    save_study_btn: gtk::Button,
    top_dot: gtk::Box,
    top_player: gtk::Label,
    top_cap_area: gtk::DrawingArea,
    top_cap_data: CaptureSlot,
    top_mat_lbl: gtk::Label,
    top_result: gtk::Label,
    top_clock_box: gtk::Box,
    top_clock_lbl: gtk::Label,
    bottom_dot: gtk::Box,
    bottom_player: gtk::Label,
    bottom_cap_area: gtk::DrawingArea,
    bottom_cap_data: CaptureSlot,
    bottom_mat_lbl: gtk::Label,
    bottom_clock_box: gtk::Box,
    bottom_clock_lbl: gtk::Label,
    is_stacked: Cell<bool>,
    board: BoardWidget,
    nav_first: gtk::Button,
    nav_prev: gtk::Button,
    nav_next: gtk::Button,
    nav_last: gtk::Button,
    eval_toggle: gtk::ToggleButton,
    best_move_toggle: gtk::ToggleButton,
    tab_stack: gtk::Stack,
    tab_buttons: [(StudyTab, gtk::ToggleButton); 4],

    // Moves tab
    opening_label: gtk::Label,
    inline_comments_btn: gtk::ToggleButton,
    opening_help: gtk::MenuButton,
    moves_widget: MovesWidget,
    note_header_label: gtk::Label,
    nag_buttons: [(u8, gtk::ToggleButton); 6],
    pos_nag_menu_btn: gtk::MenuButton,
    pos_nag_label: gtk::Label,
    pos_nag_buttons: [(u8, &'static str, gtk::ToggleButton); 8],
    dictate_comment_btn: gtk::Button,
    clear_comment_btn: gtk::Button,
    comment_view: gtk::TextView,
    comment_placeholder: gtk::Label,
    draw_mode_btn: gtk::ToggleButton,
    swatch_buttons: [(AnnotationColor, gtk::ToggleButton); 4],
    marks_status_label: gtk::Label,
    clear_marks_btn: gtk::Button,
    personal_record_label: gtk::Label,

    // Explorer tab
    explorer_source_local: gtk::ToggleButton,
    explorer_source_masters: gtk::ToggleButton,
    explorer_local_controls: gtk::Box,
    explorer_db_dropdown: gtk::DropDown,
    explorer_db_names: Rc<RefCell<Vec<String>>>,
    explorer_db_labels: RefCell<Vec<String>>,
    explorer_scope_pos: gtk::ToggleButton,
    explorer_scope_eco: gtk::ToggleButton,
    explorer_vars_check: gtk::CheckButton,
    explorer_summary: gtk::Label,
    explorer_cont_box: gtk::Box,
    explorer_games_heading: gtk::Label,
    explorer_games_box: gtk::Box,

    // Engine tab
    engine_switch: gtk::Switch,
    engine_status_label: gtk::Label,
    multipv_buttons: [(usize, gtk::ToggleButton); 3],
    engine_lines_box: gtk::Box,
    play_btn: gtk::Button,
    play_side_white: gtk::ToggleButton,
    play_side_black: gtk::ToggleButton,
    play_active: Rc<Cell<bool>>,
    play_elo_spin: gtk::SpinButton,
    play_elo_check: gtk::CheckButton,
    play_status_label: gtk::Label,

    // Review tab
    review_empty_box: gtk::Box,
    review_start_btn: gtk::Button,
    review_hint_label: gtk::Label,
    review_content_box: gtk::Box,
    eval_chart: EvalChartWidget,
    time_chart_box: gtk::Box,
    time_chart: TimeChartWidget,
    key_moments_box: gtk::Box,
    moments_lane_hdr: gtk::Box,
    review_engine_switch: gtk::Switch,
    key_moment_buttons: RefCell<Vec<KeyMomentCardRef>>,
    review_details_box: gtk::Box,

    // Change tracking to preserve live board interaction and tab scroll positions
    last_position: RefCell<(usize, String)>,
    dirty_explorer: Cell<bool>,
    dirty_engine: Cell<bool>,
    dirty_review: Cell<bool>,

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
        // Suppress widget signal callbacks while constructing initial state.
        let syncing_ui = Rc::new(Cell::new(true));

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(16)
            .margin_start(14)
            .margin_end(14)
            .margin_top(10)
            .margin_bottom(12)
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

        let context_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .visible(false)
            .build();
        let back_btn = gtk::Button::builder()
            .label("← Back")
            .halign(gtk::Align::Start)
            .can_focus(false)
            .visible(false)
            .css_classes(["flat", "chess-back-pill"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            back_btn.connect_clicked(move |_| cb(StudyAction::BackClicked));
        }
        context_bar.append(&back_btn);
        context_bar.append(&gtk::Box::builder().hexpand(true).build());

        let study_badge_lbl = gtk::Label::builder()
            .label("Study")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(28)
            .build();
        let study_badge_btn = gtk::Button::builder()
            .child(&study_badge_lbl)
            .can_focus(false)
            .visible(false)
            .tooltip_text("Click to rename study (auto-saved in Studies)")
            .css_classes(["flat", "chess-chip"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            study_badge_btn.connect_clicked(move |_| cb(StudyAction::RenameActiveStudy));
        }
        context_bar.append(&study_badge_btn);

        let linked_study_id: Rc<Cell<Option<i64>>> = Rc::new(Cell::new(None));
        let open_linked_study_btn = gtk::Button::builder()
            .label("Open study")
            .can_focus(false)
            .visible(false)
            .tooltip_text("Open the unlocked study saved from this game")
            .css_classes(["flat", "chess-chip"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            let slot = Rc::clone(&linked_study_id);
            open_linked_study_btn.connect_clicked(move |_| {
                if let Some(id) = slot.get() {
                    cb(StudyAction::OpenLinkedStudy(id));
                }
            });
        }
        context_bar.append(&open_linked_study_btn);

        let save_study_btn = gtk::Button::builder()
            .label("Save as Study")
            .can_focus(false)
            .visible(false)
            .tooltip_text("Save an unlocked copy in Studies so you can freely edit the mainline")
            .css_classes(["flat", "chess-back-pill"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            save_study_btn.connect_clicked(move |_| cb(StudyAction::SaveCopyAsStudy));
        }
        context_bar.append(&save_study_btn);

        let wrap_clamp = |child: &gtk::Widget| -> adw::Clamp {
            adw::Clamp::builder()
                .maximum_size(680)
                .tightening_threshold(680)
                .unit(adw::LengthUnit::Px)
                .hexpand(true)
                .child(child)
                .build()
        };
        let back_clamp = wrap_clamp(context_bar.upcast_ref());
        context_bar
            .bind_property("visible", &back_clamp, "visible")
            .sync_create()
            .build();
        board_col.append(&back_clamp);

        let top_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["chess-player-bar"])
            .build();
        let top_dot = gtk::Box::builder()
            .valign(gtk::Align::Center)
            .css_classes(["chess-side-dot", "black"])
            .build();
        let top_player = gtk::Label::builder()
            .label("Black")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let make_captures = |init_color: PieceColor| {
            let data = Rc::new(RefCell::new((
                Vec::<PieceRole>::new(),
                init_color,
                config.piece_set,
                palette.is_light,
            )));
            let area = gtk::DrawingArea::builder()
                .content_width(0)
                .content_height(21)
                .valign(gtk::Align::Center)
                .visible(false)
                .build();
            let d = Rc::clone(&data);
            let ac = Rc::clone(&assets);
            area.set_draw_func(move |a, cr, w, h| {
                let (roles, color, set, is_light) = d.borrow().clone();
                draw_captured_pieces(
                    cr,
                    &mut ac.borrow_mut(),
                    &roles,
                    color,
                    set,
                    is_light,
                    f64::from(w),
                    f64::from(h),
                    a.scale_factor().max(1),
                );
            });
            let adv = gtk::Label::builder()
                .label("")
                .valign(gtk::Align::Center)
                .visible(false)
                .css_classes(["chess-material-adv"])
                .build();
            (area, data, adv)
        };
        let (top_cap_area, top_cap_data, top_mat_lbl) = make_captures(PieceColor::White);
        let top_result = gtk::Label::builder()
            .label("*")
            .css_classes(["chess-pill", "tabular-nums", "dim-label"])
            .build();
        let make_clock_pill = || {
            let pill = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(5)
                .valign(gtk::Align::Center)
                .halign(gtk::Align::End)
                .visible(false)
                .css_classes(["chess-clock", "inactive"])
                .build();
            let icon = gtk::Image::builder()
                .icon_name("preferences-system-time-symbolic")
                .pixel_size(12)
                .valign(gtk::Align::Center)
                .css_classes(["chess-clock-icon"])
                .build();
            let lbl = gtk::Label::builder().label("0:00").xalign(1.0).build();
            pill.append(&icon);
            pill.append(&lbl);
            (pill, lbl)
        };
        let (top_clock_box, top_clock_lbl) = make_clock_pill();
        let top_ident = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .hexpand(true)
            .build();
        top_ident.append(&top_dot);
        top_ident.append(&top_player);
        top_ident.append(&top_cap_area);
        top_ident.append(&top_mat_lbl);
        top_bar.append(&top_ident);
        top_bar.append(&top_result);
        top_bar.append(&top_clock_box);
        let top_clamp = wrap_clamp(top_bar.upcast_ref());
        board_col.append(&top_clamp);

        let board = BoardWidget::new(
            BoardRenderModel::with_defaults(
                initial.current_fen().to_string(),
                initial.board_state.turn.clone(),
                initial.board_state.check,
                initial.board_state.legal_moves.clone(),
                initial.orientation,
                initial.interaction.clone(),
                palette.clone(),
                config.board_preset,
                config.piece_set,
                config.wood_grain,
                config.coords,
                initial.show_eval_bar,
            ),
            Rc::clone(&assets),
        );
        {
            let cb = Rc::clone(&on_action);
            board.connect_move(move |uci| cb(StudyAction::PlayUci(uci)));
        }
        {
            let cb = Rc::clone(&on_action);
            board.connect_annotations(move |hls, arrs| {
                cb(StudyAction::BoardAnnotationsChanged(hls, arrs));
            });
        }
        board_col.append(board.widget());

        let bottom_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["chess-player-bar"])
            .build();
        let bottom_dot = gtk::Box::builder()
            .valign(gtk::Align::Center)
            .css_classes(["chess-side-dot", "white", "turn"])
            .build();
        let bottom_player = gtk::Label::builder()
            .label("White")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let (bottom_cap_area, bottom_cap_data, bottom_mat_lbl) = make_captures(PieceColor::Black);
        let flip_btn = gtk::Button::builder()
            .icon_name("object-flip-vertical-symbolic")
            .tooltip_text("Flip board (F)")
            .can_focus(false)
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            flip_btn.connect_clicked(move |_| cb(StudyAction::FlipBoard));
        }
        let (bottom_clock_box, bottom_clock_lbl) = make_clock_pill();
        let bottom_ident = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .hexpand(true)
            .build();
        bottom_ident.append(&bottom_dot);
        bottom_ident.append(&bottom_player);
        bottom_ident.append(&bottom_cap_area);
        bottom_ident.append(&bottom_mat_lbl);
        bottom_bar.append(&bottom_ident);
        bottom_bar.append(&flip_btn);
        bottom_bar.append(&bottom_clock_box);
        let bottom_clamp = wrap_clamp(bottom_bar.upcast_ref());
        board_col.append(&bottom_clamp);

        // Single-row compact controls below board
        let nav_bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        let nav_group = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked"])
            .build();
        let make_nav_btn = |icon: &str, tip: &str, action: StudyAction| {
            let btn = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .can_focus(false)
                .build();
            let cb = Rc::clone(&on_action);
            btn.connect_clicked(move |_| cb(action.clone()));
            nav_group.append(&btn);
            btn
        };
        let nav_first = make_nav_btn(
            "go-first-symbolic",
            "First position (Home)",
            StudyAction::StepFirst,
        );
        let nav_prev = make_nav_btn(
            "go-previous-symbolic",
            "Previous move (← / h)",
            StudyAction::StepPrev,
        );
        let nav_next = make_nav_btn(
            "go-next-symbolic",
            "Next move (→ / l)",
            StudyAction::StepNext,
        );
        let nav_last = make_nav_btn(
            "go-last-symbolic",
            "Last position (End)",
            StudyAction::StepLast,
        );
        nav_bar.append(&nav_group);
        nav_bar.append(&gtk::Box::builder().hexpand(true).build());

        let eval_toggle = gtk::ToggleButton::builder()
            .label("Eval")
            .tooltip_text("Show/hide evaluation bar")
            .can_focus(false)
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

        let best_move_toggle = gtk::ToggleButton::builder()
            .label("Engine")
            .tooltip_text("Toggle engine, best-move arrow, and Review continuations (E)")
            .can_focus(false)
            .active(initial.engine_enabled)
            .build();
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            best_move_toggle.connect_toggled(move |b| {
                if !guard.get() {
                    cb(StudyAction::EngineToggle(b.is_active()));
                }
            });
        }
        nav_bar.append(&best_move_toggle);

        // Overflow menu (secondary actions tucked cleanly away)
        let more_popover = build_board_more_popover(Rc::clone(&on_action));
        let more_btn = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Board & PGN actions")
            .can_focus(false)
            .popover(&more_popover)
            .build();
        nav_bar.append(&more_btn);
        let nav_clamp = wrap_clamp(nav_bar.upcast_ref());
        board_col.append(&nav_clamp);

        // Clamp banners & nav controls to the centered (eval bar + board) stage width.
        // Unlike dynamic margins, `adw::Clamp` never inflates the window's minimum width.
        {
            let clamps = [back_clamp, top_clamp, bottom_clamp, nav_clamp];
            board.connect_stage_width(move |stage_w| {
                for clamp in &clamps {
                    clamp.set_maximum_size(stage_w);
                    clamp.set_tightening_threshold(stage_w);
                }
            });
        }

        // ── Right Column: Tabbed Tool Pane ───────────────────────────────────
        let tool_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .width_request(420)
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
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let make_tab_btn = |tab: StudyTab| {
            let btn = gtk::ToggleButton::builder()
                .label(tab.title())
                .can_focus(false)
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
        let b_moves = make_tab_btn(StudyTab::Moves);
        let b_explorer = make_tab_btn(StudyTab::Explorer);
        let b_engine = make_tab_btn(StudyTab::Engine);
        let b_review = make_tab_btn(StudyTab::Review);
        b_explorer.set_group(Some(&b_moves));
        b_engine.set_group(Some(&b_moves));
        b_review.set_group(Some(&b_moves));
        syncing_ui.set(true);
        match initial.active_tab {
            StudyTab::Moves => b_moves.set_active(true),
            StudyTab::Explorer => b_explorer.set_active(true),
            StudyTab::Engine => b_engine.set_active(true),
            StudyTab::Review => b_review.set_active(true),
        }
        syncing_ui.set(false);
        for b in [&b_moves, &b_explorer, &b_engine, &b_review] {
            tab_bar.append(b);
        }
        tool_col.append(&tab_bar);

        let tab_stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(120)
            .hhomogeneous(false)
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
        let inline_comments_icon = gtk::Image::builder()
            .icon_name("user-available-symbolic")
            .pixel_size(13)
            .build();
        let inline_comments_btn = gtk::ToggleButton::builder()
            .child(&inline_comments_icon)
            .tooltip_text("Show inline comments inside move list (Shift+C)")
            .active(initial.show_inline_comments)
            .valign(gtk::Align::Center)
            .can_focus(false)
            .css_classes(["flat", "chess-icon-toggle"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            inline_comments_btn.connect_toggled(move |_| {
                if !guard.get() {
                    cb(StudyAction::ToggleInlineComments);
                }
            });
        }
        let opening_help = help_popover_button(
            "Opening recognition matches the deepest known position in the built-in 150-line ECO reference table, falling back to PGN headers. Right-click any move to promote variations, set mainline, or delete lines.",
        );
        opening_row.append(&opening_label);
        opening_row.append(&inline_comments_btn);
        opening_row.append(&opening_help);
        moves_page.append(&opening_row);

        let moves_widget = MovesWidget::new();
        moves_widget.set_show_inline_comments(initial.show_inline_comments);
        {
            let cb = Rc::clone(&on_action);
            moves_widget.connect_context_action(move |act| match act {
                MoveContextAction::PromoteVariation(nid) => cb(StudyAction::PromoteVariation(nid)),
                MoveContextAction::MakeMainline(nid) => cb(StudyAction::MakeMainline(nid)),
                MoveContextAction::DeleteFrom(nid) => cb(StudyAction::DeleteFromNode(nid)),
                MoveContextAction::ClearComment(nid) => cb(StudyAction::ClearNodeComment(nid)),
                MoveContextAction::ClearBoardMarks(nid) => {
                    cb(StudyAction::ClearNodeBoardMarks(nid))
                }
                MoveContextAction::CopyFen(nid) => cb(StudyAction::CopyNodeFen(nid)),
            });
        }
        moves_page.append(moves_widget.widget());

        // Multiline Note & Board Annotation card
        let note_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .margin_top(2)
            .css_classes(["chess-note-card"])
            .build();

        // Row 1: Move header + NAG glyphs (! ? !! ?? !? ?!) + Clear comment button
        let note_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .build();
        let note_header_label = gtk::Label::builder()
            .label("NOTE")
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["chess-section-label"])
            .build();
        note_hdr.append(&note_header_label);

        let nag_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(1)
            .build();
        let make_nag_btn = |nag: u8, glyph: &str, tip: &str| {
            let btn = gtk::ToggleButton::builder()
                .label(glyph)
                .tooltip_text(tip)
                .can_focus(false)
                .css_classes(["flat", "chess-nag-btn"])
                .build();
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            btn.connect_toggled(move |_| {
                if !guard.get() {
                    cb(StudyAction::ToggleMoveNag(nag));
                }
            });
            nag_row.append(&btn);
            (nag, btn)
        };
        let nag_buttons = [
            make_nag_btn(1, "!", "Good move (!)"),
            make_nag_btn(2, "?", "Mistake (?)"),
            make_nag_btn(3, "!!", "Brilliant move (!!)"),
            make_nag_btn(4, "??", "Blunder (??)"),
            make_nag_btn(5, "!?", "Interesting move (!?)"),
            make_nag_btn(6, "?!", "Dubious move (?!)"),
        ];

        // Positional evaluation NAG popover (= ∞ ⩲ ⩱ ± ∓ +− −+)
        let pos_grid = gtk::Grid::builder()
            .row_spacing(4)
            .column_spacing(4)
            .margin_start(6)
            .margin_end(6)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        let pos_pop = gtk::Popover::builder()
            .has_arrow(true)
            .autohide(true)
            .child(&pos_grid)
            .build();
        let make_pos_btn = |nag: u8, glyph: &'static str, tip: &str, col: i32, row: i32| {
            let btn = gtk::ToggleButton::builder()
                .label(glyph)
                .tooltip_text(tip)
                .width_request(36)
                .can_focus(false)
                .css_classes(["flat", "chess-nag-btn"])
                .build();
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            let pop = pos_pop.clone();
            btn.connect_toggled(move |_| {
                if !guard.get() {
                    pop.popdown();
                    cb(StudyAction::ToggleMoveNag(nag));
                }
            });
            pos_grid.attach(&btn, col, row, 1, 1);
            (nag, glyph, btn)
        };
        let pos_nag_buttons = [
            make_pos_btn(10, "=", "Equal position (=)", 0, 0),
            make_pos_btn(13, "∞", "Unclear position (∞)", 1, 0),
            make_pos_btn(14, "⩲", "Slight White advantage (⩲)", 2, 0),
            make_pos_btn(15, "⩱", "Slight Black advantage (⩱)", 3, 0),
            make_pos_btn(16, "±", "Clear White advantage (±)", 0, 1),
            make_pos_btn(17, "∓", "Clear Black advantage (∓)", 1, 1),
            make_pos_btn(18, "+−", "Winning for White (+−)", 2, 1),
            make_pos_btn(19, "−+", "Winning for Black (−+)", 3, 1),
        ];
        let pos_nag_label = gtk::Label::new(Some("±"));
        let pos_nag_menu_btn = gtk::MenuButton::builder()
            .child(&pos_nag_label)
            .tooltip_text("Positional evaluation glyphs (=, ∞, ⩲, ⩱, ±, ∓, +−, −+)")
            .popover(&pos_pop)
            .has_frame(false)
            .can_focus(false)
            .css_classes(["flat", "chess-nag-btn"])
            .build();
        nag_row.append(&pos_nag_menu_btn);
        note_hdr.append(&nag_row);

        let dictate_comment_btn = gtk::Button::builder()
            .icon_name("audio-input-microphone-symbolic")
            .tooltip_text("Dictate comment with Superwhisper")
            .can_focus(false)
            .visible(false)
            .css_classes(["flat", "chess-nag-btn"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            dictate_comment_btn.connect_clicked(move |_| cb(StudyAction::ToggleDictateComment));
        }
        note_hdr.append(&dictate_comment_btn);

        let clear_comment_btn = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Remove comment on this move")
            .can_focus(false)
            .sensitive(false)
            .css_classes(["flat", "chess-nag-btn"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            clear_comment_btn.connect_clicked(move |_| cb(StudyAction::ClearComment));
        }
        note_hdr.append(&clear_comment_btn);
        note_card.append(&note_hdr);

        // Row 2: Scrollable multiline TextView with subtle placeholder overlay
        let comment_view = gtk::TextView::builder()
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
        comment_view.update_property(&[gtk::accessible::Property::Label("Move comment")]);
        let comment_placeholder = gtk::Label::builder()
            .label("Write a note on this move…")
            .xalign(0.0)
            .yalign(0.0)
            .margin_start(9)
            .margin_top(6)
            .can_target(false)
            .css_classes(["dim-label", "caption"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            let ph = comment_placeholder.clone();
            comment_view.buffer().connect_changed(move |buf| {
                let text = buf
                    .text(&buf.start_iter(), &buf.end_iter(), false)
                    .to_string();
                ph.set_visible(text.is_empty());
                if !guard.get() {
                    cb(StudyAction::CommentChanged(text));
                }
            });
        }
        let comment_overlay = gtk::Overlay::builder().child(&comment_view).build();
        comment_overlay.add_overlay(&comment_placeholder);
        let comment_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .height_request(92)
            .hexpand(true)
            .vexpand(false)
            .propagate_natural_height(false)
            .css_classes(["chess-note-scroll"])
            .child(&comment_overlay)
            .build();
        note_card.append(&comment_scroll);

        // Row 3: Board annotation toolbar (Draw toggle + 4 color swatches + Clear marks)
        let ann_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(5)
            .build();
        let draw_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .build();
        draw_inner.append(
            &gtk::Image::builder()
                .icon_name("document-edit-symbolic")
                .pixel_size(12)
                .build(),
        );
        draw_inner.append(&gtk::Label::new(Some("Draw")));
        let draw_mode_btn = gtk::ToggleButton::builder()
            .child(&draw_inner)
            .can_focus(false)
            .tooltip_text("Draw mode: left-click to highlight square, left-drag for arrow (or right-click anytime; Shift/Ctrl/Alt change color)")
            .css_classes(["flat", "chess-draw-btn"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            draw_mode_btn.connect_toggled(move |btn| {
                if !guard.get() {
                    cb(StudyAction::ToggleDrawMode(btn.is_active()));
                }
            });
        }
        ann_row.append(&draw_mode_btn);

        let swatch_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk::Align::Center)
            .build();
        let make_swatch = |color: AnnotationColor, css: &str, group: Option<&gtk::ToggleButton>| {
            let btn = gtk::ToggleButton::builder()
                .can_focus(false)
                .valign(gtk::Align::Center)
                .tooltip_text(format!("{} highlight / arrow", color.label()))
                .css_classes(["chess-swatch", css])
                .build();
            if let Some(g) = group {
                btn.set_group(Some(g));
            }
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            btn.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(StudyAction::SetAnnotationColor(color));
                }
            });
            swatch_row.append(&btn);
            btn
        };
        let sw_g = make_swatch(AnnotationColor::Green, "green", None);
        let sw_r = make_swatch(AnnotationColor::Red, "red", Some(&sw_g));
        let sw_y = make_swatch(AnnotationColor::Yellow, "yellow", Some(&sw_g));
        let sw_b = make_swatch(AnnotationColor::Blue, "blue", Some(&sw_g));
        syncing_ui.set(true);
        sw_g.set_active(true);
        syncing_ui.set(false);
        let swatch_buttons = [
            (AnnotationColor::Green, sw_g),
            (AnnotationColor::Red, sw_r),
            (AnnotationColor::Yellow, sw_y),
            (AnnotationColor::Blue, sw_b),
        ];
        ann_row.append(&swatch_row);

        let marks_status_label = gtk::Label::builder()
            .label("Right-click board")
            .xalign(1.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        ann_row.append(&marks_status_label);

        let clear_marks_btn = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text(
                "Remove all highlights and arrows on this move (right-click a mark to remove one)",
            )
            .can_focus(false)
            .sensitive(false)
            .css_classes(["flat", "chess-nag-btn"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            clear_marks_btn.connect_clicked(move |_| cb(StudyAction::ClearBoardAnnotations));
        }
        ann_row.append(&clear_marks_btn);
        note_card.append(&ann_row);

        moves_page.append(&note_card);

        let personal_record_label = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(32)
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

        let source_strip = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .homogeneous(true)
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let explorer_source_local = gtk::ToggleButton::builder()
            .label("My games")
            .can_focus(false)
            .active(initial.explorer_source == ExplorerSource::Local)
            .tooltip_text("Explore continuations from your local databases")
            .build();
        let explorer_source_masters = gtk::ToggleButton::builder()
            .label("Masters")
            .can_focus(false)
            .active(initial.explorer_source == ExplorerSource::LichessMasters)
            .tooltip_text("Live Lichess Masters Opening Explorer (~2.5M FIDE 2200+ OTB games)")
            .build();
        explorer_source_masters.set_group(Some(&explorer_source_local));
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            explorer_source_local.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(StudyAction::ExplorerSetSource(ExplorerSource::Local));
                }
            });
        }
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            explorer_source_masters.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(StudyAction::ExplorerSetSource(
                        ExplorerSource::LichessMasters,
                    ));
                }
            });
        }
        source_strip.append(&explorer_source_local);
        source_strip.append(&explorer_source_masters);
        explorer_page.append(&source_strip);

        let explorer_local_controls = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .visible(initial.explorer_source == ExplorerSource::Local)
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
                let selected_name = names.borrow().get(dd.selected() as usize).cloned();
                if let Some(name) = selected_name {
                    let cb = Rc::clone(&cb);
                    gtk::glib::idle_add_local_once(move || cb(StudyAction::ExplorerSelectDb(name)));
                }
            });
        }
        explorer_local_controls.append(&explorer_db_dropdown);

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
        explorer_local_controls.append(&scope_row);
        explorer_page.append(&explorer_local_controls);

        let explorer_summary_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        let explorer_summary = gtk::Label::builder()
            .label("Select or import a database to explore continuations.")
            .xalign(0.0)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(24)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        let explorer_guess_pos_btn = gtk::Button::builder()
            .label("Guess from here")
            .tooltip_text("Filter Train → Guess the Move to games reaching this exact position")
            .can_focus(false)
            .valign(gtk::Align::Center)
            .css_classes(["caption"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            explorer_guess_pos_btn
                .connect_clicked(move |_| cb(StudyAction::ExplorerGuessFromPosition));
        }
        explorer_summary_row.append(&explorer_summary);
        explorer_summary_row.append(&explorer_guess_pos_btn);
        explorer_page.append(&explorer_summary_row);

        let explorer_scroll_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        let explorer_cont_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .build();
        let explorer_games_heading = gtk::Label::builder()
            .label("MATCHING GAMES")
            .xalign(0.0)
            .css_classes(["chess-section-label"])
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
            .label("Engine")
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
        engine_top.append(
            &gtk::Label::builder()
                .label("Lines")
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        engine_top.append(&mpv_group);
        engine_page.append(&engine_top);

        let engine_status_label = gtk::Label::builder()
            .label("Engine off · press E to analyze, Space to play best move")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(32)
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

        // Split side & Elo onto two compact rows so narrow Hyprland splits never overflow.
        let side_group = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .homogeneous(true)
            .css_classes(["linked"])
            .build();
        let play_side_white = gtk::ToggleButton::builder()
            .label("Play White")
            .active(true)
            .build();
        let play_side_black = gtk::ToggleButton::builder().label("Play Black").build();
        play_side_black.set_group(Some(&play_side_white));
        side_group.append(&play_side_white);
        side_group.append(&play_side_black);
        play_card.append(&side_group);

        let elo_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let play_elo_check = gtk::CheckButton::builder()
            .label("Limit Elo")
            .active(true)
            .hexpand(true)
            .build();
        let play_elo_spin = gtk::SpinButton::with_range(1320.0, 3190.0, 50.0);
        play_elo_spin.set_value(1600.0);
        play_elo_spin.set_width_chars(4);
        {
            let spin = play_elo_spin.clone();
            play_elo_check.connect_toggled(move |c| spin.set_sensitive(c.is_active()));
        }
        elo_row.append(&play_elo_check);
        elo_row.append(&play_elo_spin);
        play_card.append(&elo_row);

        let play_active = Rc::new(Cell::new(false));
        let play_footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let play_status_label = gtk::Label::builder()
            .label("Spar against local Stockfish")
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        let play_btn = gtk::Button::builder()
            .label("Play")
            .css_classes(["suggested-action"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            let white_btn = play_side_white.clone();
            let elo_chk = play_elo_check.clone();
            let elo_sp = play_elo_spin.clone();
            let is_active = Rc::clone(&play_active);
            play_btn.connect_clicked(move |_| {
                if is_active.get() {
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
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(32)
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

        let moments_header_group = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .build();
        let moments_title_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .build();
        let moments_head = gtk::Label::builder()
            .label("Key moments")
            .xalign(0.0)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .css_classes(["heading"])
            .build();
        let review_engine_lbl = gtk::Label::builder()
            .label("Engine")
            .xalign(0.0)
            .valign(gtk::Align::Center)
            .css_classes(["heading"])
            .build();
        let review_engine_switch = gtk::Switch::builder()
            .valign(gtk::Align::Center)
            .active(initial.engine_enabled)
            .tooltip_text("Toggle live evaluation and Key Moment continuations (E)")
            .build();
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            review_engine_switch.connect_active_notify(move |sw| {
                if !guard.get() {
                    cb(StudyAction::EngineToggle(sw.is_active()));
                }
            });
        }
        moments_title_row.append(&moments_head);
        moments_title_row.append(&review_engine_lbl);
        moments_title_row.append(&review_engine_switch);
        moments_header_group.append(&moments_title_row);

        let moments_lane_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .margin_start(2)
            .margin_end(2)
            .visible(false)
            .build();
        moments_lane_hdr.append(
            &gtk::Box::builder()
                .valign(gtk::Align::Center)
                .css_classes(["chess-side-dot", "white", "chess-lane-dot"])
                .build(),
        );
        moments_lane_hdr.append(
            &gtk::Label::builder()
                .label("WHITE")
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["chess-section-label"])
                .build(),
        );
        moments_lane_hdr.append(
            &gtk::Label::builder()
                .label("BLACK")
                .xalign(1.0)
                .css_classes(["chess-section-label"])
                .build(),
        );
        moments_lane_hdr.append(
            &gtk::Box::builder()
                .valign(gtk::Align::Center)
                .css_classes(["chess-side-dot", "black", "chess-lane-dot"])
                .build(),
        );
        moments_header_group.append(&moments_lane_hdr);
        review_content_box.append(&moments_header_group);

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

        // Clickable Time-per-move mirror bar chart (shown whenever game has `[%clk ...]`)
        let time_chart_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(4)
            .visible(false)
            .build();
        let time_hdr = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        time_hdr.append(
            &gtk::Label::builder()
                .label("Time per move (White ↑ · Black ↓)")
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["caption", "dim-label"])
                .build(),
        );
        time_chart_box.append(&time_hdr);
        let time_chart = TimeChartWidget::new(palette.clone());
        {
            let cb = Rc::clone(&on_action);
            time_chart.connect_select(move |node| cb(StudyAction::SelectNode(node)));
        }
        time_chart_box.append(time_chart.widget());
        review_page.append(&time_chart_box);

        tab_stack.add_named(&review_page, Some(StudyTab::Review.id()));

        tool_col.append(&tab_stack);

        root.append(&board_col);
        root.append(&tool_col);

        syncing_ui.set(false);
        let initial_pos = (initial.current_node, initial.current_fen().to_string());

        Self {
            root,
            board_col,
            tool_col,
            context_bar,
            back_btn,
            study_badge_btn,
            study_badge_lbl,
            open_linked_study_btn,
            linked_study_id,
            save_study_btn,
            top_dot,
            top_player,
            top_cap_area,
            top_cap_data,
            top_mat_lbl,
            top_result,
            top_clock_box,
            top_clock_lbl,
            bottom_dot,
            bottom_player,
            bottom_cap_area,
            bottom_cap_data,
            bottom_mat_lbl,
            bottom_clock_box,
            bottom_clock_lbl,
            is_stacked: Cell::new(false),
            board,
            nav_first,
            nav_prev,
            nav_next,
            nav_last,
            eval_toggle,
            best_move_toggle,
            tab_stack,
            tab_buttons: [
                (StudyTab::Moves, b_moves),
                (StudyTab::Explorer, b_explorer),
                (StudyTab::Engine, b_engine),
                (StudyTab::Review, b_review),
            ],
            opening_label,
            inline_comments_btn,
            opening_help,
            moves_widget,
            note_header_label,
            nag_buttons,
            pos_nag_menu_btn,
            pos_nag_label,
            pos_nag_buttons,
            dictate_comment_btn,
            clear_comment_btn,
            comment_view,
            comment_placeholder,
            draw_mode_btn,
            swatch_buttons,
            marks_status_label,
            clear_marks_btn,
            personal_record_label,
            explorer_source_local,
            explorer_source_masters,
            explorer_local_controls,
            explorer_db_dropdown,
            explorer_db_names,
            explorer_db_labels: RefCell::new(vec!["No database".into()]),
            explorer_scope_pos,
            explorer_scope_eco,
            explorer_vars_check,
            explorer_summary,
            explorer_cont_box,
            explorer_games_heading,
            explorer_games_box,
            engine_switch,
            engine_status_label,
            multipv_buttons: [(1, m1), (2, m2), (3, m3)],
            engine_lines_box,
            play_btn,
            play_side_white,
            play_side_black,
            play_active,
            play_elo_spin,
            play_elo_check,
            play_status_label,
            review_empty_box,
            review_start_btn,
            review_hint_label,
            review_content_box,
            eval_chart,
            time_chart_box,
            time_chart,
            key_moments_box,
            moments_lane_hdr,
            review_engine_switch,
            key_moment_buttons: RefCell::new(Vec::new()),
            review_details_box,
            last_position: RefCell::new(initial_pos),
            dirty_explorer: Cell::new(true),
            dirty_engine: Cell::new(true),
            dirty_review: Cell::new(true),
            syncing_ui,
            on_action,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn board(&self) -> &BoardWidget {
        &self.board
    }

    pub fn escape_board_layer(&self) -> bool {
        self.board.escape_layer()
    }

    pub fn focus_comment(&self) {
        if !self.comment_view.has_focus() {
            self.comment_view.grab_focus();
        }
    }

    pub fn current_comment_text(&self) -> String {
        let buf = self.comment_view.buffer();
        buf.text(&buf.start_iter(), &buf.end_iter(), false)
            .to_string()
    }

    pub fn insert_dictated_comment(&self, dictated: &str) {
        let buf = self.comment_view.buffer();
        let insert_mark = buf.get_insert();
        let mut iter = buf.iter_at_mark(&insert_mark);
        let before = buf.text(&buf.start_iter(), &iter, false).to_string();
        let after = buf.text(&iter, &buf.end_iter(), false).to_string();
        let chunk = crate::superwhisper::format_insertion(&before, &after, dictated);
        if !chunk.is_empty() {
            buf.insert(&mut iter, &chunk);
        }
        self.comment_view.grab_focus();
    }

    pub fn set_dictation_ui(&self, available: bool, phase: &str, shortcut: Option<&str>) {
        self.dictate_comment_btn.set_visible(available);
        if !available {
            return;
        }
        self.dictate_comment_btn
            .remove_css_class("destructive-action");
        match phase {
            "recording" => {
                self.dictate_comment_btn
                    .set_icon_name("media-playback-stop-symbolic");
                self.dictate_comment_btn.add_css_class("destructive-action");
                self.dictate_comment_btn.set_sensitive(true);
                self.dictate_comment_btn
                    .set_tooltip_text(Some("Stop Superwhisper dictation"));
            }
            "transcribing" => {
                self.dictate_comment_btn
                    .set_icon_name("audio-input-microphone-symbolic");
                self.dictate_comment_btn.set_sensitive(false);
                self.dictate_comment_btn
                    .set_tooltip_text(Some("Transcribing with Superwhisper…"));
            }
            _ => {
                self.dictate_comment_btn
                    .set_icon_name("audio-input-microphone-symbolic");
                self.dictate_comment_btn.set_sensitive(true);
                let tip = match shortcut {
                    Some(sc) if !sc.is_empty() => format!("Dictate with Superwhisper ({sc})"),
                    _ => "Dictate with Superwhisper".into(),
                };
                self.dictate_comment_btn.set_tooltip_text(Some(&tip));
            }
        }
    }

    pub fn update_inline_comment(&self, node_id: usize, comment: &str) {
        self.moves_widget.update_inline_comment(node_id, comment);
    }

    pub fn sync_context_bar(&self, st: &StudyState) {
        if let Some(ref link) = st.back_link {
            self.back_btn.set_label(&format!("← {}", link.label));
            self.back_btn.set_visible(true);
        } else {
            self.back_btn.set_visible(false);
        }

        if let Some(ref src) = st.study_source {
            let label = if src.is_draft {
                if src.title.starts_with("Draft") {
                    src.title.clone()
                } else {
                    format!("Draft · {}", src.title)
                }
            } else {
                format!("Study · {}", src.title)
            };
            self.study_badge_lbl.set_label(&label);
            self.study_badge_btn.set_tooltip_text(Some(if src.is_draft {
                "Auto-saved draft in Studies — click to rename into a saved study"
            } else {
                "Auto-saved in Studies — click to rename"
            }));
            self.study_badge_btn.set_visible(true);
        } else {
            self.study_badge_btn.set_visible(false);
        }

        if st.game_id.is_some() {
            if let Some((sid, ref title)) = st.linked_study {
                self.linked_study_id.set(Some(sid));
                self.open_linked_study_btn
                    .set_tooltip_text(Some(&format!("Open unlocked study \"{title}\"")));
                self.open_linked_study_btn.set_visible(true);
                self.save_study_btn.set_label("Save copy");
            } else {
                self.linked_study_id.set(None);
                self.open_linked_study_btn.set_visible(false);
                self.save_study_btn.set_label("Save as Study");
            }
            self.save_study_btn.set_visible(true);
        } else {
            self.linked_study_id.set(None);
            self.open_linked_study_btn.set_visible(false);
            self.save_study_btn.set_visible(false);
        }

        let show_bar = st.back_link.is_some() || st.game_id.is_some() || st.study_source.is_some();
        self.context_bar.set_visible(show_bar);
    }

    pub fn disable_transitions_for_capture(&self) {
        self.tab_stack
            .set_transition_type(gtk::StackTransitionType::None);
    }

    /// Switches between wide (`>= 1100px`), compact side-by-side (`760..1099px`),
    /// and vertical Hyprland narrow tile layout (`< 760px`).
    pub fn set_layout_width(&self, stacked: bool, compact_pane: bool) {
        self.is_stacked.set(stacked);
        if stacked {
            self.top_cap_area.set_visible(false);
            self.bottom_cap_area.set_visible(false);
            self.root.set_orientation(gtk::Orientation::Vertical);
            self.root.set_spacing(10);
            self.root.set_margin_start(10);
            self.root.set_margin_end(10);
            self.tool_col.set_width_request(-1);
            self.tool_col.set_hexpand(true);
            self.tool_col.set_height_request(140);
            self.board_col.set_vexpand(true);
        } else {
            self.root.set_orientation(gtk::Orientation::Horizontal);
            self.root.set_spacing(if compact_pane { 12 } else { 18 });
            self.root
                .set_margin_start(if compact_pane { 10 } else { 18 });
            self.root.set_margin_end(if compact_pane { 10 } else { 18 });
            self.tool_col
                .set_width_request(if compact_pane { 336 } else { 420 });
            self.tool_col.set_hexpand(false);
            self.tool_col.set_height_request(-1);
            self.board_col.set_vexpand(true);
        }
    }

    pub fn set_databases(&self, dbs: &[(String, u64)], selected: Option<&str>) {
        self.syncing_ui.set(true);
        let (labels, idx) = {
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
            let idx = selected
                .and_then(|s| names.iter().position(|n| n == s))
                .unwrap_or(0) as u32;
            (labels, idx)
        };
        if *self.explorer_db_labels.borrow() != labels {
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            let model = gtk::StringList::new(&refs);
            self.explorer_db_dropdown.set_model(Some(&model));
            *self.explorer_db_labels.borrow_mut() = labels;
        }
        if self.explorer_db_dropdown.selected() != idx {
            self.explorer_db_dropdown.set_selected(idx);
        }
        self.explorer_db_dropdown.set_sensitive(!dbs.is_empty());
        self.syncing_ui.set(false);
    }

    pub fn sync(
        &self,
        st: &StudyState,
        config: &AppConfig,
        palette: &OmarchyPalette,
        review_running: bool,
        flags: SyncFlags,
    ) {
        self.syncing_ui.set(true);

        if flags.explorer {
            self.dirty_explorer.set(true);
        }
        if flags.engine {
            self.dirty_engine.set(true);
        }
        if flags.review {
            self.dirty_review.set(true);
        }

        // Context bar (Back pill + active Study/Draft pill or Save as Study / Open study pills)
        self.sync_context_bar(st);

        // Player banners + true-color piece dots + crisp status/result pill
        let (top, bottom) = st.player_banners();
        let turn_side = if st.board_state.turn == "black" {
            PieceColor::Black
        } else {
            PieceColor::White
        };
        let is_over = st.board_state.checkmate || st.board_state.stalemate;
        let style_dot = |dot: &gtk::Box, side: PieceColor| {
            dot.remove_css_class("white");
            dot.remove_css_class("black");
            dot.remove_css_class("turn");
            dot.add_css_class(if side == PieceColor::White {
                "white"
            } else {
                "black"
            });
            if !is_over && side == turn_side {
                dot.add_css_class("turn");
            }
        };
        style_dot(&self.top_dot, top.side);
        style_dot(&self.bottom_dot, bottom.side);
        let format_banner = |b: &chess_state::study::PlayerBanner| match &b.elo {
            Some(elo) => format!("{} ({elo})", b.name),
            None => b.name.clone(),
        };
        self.top_player.set_label(&format_banner(&top));
        self.bottom_player.set_label(&format_banner(&bottom));

        // Captured pieces silhouettes (SVG via AssetCache) + material imbalance (`+N`)
        let mat = st.material_balance();
        let stacked = self.is_stacked.get();
        let sync_captures = |area: &gtk::DrawingArea,
                             slot: &CaptureSlot,
                             adv_lbl: &gtk::Label,
                             side: PieceColor| {
            let captured = mat.captured_for(side);
            let piece_color = match side {
                PieceColor::White => PieceColor::Black,
                PieceColor::Black => PieceColor::White,
            };
            let show_icons = !stacked && !captured.is_empty();
            if show_icons {
                let target_w = captured_strip_width(captured).min(154);
                area.set_content_width(target_w);
                let mut cur = slot.borrow_mut();
                if cur.0.as_slice() != captured
                    || cur.1 != piece_color
                    || cur.2 != config.piece_set
                    || cur.3 != palette.is_light
                {
                    *cur = (
                        captured.to_vec(),
                        piece_color,
                        config.piece_set,
                        palette.is_light,
                    );
                    drop(cur);
                    area.queue_draw();
                }
            }
            area.set_visible(show_icons);
            let adv = mat.advantage_for(side);
            if adv > 0 {
                adv_lbl.set_label(&format!("+{adv}"));
                adv_lbl.set_visible(true);
            } else {
                adv_lbl.set_visible(false);
            }
        };
        sync_captures(
            &self.top_cap_area,
            &self.top_cap_data,
            &self.top_mat_lbl,
            top.side,
        );
        sync_captures(
            &self.bottom_cap_area,
            &self.bottom_cap_data,
            &self.bottom_mat_lbl,
            bottom.side,
        );
        let status_pill = if st.board_state.checkmate {
            if st.board_state.turn == "white" {
                "Mate · 0-1"
            } else {
                "Mate · 1-0"
            }
        } else if st.board_state.stalemate {
            "Stalemate · ½-½"
        } else if st.board_state.check {
            "Check"
        } else {
            match st.result_tag() {
                "1/2-1/2" => "½-½",
                "*" => {
                    if st.board_state.turn == "white" {
                        "White to move"
                    } else {
                        "Black to move"
                    }
                }
                other => other,
            }
        };
        self.top_result.set_label(status_pill);
        self.top_result.remove_css_class("active");
        if st.board_state.check || st.board_state.checkmate {
            self.top_result.add_css_class("active");
        }

        // Chess.com-style digital player clocks (visible only on games with `[%clk ...]` tags)
        let at_decided_end = is_over
            || (st.result_tag() != "*"
                && st
                    .game
                    .nodes
                    .get(st.current_node)
                    .is_some_and(|n| n.children.is_empty()));
        if let Some(clocks) = st.current_clocks() {
            let apply_clock = |pill: &gtk::Box, lbl: &gtk::Label, side: PieceColor| {
                let (secs, last_spent, side_name) = match side {
                    PieceColor::White => (clocks.white_secs, clocks.white_last_spent, "White"),
                    PieceColor::Black => (clocks.black_secs, clocks.black_last_spent, "Black"),
                };
                let Some(s) = secs else {
                    pill.set_visible(false);
                    return;
                };
                lbl.set_label(&chess_state::moves::format_clock_pill(s));
                pill.remove_css_class("white");
                pill.remove_css_class("black");
                pill.remove_css_class("active");
                pill.remove_css_class("inactive");
                pill.remove_css_class("low");
                pill.remove_css_class("critical");
                pill.add_css_class(if side == PieceColor::White {
                    "white"
                } else {
                    "black"
                });
                let is_active = !at_decided_end && side == turn_side;
                pill.add_css_class(if is_active { "active" } else { "inactive" });
                if s < 20.0 {
                    pill.add_css_class("critical");
                } else if s < 60.0 {
                    pill.add_css_class("low");
                }
                let mut tip = format!(
                    "{side_name} clock: {}",
                    chess_state::moves::format_clock_exact(s)
                );
                if let Some(sp) = last_spent {
                    tip.push_str(&format!(
                        " · Last move: {}",
                        chess_state::moves::format_think_time(sp)
                    ));
                }
                if let Some(ref tc) = clocks.time_control_label {
                    tip.push_str(&format!(" · Time control: {tc}"));
                }
                pill.set_tooltip_text(Some(&tip));
                pill.set_visible(true);
            };
            apply_clock(&self.top_clock_box, &self.top_clock_lbl, top.side);
            apply_clock(&self.bottom_clock_box, &self.bottom_clock_lbl, bottom.side);
        } else {
            self.top_clock_box.set_visible(false);
            self.bottom_clock_box.set_visible(false);
        }

        // Navigation button availability
        let can_back = st.current_node > 0;
        let can_forward = st
            .game
            .nodes
            .get(st.current_node)
            .is_some_and(|n| !n.children.is_empty());
        self.nav_first.set_sensitive(can_back);
        self.nav_prev.set_sensitive(can_back);
        self.nav_next.set_sensitive(can_forward);
        self.nav_last.set_sensitive(can_forward);

        // Eval bar & synced live-engine toggles
        self.eval_toggle.set_active(st.show_eval_bar);
        self.best_move_toggle.set_active(st.engine_enabled);
        self.engine_switch.set_active(st.engine_enabled);
        self.review_engine_switch.set_active(st.engine_enabled);
        let displayed_eval = st.displayed_eval();

        // Board widget — preserve live drag, selection, arrows, focus cursor & promotion popover
        // across background engine/explorer/theme updates; only reset when position changes.
        let current_fen = st.current_fen();
        let position_changed = {
            let mut prev = self.last_position.borrow_mut();
            if prev.0 != st.current_node || prev.1 != current_fen {
                *prev = (st.current_node, current_fen.to_string());
                true
            } else {
                false
            }
        };
        let engine_arrow = if st.engine_enabled {
            st.engine_result
                .as_ref()
                .and_then(|r| parse_uci_squares(&r.best_move))
        } else {
            None
        };
        let input_locked = st.is_engine_turn_to_play();
        self.board.update(position_changed, |m| {
            m.fen = current_fen.to_string();
            m.turn = st.board_state.turn.clone();
            m.in_check = st.board_state.check;
            m.legal_moves = st.board_state.legal_moves.clone();
            m.orientation = st.orientation;
            if position_changed {
                m.interaction = st.interaction.clone();
            } else {
                m.interaction.last_move = st.interaction.last_move;
                m.interaction.highlights = st.interaction.highlights.clone();
                m.interaction.arrows = st.interaction.arrows.clone();
                m.interaction.preserve_annotations = true;
            }
            m.palette = palette.clone();
            m.preset = config.board_preset;
            m.piece_set = config.piece_set;
            m.wood_grain = config.wood_grain;
            m.coords = config.coords;
            m.engine_arrow = engine_arrow;
            m.show_eval_bar = st.show_eval_bar;
            m.eval_score = displayed_eval;
            m.input_locked = input_locked;
            m.annotation_color = st.annotation_color;
            m.draw_mode = st.draw_mode;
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
        self.inline_comments_btn.set_active(st.show_inline_comments);
        self.moves_widget
            .set_show_inline_comments(st.show_inline_comments);
        self.moves_widget
            .set_mainline_locked(st.is_mainline_locked());
        self.opening_help.set_visible(true);

        let move_lbl = st.current_move_label();
        self.note_header_label
            .set_label(&format!("NOTE · {move_lbl}"));

        let cur_nags = st.current_nags();
        let can_nag = st.current_node > 0;
        for (nag, btn) in &self.nag_buttons {
            btn.set_sensitive(can_nag);
            btn.set_active(can_nag && cur_nags.contains(nag));
        }
        let mut active_pos_glyph: Option<&'static str> = None;
        for (nag, glyph, btn) in &self.pos_nag_buttons {
            let active = can_nag && cur_nags.contains(nag);
            btn.set_sensitive(can_nag);
            btn.set_active(active);
            if active {
                active_pos_glyph = Some(*glyph);
            }
        }
        self.pos_nag_menu_btn.set_sensitive(can_nag);
        self.pos_nag_label
            .set_label(active_pos_glyph.unwrap_or("±"));
        if active_pos_glyph.is_some() {
            self.pos_nag_menu_btn.add_css_class("active");
        } else {
            self.pos_nag_menu_btn.remove_css_class("active");
        }

        let visible_comment = st.current_comment();
        let buf = self.comment_view.buffer();
        let cur_buf_text = buf
            .text(&buf.start_iter(), &buf.end_iter(), false)
            .to_string();
        if (position_changed || !self.comment_view.has_focus()) && cur_buf_text != visible_comment {
            buf.set_text(&visible_comment);
        }
        let has_note = if self.comment_view.has_focus() && !position_changed {
            !cur_buf_text.trim().is_empty()
        } else {
            !visible_comment.is_empty()
        };
        self.comment_placeholder.set_visible(
            if self.comment_view.has_focus() && !position_changed {
                cur_buf_text.is_empty()
            } else {
                visible_comment.is_empty()
            },
        );
        self.clear_comment_btn.set_sensitive(has_note);
        if has_note {
            self.clear_comment_btn.add_css_class("destructive-action");
        } else {
            self.clear_comment_btn
                .remove_css_class("destructive-action");
        }

        self.draw_mode_btn.set_active(st.draw_mode);
        for (col, btn) in &self.swatch_buttons {
            if *col == st.annotation_color && !btn.is_active() {
                btn.set_active(true);
            }
        }
        let mark_count = st.current_board_mark_count();
        self.marks_status_label.set_label(&match mark_count {
            0 if st.draw_mode => "Click / drag board".into(),
            0 => "Right-click board".into(),
            1 => "1 mark".into(),
            n => format!("{n} marks"),
        });
        self.clear_marks_btn.set_sensitive(mark_count > 0);
        if mark_count > 0 {
            self.clear_marks_btn.add_css_class("destructive-action");
        } else {
            self.clear_marks_btn.remove_css_class("destructive-action");
        }
        if let Some(ref headline) = st.personal_record {
            self.personal_record_label.set_label(headline);
            self.personal_record_label.set_visible(true);
        } else {
            self.personal_record_label.set_visible(false);
        }

        if flags.rebuild_moves {
            let rows = st.move_rows();
            let cb = Rc::clone(&self.on_action);
            self.moves_widget.render(
                &rows,
                st.current_node,
                Rc::new(move |node_id| cb(StudyAction::SelectNode(node_id))),
            );
        } else if position_changed {
            self.moves_widget.set_active_node(st.current_node);
        }

        // Only rebuild visible right-pane tab when dirty (preserves scroll positions & CPU).
        match st.active_tab {
            StudyTab::Moves => {}
            StudyTab::Explorer => {
                self.explorer_scope_pos
                    .set_active(st.explorer_scope == ExplorerScope::Position);
                self.explorer_scope_eco
                    .set_active(st.explorer_scope == ExplorerScope::OpeningEco);
                self.explorer_vars_check.set_active(st.explorer_variations);
                if self.dirty_explorer.replace(false) {
                    self.render_explorer(st, palette);
                }
            }
            StudyTab::Engine => {
                self.engine_switch.set_active(st.engine_enabled);
                for (n, btn) in &self.multipv_buttons {
                    if *n == st.multipv {
                        btn.set_active(true);
                    }
                }
                if self.dirty_engine.replace(false) {
                    self.render_engine(st);
                }
                self.sync_play_controls(st);
            }
            StudyTab::Review => {
                self.review_engine_switch.set_active(st.engine_enabled);
                if self.dirty_review.replace(false) {
                    self.render_review(st, palette, review_running);
                } else if position_changed && let Some(ref summary) = st.review_summary {
                    self.eval_chart
                        .update(summary.points.clone(), st.current_node, palette);
                    self.sync_active_key_moment(st, palette);
                }
            }
        }

        self.syncing_ui.set(false);
    }

    fn sync_play_controls(&self, st: &StudyState) {
        if let Some(mode) = st.play_vs_engine {
            self.play_active.set(true);
            self.play_btn.set_label("Stop");
            self.play_btn.remove_css_class("suggested-action");
            self.play_btn.add_css_class("destructive-action");
            let side_str = if mode.human_side == PieceColor::White {
                "White"
            } else {
                "Black"
            };
            let elo_str = mode
                .elo
                .map(|e| format!(" · {e} Elo"))
                .unwrap_or_else(|| " · full strength".into());
            let turn_hint = if st.is_engine_turn_to_play() {
                " · thinking…"
            } else {
                " · your turn"
            };
            self.play_status_label
                .set_label(&format!("Playing {side_str}{elo_str}{turn_hint}"));
            self.play_side_white.set_sensitive(false);
            self.play_side_black.set_sensitive(false);
            self.play_elo_check.set_sensitive(false);
            self.play_elo_spin.set_sensitive(false);
        } else {
            self.play_active.set(false);
            self.play_btn.set_label("Play");
            self.play_btn.remove_css_class("destructive-action");
            self.play_btn.add_css_class("suggested-action");
            self.play_status_label
                .set_label("Spar against local Stockfish");
            self.play_side_white.set_sensitive(true);
            self.play_side_black.set_sensitive(true);
            self.play_elo_check.set_sensitive(true);
            self.play_elo_spin
                .set_sensitive(self.play_elo_check.is_active());
        }
    }

    fn render_explorer(&self, st: &StudyState, palette: &OmarchyPalette) {
        clear_box(&self.explorer_cont_box);
        clear_box(&self.explorer_games_box);

        let is_masters = st.explorer_source == ExplorerSource::LichessMasters;
        self.explorer_source_local.set_active(!is_masters);
        self.explorer_source_masters.set_active(is_masters);
        self.explorer_local_controls.set_visible(!is_masters);
        self.explorer_games_heading.set_label(if is_masters {
            "TOP MASTER GAMES"
        } else {
            "MATCHING GAMES"
        });

        if let Some(ref err) = st.explorer_error {
            self.explorer_summary.set_label(err);
            return;
        }

        if is_masters {
            let Some(ref res) = st.master_explorer_result else {
                self.explorer_summary.set_label("Querying Lichess Masters…");
                return;
            };
            let total = res.total();
            let opening_part = match (res.opening_eco.as_deref(), res.opening_name.as_deref()) {
                (Some(eco), Some(name)) => format!(" · {eco} {name}"),
                (None, Some(name)) => format!(" · {name}"),
                (Some(eco), None) => format!(" · {eco}"),
                (None, None) => String::new(),
            };
            self.explorer_summary.set_label(&format!(
                "{} master games{opening_part}",
                format_thousands(total)
            ));

            if res.moves.is_empty() {
                self.explorer_cont_box.append(
                    &gtk::Label::builder()
                        .label("No master games reached this position.")
                        .xalign(0.0)
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
            } else {
                let hdr = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(6)
                    .margin_start(8)
                    .margin_end(8)
                    .margin_bottom(2)
                    .build();
                hdr.append(
                    &gtk::Label::builder()
                        .label("MOVE")
                        .width_chars(6)
                        .xalign(0.0)
                        .css_classes(["chess-section-label"])
                        .build(),
                );
                hdr.append(
                    &gtk::Label::builder()
                        .label("GAMES")
                        .width_chars(5)
                        .xalign(1.0)
                        .css_classes(["chess-section-label"])
                        .build(),
                );
                hdr.append(
                    &gtk::Label::builder()
                        .label("AVG")
                        .width_chars(4)
                        .xalign(1.0)
                        .css_classes(["chess-section-label"])
                        .build(),
                );
                hdr.append(
                    &gtk::Label::builder()
                        .label("W / D / B")
                        .hexpand(true)
                        .xalign(0.5)
                        .css_classes(["chess-section-label"])
                        .build(),
                );
                self.explorer_cont_box.append(&hdr);

                for mv in res.moves.iter().take(12) {
                    let row_box = gtk::Box::builder()
                        .orientation(gtk::Orientation::Horizontal)
                        .spacing(6)
                        .build();
                    row_box.append(
                        &gtk::Label::builder()
                            .label(&mv.san)
                            .width_chars(6)
                            .xalign(0.0)
                            .css_classes(["heading", "tabular-nums"])
                            .build(),
                    );
                    row_box.append(
                        &gtk::Label::builder()
                            .label(format_compact_count(mv.total()))
                            .width_chars(5)
                            .xalign(1.0)
                            .css_classes(["chess-wdl-label"])
                            .build(),
                    );
                    let avg_str = mv
                        .average_rating
                        .map(|r| r.to_string())
                        .unwrap_or_else(|| "—".into());
                    row_box.append(
                        &gtk::Label::builder()
                            .label(&avg_str)
                            .width_chars(4)
                            .xalign(1.0)
                            .css_classes(["caption", "dim-label", "tabular-nums"])
                            .build(),
                    );
                    row_box.append(&make_wdl_bar(mv.white, mv.draws, mv.black, palette.clone()));

                    let btn = gtk::Button::builder()
                        .can_focus(false)
                        .css_classes(["flat", "chess-row-btn"])
                        .child(&row_box)
                        .build();
                    let uci = mv.uci.clone();
                    let cb = Rc::clone(&self.on_action);
                    btn.connect_clicked(move |_| cb(StudyAction::PlayUci(uci.clone())));
                    self.explorer_cont_box.append(&btn);
                }
            }

            if res.top_games.is_empty() {
                self.explorer_games_box.append(
                    &gtk::Label::builder()
                        .label("No top master games listed for this position.")
                        .xalign(0.0)
                        .css_classes(["dim-label", "caption"])
                        .build(),
                );
            } else {
                for g in res.top_games.iter().take(12) {
                    let line = gtk::Box::builder()
                        .orientation(gtk::Orientation::Horizontal)
                        .spacing(6)
                        .build();
                    let title = gtk::Label::builder()
                        .label(format!("{} – {}", g.white_name, g.black_name))
                        .xalign(0.0)
                        .hexpand(true)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .build();
                    let year_txt = g.year.map(|y| y.to_string()).unwrap_or_default();
                    let meta_str = if year_txt.is_empty() {
                        g.result_label().to_string()
                    } else {
                        format!("{} · {year_txt}", g.result_label())
                    };
                    let meta = gtk::Label::builder()
                        .label(&meta_str)
                        .css_classes(["caption", "dim-label", "tabular-nums"])
                        .build();
                    line.append(&title);
                    line.append(&meta);

                    let w_elo = g
                        .white_rating
                        .map(|r| format!(" ({r})"))
                        .unwrap_or_default();
                    let b_elo = g
                        .black_rating
                        .map(|r| format!(" ({r})"))
                        .unwrap_or_default();
                    let btn = gtk::Button::builder()
                        .hexpand(true)
                        .can_focus(false)
                        .tooltip_text(format!(
                            "{}{w_elo} – {}{b_elo} · Open in Study & save to Lichess Masters",
                            g.white_name, g.black_name
                        ))
                        .css_classes(["flat", "chess-row-btn"])
                        .child(&line)
                        .build();
                    let id = g.id.clone();
                    let cb = Rc::clone(&self.on_action);
                    btn.connect_clicked(move |_| {
                        cb(StudyAction::ExplorerOpenMasterGame(id.clone()))
                    });

                    let gtm_btn = gtk::Button::builder()
                        .icon_name("media-playback-start-symbolic")
                        .can_focus(false)
                        .valign(gtk::Align::Center)
                        .tooltip_text("Guess the Move from this position (playing as winner)")
                        .css_classes(["flat"])
                        .build();
                    let id_gtm = g.id.clone();
                    let cb_gtm = Rc::clone(&self.on_action);
                    gtm_btn.connect_clicked(move |_| {
                        cb_gtm(StudyAction::ExplorerGuessMasterGame(id_gtm.clone()))
                    });

                    let row_wrap = gtk::Box::builder()
                        .orientation(gtk::Orientation::Horizontal)
                        .spacing(2)
                        .build();
                    row_wrap.append(&btn);
                    row_wrap.append(&gtm_btn);
                    self.explorer_games_box.append(&row_wrap);
                }
            }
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
        let unfinished_part = if res.outcomes.unfinished > 0 {
            format!(" · * {}", res.outcomes.unfinished)
        } else {
            String::new()
        };
        self.explorer_summary.set_label(&format!(
            "{total} games · W {} · D {} · B {}{unfinished_part} ({:.0} ms)",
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
            let hdr = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .margin_start(8)
                .margin_end(8)
                .margin_bottom(2)
                .build();
            hdr.append(
                &gtk::Label::builder()
                    .label("MOVE")
                    .width_chars(6)
                    .xalign(0.0)
                    .css_classes(["chess-section-label"])
                    .build(),
            );
            hdr.append(
                &gtk::Label::builder()
                    .label("GAMES")
                    .width_chars(6)
                    .xalign(1.0)
                    .css_classes(["chess-section-label"])
                    .build(),
            );
            hdr.append(
                &gtk::Label::builder()
                    .label("W / D / B")
                    .hexpand(true)
                    .xalign(0.5)
                    .css_classes(["chess-section-label"])
                    .build(),
            );
            self.explorer_cont_box.append(&hdr);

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
                    .css_classes(["chess-wdl-label"])
                    .build();
                let bar = make_wdl_bar(cont.white, cont.draws, cont.black, palette.clone());
                row_box.append(&san);
                row_box.append(&count);
                row_box.append(&bar);

                let btn = gtk::Button::builder()
                    .can_focus(false)
                    .css_classes(["flat", "chess-row-btn"])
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
                let pretty_result = if g.result == "1/2-1/2" {
                    "½-½"
                } else {
                    g.result.as_str()
                };
                let meta = gtk::Label::builder()
                    .label(format!(
                        "{pretty_result} · {}",
                        g.date.get(..4).unwrap_or(&g.date)
                    ))
                    .css_classes(["caption", "dim-label", "tabular-nums"])
                    .build();
                line.append(&title);
                line.append(&meta);

                let btn = gtk::Button::builder()
                    .hexpand(true)
                    .can_focus(false)
                    .css_classes(["flat", "chess-row-btn"])
                    .child(&line)
                    .build();
                let gid = g.id;
                let node = g.node;
                let cb = Rc::clone(&self.on_action);
                btn.connect_clicked(move |_| cb(StudyAction::ExplorerOpenGame(gid, node)));

                let gtm_btn = gtk::Button::builder()
                    .icon_name("media-playback-start-symbolic")
                    .can_focus(false)
                    .valign(gtk::Align::Center)
                    .tooltip_text("Guess the Move from this position (playing as winner)")
                    .css_classes(["flat"])
                    .build();
                let cb_gtm = Rc::clone(&self.on_action);
                gtm_btn.connect_clicked(move |_| cb_gtm(StudyAction::ExplorerGuessGame(gid, node)));

                let row_wrap = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(2)
                    .build();
                row_wrap.append(&btn);
                row_wrap.append(&gtm_btn);
                self.explorer_games_box.append(&row_wrap);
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
                return;
            }
            EngineWorkerState::Stopping { .. } => {
                self.engine_status_label.set_label("Stopping…");
                return;
            }
            EngineWorkerState::Idle => {
                if !st.engine_enabled {
                    self.engine_status_label
                        .set_label("Engine off · press E to analyze, Space to play best move");
                    return;
                }
                if st.board_state.checkmate {
                    self.engine_status_label
                        .set_label("Checkmate — no legal moves");
                    return;
                }
                if st.board_state.stalemate {
                    self.engine_status_label.set_label("Stalemate — draw");
                    return;
                }
                if st.board_state.legal_moves.is_empty() {
                    self.engine_status_label
                        .set_label("No legal moves in this position");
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
            // Non-breaking hyphen keeps castling notation (`O‑O‑O`) intact when lines wrap.
            let san_line = st.format_pv_san(&var.pv, 8).replace('-', "\u{2011}");
            let row = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .css_classes(["chess-key-moment"])
                .build();
            let eval_side_cls = if let Some(m) = score.mate_white {
                match m.cmp(&0) {
                    std::cmp::Ordering::Greater => Some("white"),
                    std::cmp::Ordering::Less => Some("black"),
                    std::cmp::Ordering::Equal => None,
                }
            } else {
                match score.cp_white {
                    Some(cp) if cp >= 5 => Some("white"),
                    Some(cp) if cp <= -5 => Some("black"),
                    _ => None,
                }
            };
            let badge = gtk::Label::builder()
                .label(score.format_label())
                .width_chars(6)
                .margin_top(4)
                .valign(gtk::Align::Start)
                .css_classes(["chess-pill", "chess-eval-pill", "tabular-nums"])
                .build();
            if let Some(side_cls) = eval_side_cls {
                badge.add_css_class(side_cls);
            }
            let pv_btn = gtk::Button::builder()
                .hexpand(true)
                .can_focus(false)
                .css_classes(["flat"])
                .tooltip_text("Click to play first move")
                .child(
                    &gtk::Label::builder()
                        .label(san_line)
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

    fn render_review(&self, st: &StudyState, palette: &OmarchyPalette, review_running: bool) {
        let time_points = chess_state::moves::extract_move_times(&st.game);
        if time_points.is_empty() {
            self.time_chart_box.set_visible(false);
        } else {
            self.time_chart
                .update(time_points, st.current_node, palette);
            self.time_chart_box.set_visible(true);
        }

        let Some(ref summary) = st.review_summary else {
            self.review_empty_box.set_visible(true);
            self.review_content_box.set_visible(false);
            let can_review = !review_running
                && st.game_id.is_some()
                && !matches!(st.engine_state, EngineWorkerState::Unset);
            self.review_start_btn.set_sensitive(can_review);
            self.review_start_btn.set_label(if review_running {
                "Reviewing…"
            } else {
                "Review this game"
            });
            self.review_hint_label.set_label(if review_running {
                "Analyzing with local Stockfish — you can keep browsing moves while it finishes."
            } else if st.game_id.is_none() {
                "Open a saved database game from Games or Explorer to run and store a full-game review."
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
        self.key_moment_buttons.borrow_mut().clear();
        self.moments_lane_hdr
            .set_visible(!summary.key_moments.is_empty());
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
                let is_black = moment.side.eq_ignore_ascii_case("black");
                let side_cls = if is_black { "black" } else { "white" };
                let side_label = if is_black { "Black" } else { "White" };
                let moment_grade_cls = match moment.grade {
                    MoveGrade::Brilliant => "moment-brilliant",
                    MoveGrade::Great => "moment-great",
                    MoveGrade::Mistake => "moment-mistake",
                    MoveGrade::Blunder => "moment-blunder",
                    _ => "moment-mistake",
                };
                let text_xalign = if is_black { 1.0 } else { 0.0 };
                let text_justify = if is_black {
                    gtk::Justification::Right
                } else {
                    gtk::Justification::Left
                };

                let pill_col = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(3)
                    .valign(gtk::Align::Center)
                    .width_request(76)
                    .build();
                let side_pill = gtk::Label::builder()
                    .label(side_label)
                    .halign(gtk::Align::Fill)
                    .xalign(0.5)
                    .css_classes(["chess-side-pill", side_cls])
                    .build();
                let grade_pill = gtk::Label::builder()
                    .label(moment.grade.label())
                    .halign(gtk::Align::Fill)
                    .xalign(0.5)
                    .css_classes([moment.grade.css_class(), "chess-moment-grade"])
                    .build();
                pill_col.append(&side_pill);
                pill_col.append(&grade_pill);

                let target = moment.node;
                let pre_node = moment.pre_node;
                let show_continuations = st.engine_enabled;
                let has_refutation = show_continuations
                    && !moment.refutation_pv_tokens.is_empty()
                    && !moment.refutation_pv.is_empty();
                let has_best = show_continuations
                    && !moment.best_pv_tokens.is_empty()
                    && !moment.best_pv.is_empty();

                // Clicking the card header/pills always jumps (or reverts) directly to
                // the key moment move itself; clicking `Allows:` / `Best:` / `Line:` steps
                // through that continuation on the board.
                let card_tip = if !show_continuations {
                    format!(
                        "Jump to {} · enable Engine (E) to show continuations",
                        moment.move_label
                    )
                } else {
                    format!("Jump to {}", moment.move_label)
                };
                let pill_btn = gtk::Button::builder()
                    .can_focus(false)
                    .valign(gtk::Align::Fill)
                    .css_classes(["flat", "chess-moment-hit"])
                    .tooltip_text(&card_tip)
                    .child(&pill_col)
                    .build();
                pill_btn.set_cursor_from_name(Some("pointer"));
                {
                    let cb = Rc::clone(&self.on_action);
                    pill_btn.connect_clicked(move |_| cb(StudyAction::SelectNode(target)));
                }

                let move_btn_child: gtk::Widget = if show_continuations {
                    let move_row = gtk::Box::builder()
                        .orientation(gtk::Orientation::Horizontal)
                        .spacing(6)
                        .halign(if is_black {
                            gtk::Align::End
                        } else {
                            gtk::Align::Start
                        })
                        .build();
                    let move_lbl = gtk::Label::builder()
                        .label(&moment.move_label)
                        .css_classes(["tabular-nums", "chess-moment-move"])
                        .build();
                    let loss_lbl = gtk::Label::builder()
                        .label(&moment.loss_label)
                        .valign(gtk::Align::Baseline)
                        .css_classes(["caption", "dim-label", "tabular-nums"])
                        .build();
                    if is_black {
                        move_row.append(&loss_lbl);
                        move_row.append(&move_lbl);
                    } else {
                        move_row.append(&move_lbl);
                        move_row.append(&loss_lbl);
                    }
                    move_row.upcast()
                } else {
                    let summary_col = gtk::Box::builder()
                        .orientation(gtk::Orientation::Vertical)
                        .spacing(2)
                        .hexpand(true)
                        .build();
                    summary_col.append(
                        &gtk::Label::builder()
                            .label(&moment.move_label)
                            .xalign(text_xalign)
                            .justify(text_justify)
                            .css_classes(["tabular-nums", "chess-moment-move"])
                            .build(),
                    );
                    summary_col.append(
                        &gtk::Label::builder()
                            .label(&moment.loss_label)
                            .xalign(text_xalign)
                            .justify(text_justify)
                            .css_classes(["caption", "dim-label", "tabular-nums"])
                            .build(),
                    );
                    summary_col.upcast()
                };
                let move_btn = gtk::Button::builder()
                    .can_focus(false)
                    .hexpand(true)
                    .halign(gtk::Align::Fill)
                    .css_classes(["flat", "chess-moment-header-btn"])
                    .tooltip_text(&card_tip)
                    .child(&move_btn_child)
                    .build();
                move_btn.set_cursor_from_name(Some("pointer"));
                {
                    let cb = Rc::clone(&self.on_action);
                    move_btn.connect_clicked(move |_| cb(StudyAction::SelectNode(target)));
                }

                let text_col = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(1)
                    .hexpand(true)
                    .valign(gtk::Align::Center)
                    .build();
                text_col.append(&move_btn);

                let make_pv_row = |prefix: &'static str,
                                   line_san: &str,
                                   tokens: &[String],
                                   pv_root: usize,
                                   pv_uci: &[String],
                                   extra_cls: Option<&str>,
                                   tip: &str| {
                    let max_plies = tokens.len().max(1);
                    let escaped = gtk::glib::markup_escape_text(line_san);
                    let lbl = gtk::Label::builder()
                        .use_markup(true)
                        .label(format!("<b>{prefix}:</b> {escaped}"))
                        .xalign(text_xalign)
                        .justify(text_justify)
                        .wrap(true)
                        .wrap_mode(gtk::pango::WrapMode::WordChar)
                        .css_classes(["tabular-nums"])
                        .build();
                    let btn = gtk::Button::builder()
                        .can_focus(false)
                        .hexpand(true)
                        .halign(gtk::Align::Fill)
                        .css_classes(["flat", "chess-moment-pv"])
                        .tooltip_text(tip)
                        .child(&lbl)
                        .build();
                    if let Some(cls) = extra_cls {
                        btn.add_css_class(cls);
                    }
                    btn.set_cursor_from_name(Some("pointer"));
                    let pv_click = pv_uci.to_vec();
                    let cb = Rc::clone(&self.on_action);
                    btn.connect_clicked(move |_| {
                        cb(StudyAction::ReviewStepMoment {
                            node: target,
                            pv_root,
                            pv: pv_click.clone(),
                            max_plies,
                            start_in_pv: true,
                        });
                    });
                    let line_ref = KeyMomentPvLineRef {
                        pv_root,
                        pv: pv_uci.to_vec(),
                        max_plies,
                        prefix,
                        tokens: tokens.to_vec(),
                        label: lbl,
                    };
                    (btn, line_ref)
                };

                let mut refutation_ref = None;
                let mut best_ref = None;
                if has_refutation {
                    let (btn, line_ref) = make_pv_row(
                        "Allows",
                        &moment.refutation_line_san,
                        &moment.refutation_pv_tokens,
                        target,
                        &moment.refutation_pv,
                        Some("refutation"),
                        "Click to step through how this blunder is punished",
                    );
                    text_col.append(&btn);
                    refutation_ref = Some(line_ref);
                }
                if has_best {
                    let prefix = match moment.grade {
                        MoveGrade::Brilliant | MoveGrade::Great => "Line",
                        _ => "Best",
                    };
                    let tip = if matches!(moment.grade, MoveGrade::Brilliant | MoveGrade::Great) {
                        "Click to step through continuation on board"
                    } else {
                        "Click to step through best continuation instead"
                    };
                    let (btn, line_ref) = make_pv_row(
                        prefix,
                        &moment.best_line_san,
                        &moment.best_pv_tokens,
                        pre_node,
                        &moment.best_pv,
                        None,
                        tip,
                    );
                    text_col.append(&btn);
                    best_ref = Some(line_ref);
                }
                if show_continuations && !has_refutation && !has_best {
                    text_col.append(
                        &gtk::Label::builder()
                            .label(&moment.detail)
                            .xalign(text_xalign)
                            .justify(text_justify)
                            .wrap(true)
                            .wrap_mode(gtk::pango::WrapMode::WordChar)
                            .margin_start(5)
                            .margin_end(5)
                            .css_classes(["caption", "dim-label", "chess-moment-detail"])
                            .build(),
                    );
                }

                let card = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(6)
                    .css_classes(["chess-review-moment", side_cls, moment_grade_cls])
                    .build();
                if is_black {
                    card.append(&text_col);
                    card.append(&pill_btn);
                } else {
                    card.append(&pill_btn);
                    card.append(&text_col);
                }

                self.key_moment_buttons.borrow_mut().push(KeyMomentCardRef {
                    node: moment.node,
                    card: card.clone(),
                    refutation: refutation_ref,
                    best: best_ref,
                });
                self.key_moments_box.append(&card);
            }
            self.sync_active_key_moment(st, palette);
        }

        clear_box(&self.review_details_box);
        let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        hdr.append(
            &gtk::Label::builder()
                .label("WHITE")
                .width_chars(8)
                .xalign(0.0)
                .css_classes(["chess-section-label"])
                .build(),
        );
        hdr.append(
            &gtk::Label::builder()
                .label("METRIC")
                .hexpand(true)
                .css_classes(["chess-section-label"])
                .build(),
        );
        hdr.append(
            &gtk::Label::builder()
                .label("BLACK")
                .width_chars(8)
                .xalign(1.0)
                .css_classes(["chess-section-label"])
                .build(),
        );
        self.review_details_box.append(&hdr);
        self.review_details_box
            .append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let fmt_cp = |v: Option<f64>| {
            v.map(|n| format!("{n:.1} cp"))
                .unwrap_or_else(|| "—".into())
        };
        self.review_details_box.append(&detail_row(
            "Avg CP loss",
            &fmt_cp(summary.white_avg_cp_loss),
            &fmt_cp(summary.black_avg_cp_loss),
        ));
        type GradeRow = (&'static str, fn(&GradeCounts) -> usize);
        let rows: &[GradeRow] = &[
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

    fn sync_active_key_moment(&self, st: &StudyState, palette: &OmarchyPalette) {
        let tokens = palette.semantic();
        let target = if palette.is_light {
            chess_theme::Rgb::new(0x10, 0x11, 0x16)
        } else {
            chess_theme::Rgb::new(0xf7, 0xf8, 0xfb)
        };
        let accent_hex = tokens
            .accent
            .ensure_contrast(tokens.surface_card, target, 4.5)
            .to_hex();

        let render_pv_markup = |line: &KeyMomentPvLineRef, active_idx: Option<usize>| {
            let mut markup = format!("<b>{}:</b>", line.prefix);
            for (i, tok) in line.tokens.iter().enumerate() {
                let esc = gtk::glib::markup_escape_text(tok);
                markup.push(' ');
                if active_idx == Some(i) {
                    markup.push_str(&format!(
                        "<span foreground=\"{accent_hex}\" weight=\"bold\" underline=\"single\">{esc}</span>"
                    ));
                } else {
                    markup.push_str(&esc);
                }
            }
            line.label.set_markup(&markup);
        };

        let cards = self.key_moment_buttons.borrow();
        let exact_match = cards.iter().any(|e| e.node == st.current_node);

        for entry in cards.iter() {
            let ref_idx = if exact_match {
                None
            } else {
                entry.refutation.as_ref().and_then(|line| {
                    st.existing_pv_nodes(line.pv_root, &line.pv, line.max_plies)
                        .iter()
                        .position(|&id| id == st.current_node)
                })
            };
            let best_idx = entry.best.as_ref().and_then(|line| {
                let idx = st
                    .existing_pv_nodes(line.pv_root, &line.pv, line.max_plies)
                    .iter()
                    .position(|&id| id == st.current_node);
                if exact_match && entry.node != st.current_node {
                    None
                } else {
                    idx
                }
            });

            let is_active =
                st.current_node == entry.node || ref_idx.is_some() || best_idx.is_some();
            if is_active {
                entry.card.add_css_class("active");
            } else {
                entry.card.remove_css_class("active");
            }
            if let Some(ref line) = entry.refutation {
                render_pv_markup(line, ref_idx);
            }
            if let Some(ref line) = entry.best {
                render_pv_markup(line, best_idx);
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
        ("Save copy as Study", StudyAction::SaveCopyAsStudy),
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
        .content_height(13)
        .height_request(13)
        .valign(gtk::Align::Center)
        .build();
    let decided = white + draws + black;
    let (wf, df, bf) = if decided == 0 {
        (0.0, 0.0, 0.0)
    } else {
        let total = decided as f64;
        (
            white as f64 / total,
            draws as f64 / total,
            black as f64 / total,
        )
    };
    let tooltip = if decided == 0 {
        "All games unfinished (*)".to_string()
    } else {
        format!(
            "White {:.0}% · Draw {:.0}% · Black {:.0}%",
            wf * 100.0,
            df * 100.0,
            bf * 100.0
        )
    };
    area.set_tooltip_text(Some(&tooltip));
    area.set_draw_func(move |_, cr: &cairo::Context, w, h| {
        let fw = f64::from(w);
        let fh = f64::from(h);
        if fw < 2.0 || fh < 2.0 {
            return;
        }
        let tokens = palette.semantic();
        let r = 3.0_f64.min(fh * 0.45);
        let pi = std::f64::consts::PI;
        let clip_rounded = |cr: &cairo::Context, x: f64, y: f64, rw: f64, rh: f64, rad: f64| {
            cr.new_sub_path();
            cr.arc(x + rw - rad, y + rad, rad, -pi * 0.5, 0.0);
            cr.arc(x + rw - rad, y + rh - rad, rad, 0.0, pi * 0.5);
            cr.arc(x + rad, y + rh - rad, rad, pi * 0.5, pi);
            cr.arc(x + rad, y + rad, rad, pi, pi * 1.5);
            cr.close_path();
        };

        let _ = cr.save();
        clip_rounded(cr, 0.5, 0.5, fw - 1.0, fh - 1.0, r);
        cr.clip();

        if decided == 0 {
            let (mr, mg, mb) = tokens.text_muted.to_floats();
            cr.set_source_rgba(mr, mg, mb, 0.30);
            cr.rectangle(0.0, 0.0, fw, fh);
            let _ = cr.fill();
        } else {
            let wf_px = fw * wf;
            let df_px = fw * df;
            let bf_px = (fw - wf_px - df_px).max(0.0);

            let (wr, wg, wb) = tokens.eval_bar.white_fill.to_floats();
            cr.set_source_rgb(wr, wg, wb);
            cr.rectangle(0.0, 0.0, wf_px, fh);
            let _ = cr.fill();

            let (dr, dg, db) = tokens.text_muted.to_floats();
            cr.set_source_rgba(dr, dg, db, 0.55);
            cr.rectangle(wf_px, 0.0, df_px, fh);
            let _ = cr.fill();

            let (br, bg, bb) = tokens.eval_bar.black_fill.to_floats();
            cr.set_source_rgb(br, bg, bb);
            cr.rectangle(wf_px + df_px, 0.0, bf_px, fh);
            let _ = cr.fill();
        }
        let _ = cr.restore();

        let (fr, fg, fb) = palette.foreground.to_floats();
        cr.set_source_rgba(fr, fg, fb, 0.28);
        cr.set_line_width(1.0);
        clip_rounded(cr, 0.5, 0.5, fw - 1.0, fh - 1.0, r);
        let _ = cr.stroke();
    });
    area
}

fn captured_strip_width(roles: &[PieceRole]) -> i32 {
    if roles.is_empty() {
        return 0;
    }
    let piece_sz = 17.0_f64;
    let pad_x = 4.0_f64;
    let mut x = 0.0_f64;
    let mut prev: Option<PieceRole> = None;
    for &role in roles {
        if let Some(p) = prev {
            x += if p == role { 8.5 } else { 13.0 };
        }
        prev = Some(role);
    }
    (x + piece_sz + pad_x * 2.0).ceil() as i32
}

#[allow(clippy::too_many_arguments)]
fn draw_captured_pieces(
    cr: &cairo::Context,
    assets: &mut AssetCache,
    roles: &[PieceRole],
    color: PieceColor,
    set: PieceSet,
    is_light: bool,
    w: f64,
    h: f64,
    scale: i32,
) {
    if roles.is_empty() || w < 8.0 || h < 8.0 {
        return;
    }
    // Soft mid-tone pill backdrop tuned per piece side so dark pieces pop cleanly
    // on dark Omarchy themes and light pieces stay legible on light themes.
    let bg_alpha = match (is_light, color) {
        (true, PieceColor::White) => 0.16,
        (true, PieceColor::Black) => 0.08,
        (false, PieceColor::Black) => 0.44,
        (false, PieceColor::White) => 0.18,
    };
    if is_light {
        cr.set_source_rgba(0.18, 0.20, 0.26, bg_alpha);
    } else {
        cr.set_source_rgba(0.79, 0.77, 0.72, bg_alpha);
    }
    let rad = (h * 0.42).min(8.0).min(w * 0.5);
    let bh = (h - 1.0).max(2.0);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(w - rad, 0.5 + rad, rad, -pi * 0.5, 0.0);
    cr.arc(w - rad, 0.5 + bh - rad, rad, 0.0, pi * 0.5);
    cr.arc(rad, 0.5 + bh - rad, rad, pi * 0.5, pi);
    cr.arc(rad, 0.5 + rad, rad, pi, pi * 1.5);
    cr.close_path();
    let _ = cr.fill();

    let pad_x = 4.0_f64;
    let piece_sz = 17.0_f64.min(h - 2.0).max(10.0);
    let y = (h - piece_sz) * 0.5;
    let phys = (piece_sz * f64::from(scale.max(1))).round().max(16.0) as u32;
    let mut x = pad_x;
    let mut prev: Option<PieceRole> = None;
    for &role in roles {
        if let Some(p) = prev {
            x += if p == role { 8.5 } else { 13.0 };
        }
        if x + piece_sz > w - pad_x + 2.0 {
            break;
        }
        let piece = Piece { color, role };
        if let Some(surf) = assets.piece_surface(set, piece, phys) {
            let sw = f64::from(surf.width()).max(1.0);
            let sh = f64::from(surf.height()).max(1.0);
            let _ = cr.save();
            cr.translate(x, y);
            cr.scale(piece_sz / sw, piece_sz / sh);
            let _ = cr.set_source_surface(surf, 0.0, 0.0);
            let _ = cr.paint_with_alpha(0.96);
            let _ = cr.restore();
        }
        prev = Some(role);
    }
}

fn clear_box(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn format_compact_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{}k", n / 1_000)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn format_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
