//! Clickable variation-aware two-column mainline move list widget.

use chess_state::moves::{MoveRow, MoveToken, format_clock_exact, format_think_time};
use gtk4::{self as gtk, cairo, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveContextAction {
    PromoteVariation(usize),
    MakeMainline(usize),
    DeleteFrom(usize),
    ClearComment(usize),
    ClearBoardMarks(usize),
    CopyFen(usize),
}

type ContextCallback = Rc<RefCell<Option<Rc<dyn Fn(MoveContextAction)>>>>;
type InlineLabelMap = Rc<RefCell<HashMap<usize, (Option<String>, gtk::Label)>>>;

pub struct MovesWidget {
    scroller: gtk::ScrolledWindow,
    rows_box: gtk::Box,
    buttons: Rc<RefCell<HashMap<usize, gtk::Button>>>,
    inline_labels: InlineLabelMap,
    active_node: Rc<RefCell<Option<usize>>>,
    active_popover: Rc<RefCell<Option<gtk::Popover>>>,
    pending_scroll: Rc<RefCell<Option<gtk::Button>>>,
    user_scrolled: Rc<Cell<bool>>,
    programmatic_scroll: Rc<Cell<bool>>,
    on_context: ContextCallback,
    show_clocks: Cell<bool>,
    show_inline_comments: Cell<bool>,
    mainline_locked: Rc<Cell<bool>>,
}

impl Default for MovesWidget {
    fn default() -> Self {
        Self::new()
    }
}

impl MovesWidget {
    pub fn new() -> Self {
        let rows_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_start(6)
            .margin_end(6)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&rows_box)
            .build();
        let buttons: Rc<RefCell<HashMap<usize, gtk::Button>>> =
            Rc::new(RefCell::new(HashMap::new()));
        let active_node: Rc<RefCell<Option<usize>>> = Rc::new(RefCell::new(None));
        let pending_scroll: Rc<RefCell<Option<gtk::Button>>> = Rc::new(RefCell::new(None));
        let user_scrolled = Rc::new(Cell::new(false));
        let programmatic_scroll = Rc::new(Cell::new(false));
        let vadj = scroller.vadjustment();
        {
            let scrolled = Rc::clone(&user_scrolled);
            let prog = Rc::clone(&programmatic_scroll);
            vadj.connect_value_changed(move |_| {
                if !prog.get() {
                    scrolled.set(true);
                }
            });
        }
        {
            let s = scroller.clone();
            let c = rows_box.clone();
            let slot = Rc::clone(&pending_scroll);
            let prog = Rc::clone(&programmatic_scroll);
            vadj.connect_upper_notify(move |_| {
                let s = s.clone();
                let c = c.clone();
                let slot = Rc::clone(&slot);
                let prog = Rc::clone(&prog);
                glib::idle_add_local_once(move || {
                    let Some(btn) = slot.borrow().clone() else {
                        return;
                    };
                    if btn.parent().is_none() || !btn.has_css_class("move-current") {
                        *slot.borrow_mut() = None;
                        return;
                    }
                    if try_scroll_into_view(&s, &c, &btn, &prog) {
                        *slot.borrow_mut() = None;
                    }
                });
            });
        }
        {
            let s = scroller.clone();
            let c = rows_box.clone();
            let slot = Rc::clone(&pending_scroll);
            let btns = Rc::clone(&buttons);
            let active = Rc::clone(&active_node);
            let scrolled = Rc::clone(&user_scrolled);
            let prog = Rc::clone(&programmatic_scroll);
            let prev_page = Cell::new(0.0_f64);
            vadj.connect_page_size_notify(move |adj| {
                let new_page = adj.page_size();
                let shrunk = prev_page.replace(new_page) > new_page + 1.0;
                if slot.borrow().is_none()
                    && shrunk
                    && !scrolled.get()
                    && let Some(id) = *active.borrow()
                    && let Some(btn) = btns.borrow().get(&id).cloned()
                {
                    *slot.borrow_mut() = Some(btn);
                }
                let s = s.clone();
                let c = c.clone();
                let slot = Rc::clone(&slot);
                let prog = Rc::clone(&prog);
                glib::idle_add_local_once(move || {
                    let Some(btn) = slot.borrow().clone() else {
                        return;
                    };
                    if btn.parent().is_none() || !btn.has_css_class("move-current") {
                        *slot.borrow_mut() = None;
                        return;
                    }
                    if try_scroll_into_view(&s, &c, &btn, &prog) {
                        *slot.borrow_mut() = None;
                    }
                });
            });
        }
        Self {
            scroller,
            rows_box,
            buttons,
            inline_labels: Rc::new(RefCell::new(HashMap::new())),
            active_node,
            active_popover: Rc::new(RefCell::new(None)),
            pending_scroll,
            user_scrolled,
            programmatic_scroll,
            on_context: Rc::new(RefCell::new(None)),
            show_clocks: Cell::new(true),
            show_inline_comments: Cell::new(false),
            mainline_locked: Rc::new(Cell::new(false)),
        }
    }

    pub fn set_show_clocks(&self, show: bool) {
        self.show_clocks.set(show);
    }

    pub fn set_show_inline_comments(&self, show: bool) {
        self.show_inline_comments.set(show);
    }

    pub fn set_mainline_locked(&self, locked: bool) {
        self.mainline_locked.set(locked);
    }

    /// Updates an existing inline comment label in place without rebuilding the move list.
    pub fn update_inline_comment(&self, node_id: usize, comment: &str) {
        if let Some((prefix, lbl)) = self.inline_labels.borrow().get(&node_id) {
            let text = match prefix {
                Some(pfx) => format!("{pfx} — {comment}"),
                None => comment.to_string(),
            };
            lbl.set_label(&text);
        }
    }

    pub fn connect_context_action<F>(&self, callback: F)
    where
        F: Fn(MoveContextAction) + 'static,
    {
        *self.on_context.borrow_mut() = Some(Rc::new(callback));
    }

    pub fn widget(&self) -> &gtk::ScrolledWindow {
        &self.scroller
    }

    /// Updates only the `.move-current` highlight and scrolls the active move
    /// smoothly into view without rebuilding the widget tree.
    pub fn set_active_node(&self, current_node: usize) {
        let prev = self.active_node.replace(Some(current_node));
        if prev == Some(current_node) {
            return;
        }
        let buttons = self.buttons.borrow();
        if let Some(old_id) = prev
            && let Some(btn) = buttons.get(&old_id)
        {
            btn.remove_css_class("move-current");
        }
        if let Some(btn) = buttons.get(&current_node).cloned() {
            btn.add_css_class("move-current");
            drop(buttons);
            self.queue_scroll_to(&btn);
        } else if current_node == 0 {
            *self.pending_scroll.borrow_mut() = None;
            self.user_scrolled.set(false);
            self.programmatic_scroll.set(true);
            self.scroller.vadjustment().set_value(0.0);
            self.programmatic_scroll.set(false);
        }
    }

    fn queue_scroll_to(&self, target: &gtk::Button) {
        self.user_scrolled.set(false);
        *self.pending_scroll.borrow_mut() = Some(target.clone());
        let scroller = self.scroller.clone();
        let container = self.rows_box.clone();
        let slot = Rc::clone(&self.pending_scroll);
        let prog = Rc::clone(&self.programmatic_scroll);
        let target = target.clone();
        glib::idle_add_local_once(move || {
            if target.parent().is_none() || !target.has_css_class("move-current") {
                return;
            }
            if try_scroll_into_view(&scroller, &container, &target, &prog) {
                let is_same = slot.borrow().as_ref().is_some_and(|b| b == &target);
                if is_same {
                    *slot.borrow_mut() = None;
                }
            }
        });
    }

    pub fn render<F>(&self, rows: &[MoveRow], current_node: usize, on_select: Rc<F>)
    where
        F: Fn(usize) + 'static,
    {
        if let Some(pop) = self.active_popover.borrow_mut().take() {
            pop.popdown();
            pop.unparent();
        }
        while let Some(child) = self.rows_box.first_child() {
            self.rows_box.remove(&child);
        }
        let mut btn_map = self.buttons.borrow_mut();
        btn_map.clear();
        let mut inline_map = self.inline_labels.borrow_mut();
        inline_map.clear();
        *self.active_node.borrow_mut() = Some(current_node);

        if rows.is_empty() {
            let empty_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .valign(gtk::Align::Center)
                .halign(gtk::Align::Center)
                .vexpand(true)
                .margin_start(18)
                .margin_end(18)
                .margin_top(28)
                .margin_bottom(28)
                .build();
            let title = gtk::Label::builder()
                .label("Ready to study")
                .css_classes(["heading"])
                .build();
            let hint = gtk::Label::builder()
                .label("Drag or click pieces on the board, drop a .pgn file here, set a FEN, or open a game from Games or Explorer.")
                .wrap(true)
                .justify(gtk::Justification::Center)
                .css_classes(["dim-label", "caption"])
                .build();
            empty_box.append(&title);
            empty_box.append(&hint);
            self.rows_box.append(&empty_box);
            return;
        }

        let mut active_btn: Option<gtk::Button> = None;
        let show_inline = self.show_inline_comments.get();
        let on_ctx = self.on_context.borrow().as_ref().cloned();
        let show_clocks = self.show_clocks.get()
            && rows.iter().any(|r| match r {
                MoveRow::MainlinePair { white, black, .. } => {
                    white.as_ref().is_some_and(|t| t.clock_ds.is_some())
                        || black.as_ref().is_some_and(|t| t.clock_ds.is_some())
                }
                MoveRow::VariationLine { .. } => false,
            });

        for row in rows {
            match row {
                MoveRow::MainlinePair {
                    number,
                    white,
                    black,
                } => {
                    let line = gtk::Box::builder()
                        .orientation(gtk::Orientation::Horizontal)
                        .spacing(6)
                        .build();
                    let num = gtk::Label::builder()
                        .label(format!("{number}."))
                        .width_chars(4)
                        .xalign(1.0)
                        .css_classes(["dim-label", "tabular-nums", "caption"])
                        .build();
                    line.append(&num);

                    let pair_cols = gtk::Box::builder()
                        .orientation(gtk::Orientation::Horizontal)
                        .homogeneous(true)
                        .spacing(4)
                        .hexpand(true)
                        .build();

                    if let Some(tok) = white {
                        let btn = make_move_button(
                            tok,
                            current_node,
                            true,
                            show_clocks,
                            Rc::clone(&on_select),
                        );
                        if let Some(ref ctx_cb) = on_ctx {
                            attach_context_menu(
                                &btn,
                                tok,
                                Rc::clone(&self.active_popover),
                                Rc::clone(&self.mainline_locked),
                                Rc::clone(ctx_cb),
                            );
                        }
                        if tok.node_id == current_node {
                            active_btn = Some(btn.clone());
                        }
                        btn_map.insert(tok.node_id, btn.clone());
                        pair_cols.append(&btn);
                    } else {
                        let placeholder = gtk::Label::builder()
                            .label("…")
                            .hexpand(true)
                            .xalign(0.0)
                            .margin_start(8)
                            .css_classes(["dim-label"])
                            .build();
                        pair_cols.append(&placeholder);
                    }

                    if let Some(tok) = black {
                        let btn = make_move_button(
                            tok,
                            current_node,
                            true,
                            show_clocks,
                            Rc::clone(&on_select),
                        );
                        if let Some(ref ctx_cb) = on_ctx {
                            attach_context_menu(
                                &btn,
                                tok,
                                Rc::clone(&self.active_popover),
                                Rc::clone(&self.mainline_locked),
                                Rc::clone(ctx_cb),
                            );
                        }
                        if tok.node_id == current_node {
                            active_btn = Some(btn.clone());
                        }
                        btn_map.insert(tok.node_id, btn.clone());
                        pair_cols.append(&btn);
                    } else {
                        let spacer = gtk::Box::builder().hexpand(true).build();
                        pair_cols.append(&spacer);
                    }

                    line.append(&pair_cols);
                    self.rows_box.append(&line);

                    if show_inline {
                        let both = white.as_ref().is_some_and(|t| t.has_comment)
                            && black.as_ref().is_some_and(|t| t.has_comment);
                        if let Some(tok) = white.as_ref().filter(|t| t.has_comment) {
                            let prefix = if both || black.is_some() {
                                Some(format!("{}. {}", tok.move_number, tok.san))
                            } else {
                                None
                            };
                            let (row_w, lbl) = make_inline_comment_row(
                                tok.node_id,
                                prefix.as_deref(),
                                &tok.comment,
                                Rc::clone(&on_select),
                            );
                            inline_map.insert(tok.node_id, (prefix, lbl));
                            self.rows_box.append(&row_w);
                        }
                        if let Some(tok) = black.as_ref().filter(|t| t.has_comment) {
                            let prefix = if both || white.is_some() {
                                Some(format!("{}… {}", tok.move_number, tok.san))
                            } else {
                                None
                            };
                            let (row_w, lbl) = make_inline_comment_row(
                                tok.node_id,
                                prefix.as_deref(),
                                &tok.comment,
                                Rc::clone(&on_select),
                            );
                            inline_map.insert(tok.node_id, (prefix, lbl));
                            self.rows_box.append(&row_w);
                        }
                    }
                }
                MoveRow::VariationLine { depth, tokens } => {
                    let flow = gtk::FlowBox::builder()
                        .selection_mode(gtk::SelectionMode::None)
                        .homogeneous(false)
                        .halign(gtk::Align::Start)
                        .min_children_per_line(1)
                        .max_children_per_line(18)
                        .row_spacing(1)
                        .column_spacing(1)
                        .margin_start(22 + (*depth as i32).min(4) * 14)
                        .margin_top(2)
                        .margin_bottom(3)
                        .css_classes(["chess-var-row"])
                        .build();
                    for (idx, tok) in tokens.iter().enumerate() {
                        let prefix = if !tok.is_black {
                            format!("{}.", tok.move_number)
                        } else if idx == 0 {
                            format!("{}…", tok.move_number)
                        } else {
                            String::new()
                        };
                        let open = if idx == 0 { "(" } else { "" };
                        let close = if idx + 1 == tokens.len() { ")" } else { "" };
                        let comment_dot = if tok.has_comment { "·" } else { "" };
                        let san = tok.san.replace('-', "\u{2011}");
                        let text = format!("{open}{prefix}{san}{}{comment_dot}{close}", tok.nags);
                        let mut classes = vec!["flat", "chess-move-btn", "variation"];
                        if tok.node_id == current_node {
                            classes.push("move-current");
                        }
                        let btn = gtk::Button::builder()
                            .label(text)
                            .can_focus(false)
                            .css_classes(classes)
                            .build();
                        if tok.node_id == current_node {
                            active_btn = Some(btn.clone());
                        }
                        let node_id = tok.node_id;
                        let cb = Rc::clone(&on_select);
                        btn.connect_clicked(move |_| cb(node_id));
                        if let Some(ref ctx_cb) = on_ctx {
                            attach_context_menu(
                                &btn,
                                tok,
                                Rc::clone(&self.active_popover),
                                Rc::clone(&self.mainline_locked),
                                Rc::clone(ctx_cb),
                            );
                        }
                        btn_map.insert(tok.node_id, btn.clone());
                        flow.insert(&btn, -1);
                    }
                    self.rows_box.append(&flow);
                    if show_inline {
                        for tok in tokens.iter().filter(|t| t.has_comment) {
                            let prefix = if tok.is_black {
                                format!("{}… {}", tok.move_number, tok.san)
                            } else {
                                format!("{}. {}", tok.move_number, tok.san)
                            };
                            let (row_w, lbl) = make_inline_comment_row(
                                tok.node_id,
                                Some(&prefix),
                                &tok.comment,
                                Rc::clone(&on_select),
                            );
                            inline_map.insert(tok.node_id, (Some(prefix), lbl));
                            row_w.set_margin_start(30 + (*depth as i32).min(4) * 14);
                            self.rows_box.append(&row_w);
                        }
                    }
                }
            }
        }
        drop(btn_map);
        *self.active_node.borrow_mut() = Some(current_node);
        *self.pending_scroll.borrow_mut() = None;
        if let Some(btn) = active_btn {
            self.queue_scroll_to(&btn);
        } else if current_node == 0 {
            self.user_scrolled.set(false);
            self.programmatic_scroll.set(true);
            self.scroller.vadjustment().set_value(0.0);
            self.programmatic_scroll.set(false);
        }
    }
}

fn try_scroll_into_view(
    scroller: &gtk::ScrolledWindow,
    container: &gtk::Box,
    target: &gtk::Button,
    programmatic: &Cell<bool>,
) -> bool {
    let Some(bounds) = target.compute_bounds(container) else {
        return false;
    };
    let vadj = scroller.vadjustment();
    let page = vadj.page_size();
    let upper = vadj.upper();
    if page <= 1.0 || upper <= 1.0 || bounds.height() <= 0.0 {
        return false;
    }
    let container_h = f64::from(container.height());
    if container_h <= 1.0 || (upper + 2.0 < container_h) {
        return false;
    }
    let top = f64::from(bounds.y());
    let bottom = top + f64::from(bounds.height());
    if bottom <= 0.0 {
        return false;
    }
    let view_top = vadj.value();
    let margin = 20.0;
    if top < view_top + margin {
        programmatic.set(true);
        vadj.set_value((top - margin).max(0.0));
        programmatic.set(false);
    } else if bottom > view_top + page - margin {
        let max_val = (upper - page).max(0.0);
        if max_val <= 0.0 && bottom > page {
            return false;
        }
        programmatic.set(true);
        vadj.set_value((bottom - page + margin).clamp(0.0, max_val));
        programmatic.set(false);
    }
    true
}

fn make_move_button<F>(
    tok: &MoveToken,
    current_node: usize,
    expand: bool,
    show_clocks: bool,
    on_select: Rc<F>,
) -> gtk::Button
where
    F: Fn(usize) + 'static,
{
    let inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .build();
    let label_text = if tok.has_comment {
        format!("{}{} ·", tok.san, tok.nags)
    } else if tok.has_board_marks {
        format!("{}{} ◦", tok.san, tok.nags)
    } else {
        format!("{}{}", tok.san, tok.nags)
    };
    let san = gtk::Label::builder()
        .label(label_text)
        .xalign(0.0)
        .hexpand(true)
        .build();
    inner.append(&san);

    if let Some(grade) = tok.grade {
        let dot = gtk::Label::builder()
            .label(grade.symbol())
            .tooltip_text(grade.label())
            .css_classes([grade.css_class(), "caption"])
            .build();
        inner.append(&dot);
    }

    if show_clocks && let Some(spent_ds) = tok.spent_ds {
        let spent_secs = f64::from(spent_ds) / 10.0;
        let is_critical = tok.clock_ds.is_some_and(|c| c < 200);
        let is_long = spent_ds >= 300 && tok.spent_permille >= 650;

        let mut bar_cls = vec!["chess-time-bar"];
        if is_critical {
            bar_cls.push("critical");
        } else if is_long {
            bar_cls.push("long");
        }
        let bar = gtk::DrawingArea::builder()
            .content_width(20)
            .content_height(10)
            .valign(gtk::Align::Center)
            .css_classes(bar_cls)
            .build();
        let frac = (f64::from(tok.spent_permille) / 1000.0).clamp(0.0, 1.0);
        bar.set_draw_func(move |area, cr, w, h| {
            draw_think_bar(area, cr, f64::from(w), f64::from(h), frac);
        });
        inner.append(&bar);

        let mut time_cls = vec!["chess-move-time"];
        if is_critical {
            time_cls.push("critical");
        }
        let time_lbl = gtk::Label::builder()
            .label(format_think_time(spent_secs))
            .xalign(1.0)
            .css_classes(time_cls)
            .build();
        inner.append(&time_lbl);
    }

    let mut classes = vec!["flat", "chess-move-btn"];
    if tok.node_id == current_node {
        classes.push("move-current");
    }
    let btn = gtk::Button::builder()
        .hexpand(expand)
        .can_focus(false)
        .css_classes(classes)
        .child(&inner)
        .build();

    if (show_clocks && tok.clock_ds.is_some()) || tok.has_comment || tok.has_board_marks {
        let move_prefix = if tok.is_black {
            format!("{}… {}", tok.move_number, tok.san)
        } else {
            format!("{}. {}", tok.move_number, tok.san)
        };
        let mut tip = move_prefix;
        if show_clocks && let Some(clk_ds) = tok.clock_ds {
            tip.push_str(&format!(
                " · Clock {}",
                format_clock_exact(f64::from(clk_ds) / 10.0)
            ));
            if let Some(spent_ds) = tok.spent_ds {
                tip.push_str(&format!(
                    " · Spent {}",
                    format_think_time(f64::from(spent_ds) / 10.0)
                ));
            }
        }
        if let Some(grade) = tok.grade {
            tip.push_str(&format!(" · {}", grade.label()));
        }
        if tok.has_comment {
            tip.push_str(" · Has note");
        }
        if tok.has_board_marks {
            tip.push_str(" · Board annotations");
        }
        btn.set_tooltip_text(Some(&tip));
    }

    let node_id = tok.node_id;
    btn.connect_clicked(move |_| on_select(node_id));
    btn
}

fn draw_think_bar(area: &gtk::DrawingArea, cr: &cairo::Context, w: f64, h: f64, frac: f64) {
    if w < 4.0 || h < 2.0 {
        return;
    }
    let col = area.color();
    let bh = 3.5_f64.min(h);
    let y = (h - bh) * 0.5;
    let r = bh * 0.5;

    // Subtle track
    cr.set_source_rgba(
        f64::from(col.red()),
        f64::from(col.green()),
        f64::from(col.blue()),
        0.16,
    );
    rounded_rect(cr, 0.0, y, w, bh, r);
    let _ = cr.fill();

    // Proportional fill (minimum visible tick for instant/premove plays)
    let fill_w = (w * frac).max(if frac > 0.0 { 2.5 } else { 1.8 }).min(w);
    cr.set_source_rgba(
        f64::from(col.red()),
        f64::from(col.green()),
        f64::from(col.blue()),
        0.72,
    );
    rounded_rect(cr, 0.0, y, fill_w, bh, r);
    let _ = cr.fill();
}

fn make_inline_comment_row<F>(
    node_id: usize,
    move_prefix: Option<&str>,
    comment: &str,
    on_select: Rc<F>,
) -> (gtk::Button, gtk::Label)
where
    F: Fn(usize) + 'static,
{
    let text = match move_prefix {
        Some(pfx) => format!("{pfx} — {comment}"),
        None => comment.to_string(),
    };
    let lbl = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(["caption", "dim-label"])
        .build();
    let btn = gtk::Button::builder()
        .child(&lbl)
        .can_focus(false)
        .margin_start(36)
        .margin_end(4)
        .margin_top(1)
        .margin_bottom(3)
        .css_classes(["flat", "chess-inline-comment"])
        .build();
    btn.connect_clicked(move |_| on_select(node_id));
    (btn, lbl)
}

fn attach_context_menu(
    btn: &gtk::Button,
    tok: &MoveToken,
    active_popover: Rc<RefCell<Option<gtk::Popover>>>,
    mainline_locked: Rc<Cell<bool>>,
    on_context: Rc<dyn Fn(MoveContextAction)>,
) {
    let gesture = gtk::GestureClick::builder().button(3).build();
    let node_id = tok.node_id;
    let is_mainline = tok.is_mainline;
    let has_comment = tok.has_comment;
    let has_marks = tok.has_board_marks;
    let header_title = if tok.is_black {
        format!("{}… {}", tok.move_number, tok.san)
    } else {
        format!("{}. {}", tok.move_number, tok.san)
    };
    let parent_btn = btn.clone();
    gesture.connect_released(move |g, _, _, _| {
        g.set_state(gtk::EventSequenceState::Claimed);
        if let Some(prev) = active_popover.borrow_mut().take() {
            prev.popdown();
            prev.unparent();
        }
        let menu_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_start(4)
            .margin_end(4)
            .margin_top(4)
            .margin_bottom(4)
            .build();
        menu_box.append(
            &gtk::Label::builder()
                .label(&header_title)
                .xalign(0.0)
                .margin_start(8)
                .margin_end(8)
                .margin_top(2)
                .margin_bottom(2)
                .css_classes(["chess-section-label"])
                .build(),
        );
        let pop = gtk::Popover::builder()
            .has_arrow(true)
            .autohide(true)
            .child(&menu_box)
            .build();

        let add_item = |label: &str, destructive: bool, action: MoveContextAction| {
            let mut cls = vec!["flat", "chess-menu-item"];
            if destructive {
                cls.push("destructive-action");
            }
            let lbl = gtk::Label::builder().label(label).xalign(0.0).build();
            let item = gtk::Button::builder()
                .child(&lbl)
                .can_focus(false)
                .css_classes(cls)
                .build();
            let p_ref = pop.clone();
            let cb = Rc::clone(&on_context);
            item.connect_clicked(move |_| {
                p_ref.popdown();
                cb(action);
            });
            menu_box.append(&item);
        };

        let locked = mainline_locked.get();
        if !is_mainline {
            add_item(
                "Promote variation",
                false,
                MoveContextAction::PromoteVariation(node_id),
            );
            if !locked {
                add_item(
                    "Make mainline",
                    false,
                    MoveContextAction::MakeMainline(node_id),
                );
            }
            menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        add_item("Copy FEN", false, MoveContextAction::CopyFen(node_id));
        if has_comment {
            add_item(
                "Remove comment",
                false,
                MoveContextAction::ClearComment(node_id),
            );
        }
        if has_marks {
            add_item(
                "Remove board marks",
                false,
                MoveContextAction::ClearBoardMarks(node_id),
            );
        }
        if !locked || !is_mainline {
            menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            add_item(
                "Delete from here",
                true,
                MoveContextAction::DeleteFrom(node_id),
            );
        }

        let slot = Rc::clone(&active_popover);
        pop.connect_closed(move |p| {
            let p_clone = p.clone();
            let slot_clone = Rc::clone(&slot);
            glib::idle_add_local_once(move || {
                if slot_clone
                    .borrow()
                    .as_ref()
                    .is_some_and(|cur| cur == &p_clone)
                {
                    slot_clone.borrow_mut().take();
                }
                if p_clone.parent().is_some() {
                    p_clone.unparent();
                }
            });
        });

        pop.set_parent(&parent_btn);
        *active_popover.borrow_mut() = Some(pop.clone());
        pop.popup();
    });
    btn.add_controller(gesture);
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi * 0.5);
    cr.arc(x + r, y + h - r, r, pi * 0.5, pi);
    cr.arc(x + r, y + r, r, pi, pi * 1.5);
    cr.close_path();
}
