//! **Repertoire** hub (`Ctrl+4`): clean two-pane master-detail workspace with
//! White/Black grouped chapter cards, mastery progress bars, interactive board
//! and variation move tree, chapter PGN editor/importer, and persisted
//! cross-run line drilling (`repertoire_progress`).

use crate::{
    assets::AssetCache,
    widgets::{
        board::{BoardRenderModel, BoardWidget},
        moves::MovesWidget,
    },
};
use adw::prelude::*;
use chess_core::{chess, store::SavedChapter};
use chess_state::{
    board::{BoardInteraction, Orientation},
    config::AppConfig,
    repertoire::{ChapterMastery, RepertoireState},
};
use chess_theme::OmarchyPalette;
use gtk4::{self as gtk, gio};
use libadwaita as adw;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Debug)]
pub enum RepertoireAction {
    SelectChapter(i64),
    SelectLine(usize),
    SelectNode(usize),
    StepFirst,
    StepPrev,
    StepNext,
    StepLast,
    NewChapter,
    EditSelectedChapter,
    DeleteSelectedChapter,
    OpenSelectedInStudy,
    StartDrill { due_only: bool },
    StopDrill,
    DrillMove(String),
    DrillHint,
    DrillReveal,
}

type ActionCallback = Rc<dyn Fn(RepertoireAction)>;

pub struct RepertoireView {
    root: gtk::Box,
    sidebar_col: gtk::Box,
    chapters_box: gtk::Box,
    detail_stack: gtk::Stack,

    // Detail header
    hdr_card: gtk::Box,
    side_dot: gtk::Box,
    title_lbl: gtk::Label,
    meta_lbl: gtk::Label,
    practise_due_btn: gtk::Button,
    practise_all_btn: gtk::Button,
    open_study_btn: gtk::Button,
    edit_btn: gtk::Button,
    delete_btn: gtk::Button,
    exit_drill_btn: gtk::Button,

    // Optional multi-line picker strip
    lines_bar: gtk::FlowBox,

    // Board + right column
    stage_box: gtk::Box,
    board: BoardWidget,
    nav_box: gtk::Box,
    nav_first: gtk::Button,
    nav_prev: gtk::Button,
    nav_next: gtk::Button,
    nav_last: gtk::Button,

    right_col: gtk::Box,
    right_stack: gtk::Stack,
    moves_widget: MovesWidget,
    comment_lbl: gtk::Label,

    // Drill focus panel
    drill_progress_lbl: gtk::Label,
    drill_progress_bar: gtk::ProgressBar,
    drill_prompt_lbl: gtk::Label,
    drill_sub_lbl: gtk::Label,
    drill_feedback_box: gtk::Box,
    drill_feedback_title: gtk::Label,
    drill_feedback_detail: gtk::Label,
    drill_feedback_comment: gtk::Label,
    drill_hint_btn: gtk::Button,
    drill_reveal_btn: gtk::Button,
    drill_restart_btn: gtk::Button,

    last_board_key: RefCell<(Option<i64>, usize, usize, String, bool)>,
    last_moves_key: RefCell<(Option<i64>, i64, usize)>,
    is_narrow: Cell<bool>,
    on_action: ActionCallback,
}

impl RepertoireView {
    pub fn new<F>(
        config: &AppConfig,
        palette: &OmarchyPalette,
        assets: Rc<RefCell<AssetCache>>,
        on_action: F,
    ) -> Self
    where
        F: Fn(RepertoireAction) + 'static,
    {
        let on_action: ActionCallback = Rc::new(on_action);

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(14)
            .margin_start(16)
            .margin_end(16)
            .margin_top(10)
            .margin_bottom(12)
            .hexpand(true)
            .vexpand(true)
            .build();

        // ── Left Sidebar: White & Black Grouped Chapters ─────────────────────
        let sidebar_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .width_request(280)
            .hexpand(false)
            .vexpand(true)
            .css_classes(["chess-surface"])
            .build();

        let side_hdr = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(12)
            .margin_end(10)
            .margin_top(10)
            .build();
        side_hdr.append(
            &gtk::Label::builder()
                .label("Chapters")
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["heading"])
                .build(),
        );
        let new_btn = gtk::Button::builder()
            .label("New")
            .tooltip_text("Create or import an opening chapter")
            .css_classes(["suggested-action"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            new_btn.connect_clicked(move |_| cb(RepertoireAction::NewChapter));
        }
        side_hdr.append(&new_btn);
        sidebar_col.append(&side_hdr);
        sidebar_col.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let chapters_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(8)
            .margin_end(8)
            .margin_top(4)
            .margin_bottom(10)
            .build();
        let chapters_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .hexpand(true)
            .child(&chapters_box)
            .build();
        sidebar_col.append(&chapters_scroll);
        root.append(&sidebar_col);

        // ── Right Detail Stack (Empty state vs Chapter workspace) ────────────
        let detail_stack = gtk::Stack::builder()
            .hhomogeneous(false)
            .vhomogeneous(false)
            .hexpand(true)
            .vexpand(true)
            .build();

        let empty_btn = gtk::Button::builder()
            .label("New chapter / Import PGN…")
            .css_classes(["pill", "suggested-action"])
            .halign(gtk::Align::Center)
            .build();
        {
            let cb = Rc::clone(&on_action);
            empty_btn.connect_clicked(move |_| cb(RepertoireAction::NewChapter));
        }
        let empty_page = adw::StatusPage::builder()
            .icon_name("accessories-dictionary-symbolic")
            .title("Build your opening repertoire")
            .description("Save lines directly from Study (••• → Save line to repertoire) or create/import a PGN chapter here to drill with cross-run mastery tracking.")
            .child(&empty_btn)
            .build();
        detail_stack.add_named(&empty_page, Some("empty"));

        let detail_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .hexpand(true)
            .vexpand(true)
            .build();

        // Top chapter action bar
        let hdr_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .css_classes(["chess-stat-card"])
            .build();
        let hdr_title_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .hexpand(true)
            .build();
        let side_dot = gtk::Box::builder()
            .valign(gtk::Align::Center)
            .css_classes(["chess-side-dot", "white"])
            .build();
        hdr_title_row.append(&side_dot);

        let title_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .build();
        let title_lbl = gtk::Label::builder()
            .label("Chapter")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["title-4"])
            .build();
        let meta_lbl = gtk::Label::builder()
            .label("")
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        title_col.append(&title_lbl);
        title_col.append(&meta_lbl);
        hdr_title_row.append(&title_col);
        hdr_card.append(&hdr_title_row);

        let act_row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        let practise_due_btn = gtk::Button::builder()
            .label("Practise due")
            .css_classes(["suggested-action"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            practise_due_btn
                .connect_clicked(move |_| cb(RepertoireAction::StartDrill { due_only: true }));
        }
        let practise_all_btn = gtk::Button::builder().label("Practise all").build();
        {
            let cb = Rc::clone(&on_action);
            practise_all_btn
                .connect_clicked(move |_| cb(RepertoireAction::StartDrill { due_only: false }));
        }
        let open_study_btn = gtk::Button::builder()
            .label("Study")
            .tooltip_text("Open this line in Study with Stockfish & Explorer")
            .build();
        {
            let cb = Rc::clone(&on_action);
            open_study_btn.connect_clicked(move |_| cb(RepertoireAction::OpenSelectedInStudy));
        }
        let edit_btn = gtk::Button::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text("Edit chapter title, side, or PGN")
            .css_classes(["flat"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            edit_btn.connect_clicked(move |_| cb(RepertoireAction::EditSelectedChapter));
        }
        let delete_btn = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete chapter")
            .css_classes(["flat", "destructive-action"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            delete_btn.connect_clicked(move |_| cb(RepertoireAction::DeleteSelectedChapter));
        }
        let exit_drill_btn = gtk::Button::builder()
            .label("Exit drill")
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            exit_drill_btn.connect_clicked(move |_| cb(RepertoireAction::StopDrill));
        }
        for w in [
            &practise_due_btn,
            &practise_all_btn,
            &open_study_btn,
            &edit_btn,
            &delete_btn,
            &exit_drill_btn,
        ] {
            act_row.append(w);
        }
        hdr_card.append(&act_row);
        detail_box.append(&hdr_card);

        let lines_bar = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .homogeneous(false)
            .halign(gtk::Align::Start)
            .row_spacing(4)
            .column_spacing(6)
            .max_children_per_line(12)
            .visible(false)
            .build();
        detail_box.append(&lines_bar);

        // Board + Move tree / Drill focus panel
        let stage_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(14)
            .hexpand(true)
            .vexpand(true)
            .build();

        let board_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .hexpand(true)
            .vexpand(true)
            .build();
        let mut initial_model = BoardRenderModel::with_defaults(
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
        );
        initial_model.input_locked = true;
        let board = BoardWidget::new(initial_model, assets);
        {
            let cb = Rc::clone(&on_action);
            board.connect_move(move |uci| cb(RepertoireAction::DrillMove(uci)));
        }
        board_col.append(board.widget());

        let nav_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .halign(gtk::Align::Center)
            .css_classes(["linked"])
            .build();
        let mk_nav = |icon: &str, tip: &str, act: RepertoireAction| {
            let b = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .can_focus(false)
                .build();
            let cb = Rc::clone(&on_action);
            b.connect_clicked(move |_| cb(act.clone()));
            b
        };
        let nav_first = mk_nav("go-first-symbolic", "Start", RepertoireAction::StepFirst);
        let nav_prev = mk_nav(
            "go-previous-symbolic",
            "Previous move",
            RepertoireAction::StepPrev,
        );
        let nav_next = mk_nav("go-next-symbolic", "Next move", RepertoireAction::StepNext);
        let nav_last = mk_nav(
            "go-last-symbolic",
            "End of line",
            RepertoireAction::StepLast,
        );
        for b in [&nav_first, &nav_prev, &nav_next, &nav_last] {
            nav_box.append(b);
        }
        board_col.append(&nav_box);
        stage_box.append(&board_col);

        // Right column: Browse (MovesWidget) or Drill focus panel
        let right_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .width_request(320)
            .hexpand(false)
            .vexpand(true)
            .css_classes(["chess-surface"])
            .build();
        let right_stack = gtk::Stack::builder()
            .hhomogeneous(false)
            .vhomogeneous(false)
            .hexpand(true)
            .vexpand(true)
            .build();

        // Browse panel
        let browse_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_start(10)
            .margin_end(10)
            .margin_top(10)
            .margin_bottom(10)
            .build();
        browse_box.append(
            &gtk::Label::builder()
                .label("LINE TREE")
                .xalign(0.0)
                .css_classes(["chess-section-label"])
                .build(),
        );
        let moves_widget = MovesWidget::new();
        moves_widget.set_show_clocks(false);
        browse_box.append(moves_widget.widget());
        browse_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let comment_lbl = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(30)
            .visible(false)
            .css_classes(["caption", "dim-label"])
            .margin_top(2)
            .build();
        browse_box.append(&comment_lbl);
        right_stack.add_named(&browse_box, Some("browse"));

        // Drill focus panel
        let drill_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_start(14)
            .margin_end(14)
            .margin_top(14)
            .margin_bottom(14)
            .build();
        let drill_progress_lbl = gtk::Label::builder()
            .label("DRILL · 1 / 1")
            .xalign(0.0)
            .css_classes(["chess-section-label", "tabular-nums"])
            .build();
        let drill_progress_bar = gtk::ProgressBar::builder().fraction(0.0).build();
        let drill_prompt_lbl = gtk::Label::builder()
            .label("Play your repertoire move")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(28)
            .css_classes(["title-4"])
            .build();
        let drill_sub_lbl = gtk::Label::builder()
            .label("Drag or click a piece on the board.")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(32)
            .css_classes(["caption", "dim-label"])
            .build();

        let drill_feedback_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["chess-stat-card"])
            .visible(false)
            .build();
        let drill_feedback_title = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(30)
            .css_classes(["heading"])
            .build();
        let drill_feedback_detail = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(32)
            .css_classes(["caption", "dim-label"])
            .build();
        let drill_feedback_comment = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(32)
            .visible(false)
            .margin_top(4)
            .css_classes(["caption"])
            .build();
        drill_feedback_box.append(&drill_feedback_title);
        drill_feedback_box.append(&drill_feedback_detail);
        drill_feedback_box.append(&drill_feedback_comment);

        let drill_btns = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_top(4)
            .build();
        let drill_hint_btn = gtk::Button::builder().label("Hint").build();
        {
            let cb = Rc::clone(&on_action);
            drill_hint_btn.connect_clicked(move |_| cb(RepertoireAction::DrillHint));
        }
        let drill_reveal_btn = gtk::Button::builder().label("Reveal").build();
        {
            let cb = Rc::clone(&on_action);
            drill_reveal_btn.connect_clicked(move |_| cb(RepertoireAction::DrillReveal));
        }
        let drill_restart_btn = gtk::Button::builder()
            .label("Practise again")
            .css_classes(["suggested-action"])
            .hexpand(true)
            .visible(false)
            .build();
        {
            let cb = Rc::clone(&on_action);
            drill_restart_btn
                .connect_clicked(move |_| cb(RepertoireAction::StartDrill { due_only: false }));
        }
        drill_btns.append(&drill_hint_btn);
        drill_btns.append(&drill_reveal_btn);
        drill_btns.append(&drill_restart_btn);

        let drill_body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .build();
        drill_body.append(&drill_progress_lbl);
        drill_body.append(&drill_progress_bar);
        drill_body.append(&drill_prompt_lbl);
        drill_body.append(&drill_sub_lbl);
        drill_body.append(&drill_feedback_box);
        let drill_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .vexpand(true)
            .child(&drill_body)
            .build();
        drill_box.append(&drill_scroll);
        drill_box.append(&drill_btns);
        right_stack.add_named(&drill_box, Some("drill"));

        right_col.append(&right_stack);
        stage_box.append(&right_col);
        detail_box.append(&stage_box);
        detail_stack.add_named(&detail_box, Some("detail"));

        root.append(&detail_stack);

        Self {
            root,
            sidebar_col,
            chapters_box,
            detail_stack,
            hdr_card,
            side_dot,
            title_lbl,
            meta_lbl,
            practise_due_btn,
            practise_all_btn,
            open_study_btn,
            edit_btn,
            delete_btn,
            exit_drill_btn,
            lines_bar,
            stage_box,
            board,
            nav_box,
            nav_first,
            nav_prev,
            nav_next,
            nav_last,
            right_col,
            right_stack,
            moves_widget,
            comment_lbl,
            drill_progress_lbl,
            drill_progress_bar,
            drill_prompt_lbl,
            drill_sub_lbl,
            drill_feedback_box,
            drill_feedback_title,
            drill_feedback_detail,
            drill_feedback_comment,
            drill_hint_btn,
            drill_reveal_btn,
            drill_restart_btn,
            last_board_key: RefCell::new((None, 0, 0, String::new(), false)),
            last_moves_key: RefCell::new((None, 0, 0)),
            is_narrow: Cell::new(false),
            on_action,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn board(&self) -> &BoardWidget {
        &self.board
    }

    pub fn set_layout(&self, stacked: bool, compact: bool) {
        self.is_narrow.set(stacked);
        if stacked {
            self.root.set_orientation(gtk::Orientation::Vertical);
            self.root.set_margin_start(10);
            self.root.set_margin_end(10);
            self.hdr_card.set_orientation(gtk::Orientation::Vertical);
            self.sidebar_col.set_width_request(-1);
            self.sidebar_col.set_height_request(164);
            self.sidebar_col.set_vexpand(false);
            self.stage_box.set_orientation(gtk::Orientation::Vertical);
            self.right_col.set_width_request(-1);
            self.right_col.set_height_request(150);
            self.right_col.set_hexpand(true);
        } else {
            self.root.set_orientation(gtk::Orientation::Horizontal);
            self.root.set_margin_start(if compact { 10 } else { 16 });
            self.root.set_margin_end(if compact { 10 } else { 16 });
            self.hdr_card.set_orientation(if compact {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            });
            self.sidebar_col
                .set_width_request(if compact { 220 } else { 280 });
            self.sidebar_col.set_height_request(-1);
            self.sidebar_col.set_vexpand(true);
            self.stage_box.set_orientation(gtk::Orientation::Horizontal);
            self.right_col
                .set_width_request(if compact { 260 } else { 320 });
            self.right_col.set_height_request(-1);
            self.right_col.set_hexpand(false);
        }
    }

    pub fn sync(&self, st: &RepertoireState, config: &AppConfig, palette: &OmarchyPalette) {
        // 1. Rebuild grouped chapter sidebar
        while let Some(child) = self.chapters_box.first_child() {
            self.chapters_box.remove(&child);
        }
        let whites: Vec<&SavedChapter> = st.chapters.iter().filter(|c| c.side != "black").collect();
        let blacks: Vec<&SavedChapter> = st.chapters.iter().filter(|c| c.side == "black").collect();

        if st.chapters.is_empty() {
            self.chapters_box.append(
                &gtk::Label::builder()
                    .label("No chapters saved yet.")
                    .halign(gtk::Align::Center)
                    .margin_top(28)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            self.detail_stack.set_visible_child_name("empty");
            return;
        }

        let append_group = |heading: &str, list: &[&SavedChapter]| {
            if list.is_empty() {
                return;
            }
            self.chapters_box.append(
                &gtk::Label::builder()
                    .label(heading)
                    .xalign(0.0)
                    .margin_start(6)
                    .margin_top(6)
                    .css_classes(["chess-section-label"])
                    .build(),
            );
            for ch in list {
                let mastery = st.mastery.get(&ch.id).cloned().unwrap_or_default();
                let is_sel = st.selected_id == Some(ch.id);
                self.chapters_box
                    .append(&self.build_chapter_card(ch, &mastery, is_sel));
            }
        };
        append_group("WHITE REPERTOIRE", &whites);
        append_group("BLACK REPERTOIRE", &blacks);

        let Some(ch) = st.selected_chapter() else {
            self.detail_stack.set_visible_child_name("empty");
            return;
        };
        self.detail_stack.set_visible_child_name("detail");
        let mastery = st.mastery.get(&ch.id).cloned().unwrap_or_default();
        let drilling = st.drill.is_some();

        self.side_dot.remove_css_class("white");
        self.side_dot.remove_css_class("black");
        self.side_dot
            .add_css_class(if ch.side == "black" { "black" } else { "white" });
        self.title_lbl.set_label(&ch.title);

        let acc_str = mastery
            .accuracy_pct()
            .map(|a| format!(" · {a:.0}% accuracy"))
            .unwrap_or_default();
        let side_word = if ch.side == "black" { "Black" } else { "White" };
        let line_word = if mastery.line_count == 1 {
            "line"
        } else {
            "lines"
        };
        self.meta_lbl.set_label(&format!(
            "{side_word} · {} {line_word} · {}/{} mastered · {} due{acc_str} · rev {}",
            mastery.line_count, mastery.mastered, mastery.total_prompts, mastery.due, ch.revision
        ));

        self.practise_due_btn.set_visible(!drilling);
        self.practise_all_btn.set_visible(!drilling);
        self.open_study_btn.set_visible(!drilling);
        self.edit_btn.set_visible(!drilling);
        self.delete_btn.set_visible(!drilling);
        self.exit_drill_btn.set_visible(drilling);

        self.practise_due_btn
            .set_sensitive(mastery.due > 0 && mastery.total_prompts > 0);
        self.practise_due_btn.set_label(&if mastery.due > 0 {
            format!("Practise due ({})", mastery.due)
        } else {
            "All mastered".into()
        });
        self.practise_all_btn
            .set_sensitive(mastery.total_prompts > 0);

        // Multi-line selector strip
        while let Some(child) = self.lines_bar.first_child() {
            self.lines_bar.remove(&child);
        }
        if !drilling && st.parsed_lines.len() > 1 {
            for (idx, g) in st.parsed_lines.iter().enumerate() {
                let lbl = g
                    .headers
                    .get("Opening")
                    .or_else(|| g.headers.get("Event"))
                    .filter(|s| !s.is_empty() && *s != "?")
                    .cloned()
                    .unwrap_or_else(|| format!("Line {}", idx + 1));
                let mut cls = vec!["flat", "chess-example-pill"];
                if idx == st.selected_line_idx {
                    cls.push("suggested-action");
                }
                let btn = gtk::Button::builder()
                    .label(lbl)
                    .can_focus(false)
                    .css_classes(cls)
                    .build();
                let cb = Rc::clone(&self.on_action);
                btn.connect_clicked(move |_| cb(RepertoireAction::SelectLine(idx)));
                self.lines_bar.insert(&btn, -1);
            }
            self.lines_bar.set_visible(true);
        } else {
            self.lines_bar.set_visible(false);
        }

        // Sync BoardWidget
        let fen = st.current_fen().to_string();
        let drill_cursor = st.drill.as_ref().map(|d| d.cursor).unwrap_or(0);
        let bkey = (
            st.selected_id,
            st.selected_line_idx,
            if drilling {
                drill_cursor
            } else {
                st.current_node
            },
            fen.clone(),
            drilling,
        );
        let pos_changed = {
            let mut prev = self.last_board_key.borrow_mut();
            if *prev != bkey {
                *prev = bkey;
                true
            } else {
                false
            }
        };
        let input_locked = match &st.drill {
            Some(d) => d.is_complete() || d.answered_current,
            None => true,
        };
        self.board.update(pos_changed, |m| {
            m.fen = fen;
            m.turn = st.board_state.turn.clone();
            m.in_check = st.board_state.check;
            m.legal_moves = st.board_state.legal_moves.clone();
            m.orientation = st.orientation;
            if pos_changed {
                m.interaction = st.interaction.clone();
            } else {
                m.interaction.last_move = st.interaction.last_move;
                m.interaction.highlights = st.interaction.highlights.clone();
            }
            m.palette = palette.clone();
            m.preset = config.board_preset;
            m.piece_set = config.piece_set;
            m.wood_grain = config.wood_grain;
            m.coords = config.coords;
            m.show_eval_bar = false;
            m.engine_arrow = st.drill.as_ref().and_then(|d| d.revealed_arrow());
            m.input_locked = input_locked;
        });

        self.nav_box.set_visible(!drilling);

        if let Some(ref d) = st.drill {
            self.right_stack.set_visible_child_name("drill");
            let total = d.prompts.len().max(1);
            let done = d.cursor.min(total);
            self.drill_progress_bar
                .set_fraction(done as f64 / total as f64);

            if let Some(p) = d.current() {
                let acc = if d.session_attempts > 0 {
                    format!(" · {}/{} clean", d.session_correct, d.session_attempts)
                } else {
                    String::new()
                };
                self.drill_progress_lbl.set_label(&format!(
                    "DRILL · MOVE {} OF {}{acc}",
                    d.cursor + 1,
                    d.prompts.len()
                ));
                let turn_txt = if p.side == "black" {
                    format!("{}… (Black to move)", p.move_number)
                } else {
                    format!("{}. (White to move)", p.move_number)
                };
                self.drill_prompt_lbl
                    .set_label(&format!("Your move · {turn_txt}"));
                let sub = if p.incoming_san.is_empty() {
                    p.line_title.clone()
                } else {
                    format!("{} · Opponent played {}", p.line_title, p.incoming_san)
                };
                self.drill_sub_lbl.set_label(&sub);

                if let Some(ref fb) = d.feedback {
                    self.drill_feedback_box.set_visible(true);
                    self.drill_feedback_title.set_label(&fb.headline);
                    self.drill_feedback_title.remove_css_class("grade-best");
                    self.drill_feedback_title.remove_css_class("grade-mistake");
                    self.drill_feedback_title.add_css_class(if fb.correct {
                        "grade-best"
                    } else {
                        "grade-mistake"
                    });
                    self.drill_feedback_detail.set_label(&fb.detail);
                    if fb.comment.trim().is_empty() {
                        self.drill_feedback_comment.set_visible(false);
                    } else {
                        self.drill_feedback_comment.set_label(fb.comment.trim());
                        self.drill_feedback_comment.set_visible(true);
                    }
                } else {
                    self.drill_feedback_box.set_visible(false);
                }

                self.drill_hint_btn
                    .set_visible(!d.answered_current && !d.hint_shown && !d.revealed_current);
                self.drill_reveal_btn
                    .set_visible(!d.answered_current && !d.revealed_current);
                self.drill_restart_btn.set_visible(false);
            } else {
                self.drill_progress_bar.set_fraction(1.0);
                self.drill_progress_lbl.set_label("DRILL COMPLETE");
                self.drill_prompt_lbl.set_label(&format!(
                    "{} / {} recalled on first try",
                    d.session_correct, d.session_attempts
                ));
                self.drill_sub_lbl.set_label(
                    "Progress is persisted in SQLite across restarts (2 clean recalls in a row = mastered).",
                );
                self.drill_feedback_box.set_visible(false);
                self.drill_hint_btn.set_visible(false);
                self.drill_reveal_btn.set_visible(false);
                self.drill_restart_btn.set_visible(true);
            }
        } else {
            self.right_stack.set_visible_child_name("browse");
            let can_back = st.current_node > 0;
            let can_fwd = st
                .active_game()
                .and_then(|g| g.nodes.get(st.current_node))
                .is_some_and(|n| !n.children.is_empty());
            self.nav_first.set_sensitive(can_back);
            self.nav_prev.set_sensitive(can_back);
            self.nav_next.set_sensitive(can_fwd);
            self.nav_last.set_sensitive(can_fwd);

            let mkey = (Some(ch.id), ch.revision, st.selected_line_idx);
            let rebuild = {
                let mut prev = self.last_moves_key.borrow_mut();
                if *prev != mkey {
                    *prev = mkey;
                    true
                } else {
                    false
                }
            };
            if rebuild {
                let rows = st.move_rows();
                let cb = Rc::clone(&self.on_action);
                self.moves_widget.render(
                    &rows,
                    st.current_node,
                    Rc::new(move |nid| cb(RepertoireAction::SelectNode(nid))),
                );
            } else {
                self.moves_widget.set_active_node(st.current_node);
            }
            let cmt_owned = st.current_comment();
            let cmt = cmt_owned.trim();
            if cmt.is_empty() {
                self.comment_lbl.set_visible(false);
            } else {
                self.comment_lbl.set_label(cmt);
                self.comment_lbl.set_visible(true);
            }
        }
    }

    fn build_chapter_card(
        &self,
        ch: &SavedChapter,
        mastery: &ChapterMastery,
        selected: bool,
    ) -> gtk::Button {
        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(5)
            .hexpand(true)
            .build();
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 7);
        top.append(
            &gtk::Box::builder()
                .valign(gtk::Align::Center)
                .css_classes([
                    "chess-side-dot",
                    if ch.side == "black" { "black" } else { "white" },
                ])
                .build(),
        );
        top.append(
            &gtk::Label::builder()
                .label(&ch.title)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["heading"])
                .build(),
        );
        if mastery.due > 0 {
            top.append(
                &gtk::Label::builder()
                    .label(format!("{} due", mastery.due))
                    .css_classes(["caption", "tabular-nums", "chess-pill"])
                    .build(),
            );
        } else if mastery.total_prompts > 0 {
            top.append(
                &gtk::Label::builder()
                    .label("✓")
                    .css_classes(["caption", "grade-best"])
                    .build(),
            );
        }
        inner.append(&top);

        let bar = gtk::ProgressBar::builder()
            .fraction(mastery.mastery_fraction())
            .build();
        inner.append(&bar);

        let sub = format!(
            "{}/{} mastered · {} {}",
            mastery.mastered,
            mastery.total_prompts,
            mastery.line_count,
            if mastery.line_count == 1 {
                "line"
            } else {
                "lines"
            }
        );
        inner.append(
            &gtk::Label::builder()
                .label(sub)
                .xalign(0.0)
                .css_classes(["caption", "dim-label", "tabular-nums"])
                .build(),
        );

        let mut cls = vec!["flat", "chess-key-moment"];
        if selected {
            cls.push("move-current");
        }
        let btn = gtk::Button::builder()
            .child(&inner)
            .can_focus(false)
            .css_classes(cls)
            .build();
        let id = ch.id;
        let cb = Rc::clone(&self.on_action);
        btn.connect_clicked(move |_| cb(RepertoireAction::SelectChapter(id)));
        btn
    }
}

/// Modal dialog for creating, editing, or importing a `.pgn` repertoire chapter.
pub fn show_chapter_editor_dialog<F>(
    parent: &adw::ApplicationWindow,
    existing: Option<&SavedChapter>,
    on_save: F,
) where
    F: Fn(Option<i64>, String, String, String) -> Result<(), String> + 'static,
{
    let on_save = Rc::new(on_save);
    let edit_id = existing.map(|c| c.id);
    let dialog = adw::Dialog::builder()
        .title(if existing.is_some() {
            "Edit Repertoire Chapter"
        } else {
            "New Repertoire Chapter"
        })
        .content_width(520)
        .build();

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_start(18)
        .margin_end(18)
        .margin_top(12)
        .margin_bottom(18)
        .build();

    let title_entry = gtk::Entry::builder()
        .text(existing.map(|c| c.title.as_str()).unwrap_or(""))
        .placeholder_text("Chapter title (e.g. Ruy Lopez · Open Defence)")
        .build();

    let side_group = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .homogeneous(true)
        .css_classes(["linked"])
        .build();
    let w_btn = gtk::ToggleButton::builder()
        .label("White repertoire")
        .build();
    let b_btn = gtk::ToggleButton::builder()
        .label("Black repertoire")
        .build();
    b_btn.set_group(Some(&w_btn));
    if existing.is_some_and(|c| c.side == "black") {
        b_btn.set_active(true);
    } else {
        w_btn.set_active(true);
    }
    side_group.append(&w_btn);
    side_group.append(&b_btn);

    let pgn_hdr = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    pgn_hdr.append(
        &gtk::Label::builder()
            .label("PGN lines (supports variations, comments & multiple games)")
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    let load_btn = gtk::Button::builder()
        .label("Load .pgn…")
        .css_classes(["flat"])
        .build();
    pgn_hdr.append(&load_btn);

    let pgn_view = gtk::TextView::builder()
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(10)
        .right_margin(10)
        .build();
    if let Some(ch) = existing {
        pgn_view.buffer().set_text(&ch.pgn);
    } else {
        pgn_view
            .buffer()
            .set_text("1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 4. Ba4 Nf6 *");
    }
    let pgn_scroll = gtk::ScrolledWindow::builder()
        .height_request(210)
        .css_classes(["card"])
        .child(&pgn_view)
        .build();

    let err_lbl = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .css_classes(["caption", "error"])
        .build();

    {
        let parent_ref = parent.clone();
        let buf = pgn_view.buffer();
        let title_ref = title_entry.clone();
        let err_ref = err_lbl.clone();
        load_btn.connect_clicked(move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("PGN chess files"));
            filter.add_suffix("pgn");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            let fd = gtk::FileDialog::builder()
                .title("Load PGN into chapter")
                .filters(&filters)
                .build();
            let buf = buf.clone();
            let title_ref = title_ref.clone();
            let err_ref = err_ref.clone();
            fd.open(Some(&parent_ref), gio::Cancellable::NONE, move |res| {
                let Ok(file) = res else {
                    return;
                };
                let Some(path) = file.path() else {
                    return;
                };
                match std::fs::read_to_string(&path) {
                    Ok(raw) => {
                        if raw.len() > 2 * 1024 * 1024 {
                            err_ref.set_label("Chapter PGN is larger than 2 MiB.");
                            err_ref.set_visible(true);
                            return;
                        }
                        buf.set_text(&raw);
                        if title_ref.text().trim().is_empty()
                            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                        {
                            title_ref.set_text(stem);
                        }
                        err_ref.set_visible(false);
                    }
                    Err(e) => {
                        err_ref.set_label(&format!("Could not read file: {e}"));
                        err_ref.set_visible(true);
                    }
                }
            });
        });
    }

    let save_btn = gtk::Button::builder()
        .label(if existing.is_some() {
            "Save changes"
        } else {
            "Create chapter"
        })
        .halign(gtk::Align::End)
        .css_classes(["suggested-action"])
        .build();
    {
        let dlg = dialog.clone();
        let te = title_entry.clone();
        let wb = w_btn.clone();
        let buf = pgn_view.buffer();
        let err = err_lbl.clone();
        let cb = Rc::clone(&on_save);
        save_btn.connect_clicked(move |_| {
            let title = te.text().trim().to_string();
            if title.is_empty() {
                err.set_label("Enter a chapter title.");
                err.set_visible(true);
                return;
            }
            let (s, e) = buf.bounds();
            let pgn = buf.text(&s, &e, false).to_string();
            match chess::parse_games(pgn.as_bytes()) {
                Ok(parsed) if !parsed.is_empty() => {}
                Ok(_) => {
                    err.set_label("Enter at least one valid PGN line.");
                    err.set_visible(true);
                    return;
                }
                Err(msg) => {
                    err.set_label(&format!("Invalid PGN: {msg}"));
                    err.set_visible(true);
                    return;
                }
            }
            let side = if wb.is_active() { "white" } else { "black" }.to_string();
            match cb(edit_id, title, side, pgn) {
                Ok(()) => {
                    dlg.close();
                }
                Err(msg) => {
                    err.set_label(&msg);
                    err.set_visible(true);
                }
            }
        });
    }

    box_.append(&title_entry);
    box_.append(&side_group);
    box_.append(&pgn_hdr);
    box_.append(&pgn_scroll);
    box_.append(&err_lbl);
    box_.append(&save_btn);
    toolbar.set_content(Some(&box_));
    dialog.set_child(Some(&toolbar));
    dialog.present(Some(parent));
    title_entry.grab_focus();
}
