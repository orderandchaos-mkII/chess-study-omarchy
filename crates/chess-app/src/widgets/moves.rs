//! Clickable variation-aware two-column mainline move list widget.

use chess_state::moves::{MoveRow, MoveToken, format_clock_exact, format_think_time};
use gtk4::{self as gtk, cairo, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

pub struct MovesWidget {
    scroller: gtk::ScrolledWindow,
    rows_box: gtk::Box,
    buttons: Rc<RefCell<HashMap<usize, gtk::Button>>>,
    active_node: Rc<RefCell<Option<usize>>>,
    show_clocks: Cell<bool>,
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
        Self {
            scroller,
            rows_box,
            buttons: Rc::new(RefCell::new(HashMap::new())),
            active_node: Rc::new(RefCell::new(None)),
            show_clocks: Cell::new(true),
        }
    }

    pub fn set_show_clocks(&self, show: bool) {
        self.show_clocks.set(show);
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
            scroll_widget_into_view(&self.scroller, &self.rows_box, &btn);
        } else if current_node == 0 {
            let vadj = self.scroller.vadjustment();
            vadj.set_value(0.0);
        }
    }

    pub fn render<F>(&self, rows: &[MoveRow], current_node: usize, on_select: Rc<F>)
    where
        F: Fn(usize) + 'static,
    {
        while let Some(child) = self.rows_box.first_child() {
            self.rows_box.remove(&child);
        }
        let mut btn_map = self.buttons.borrow_mut();
        btn_map.clear();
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
                .label("Drag or click pieces on the board, drop a .pgn file here, set a FEN, or open a game from Explorer.")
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
                        btn_map.insert(tok.node_id, btn.clone());
                        flow.insert(&btn, -1);
                    }
                    self.rows_box.append(&flow);
                }
            }
        }
        drop(btn_map);
        if let Some(btn) = active_btn {
            scroll_widget_into_view(&self.scroller, &self.rows_box, &btn);
        } else if current_node == 0 {
            self.scroller.vadjustment().set_value(0.0);
        }
    }
}

fn scroll_widget_into_view(
    scroller: &gtk::ScrolledWindow,
    container: &gtk::Box,
    target: &gtk::Button,
) {
    let scroller = scroller.clone();
    let container = container.clone();
    let target = target.clone();
    glib::idle_add_local_once(move || {
        let Some(bounds) = target.compute_bounds(&container) else {
            return;
        };
        let vadj = scroller.vadjustment();
        let top = f64::from(bounds.y());
        let bottom = top + f64::from(bounds.height());
        let view_top = vadj.value();
        let page = vadj.page_size();
        if page <= 0.0 {
            return;
        }
        let margin = 20.0;
        if top < view_top + margin {
            vadj.set_value((top - margin).max(0.0));
        } else if bottom > view_top + page - margin {
            let max_val = (vadj.upper() - page).max(0.0);
            vadj.set_value((bottom - page + margin).clamp(0.0, max_val));
        }
    });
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
