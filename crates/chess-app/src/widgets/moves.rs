//! Clickable variation-aware two-column mainline move list widget.

use adw::prelude::*;
use chess_state::moves::{MoveRow, MoveToken};
use gtk4 as gtk;
use libadwaita as adw;
use std::rc::Rc;

pub struct MovesWidget {
    scroller: gtk::ScrolledWindow,
    rows_box: gtk::Box,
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
        Self { scroller, rows_box }
    }

    pub fn widget(&self) -> &gtk::ScrolledWindow {
        &self.scroller
    }

    pub fn render<F>(&self, rows: &[MoveRow], current_node: usize, on_select: Rc<F>)
    where
        F: Fn(usize) + 'static,
    {
        while let Some(child) = self.rows_box.first_child() {
            self.rows_box.remove(&child);
        }

        if rows.is_empty() {
            let empty = gtk::Label::builder()
                .label("Play moves on the board, paste a FEN, or open a game from Explorer.")
                .wrap(true)
                .xalign(0.0)
                .margin_start(6)
                .margin_top(8)
                .css_classes(["dim-label"])
                .build();
            self.rows_box.append(&empty);
            return;
        }

        for row in rows {
            match row {
                MoveRow::MainlinePair {
                    number,
                    white,
                    black,
                } => {
                    let line = gtk::Box::builder()
                        .orientation(gtk::Orientation::Horizontal)
                        .spacing(4)
                        .build();
                    let num = gtk::Label::builder()
                        .label(format!("{number}."))
                        .width_chars(4)
                        .xalign(1.0)
                        .css_classes(["dim-label", "tabular-nums"])
                        .build();
                    line.append(&num);

                    if let Some(tok) = white {
                        line.append(&make_move_button(
                            tok,
                            current_node,
                            true,
                            Rc::clone(&on_select),
                        ));
                    } else {
                        let placeholder = gtk::Label::builder()
                            .label("…")
                            .hexpand(true)
                            .xalign(0.0)
                            .margin_start(6)
                            .css_classes(["dim-label"])
                            .build();
                        line.append(&placeholder);
                    }

                    if let Some(tok) = black {
                        line.append(&make_move_button(
                            tok,
                            current_node,
                            true,
                            Rc::clone(&on_select),
                        ));
                    } else {
                        let spacer = gtk::Box::builder().hexpand(true).build();
                        line.append(&spacer);
                    }

                    self.rows_box.append(&line);
                }
                MoveRow::VariationLine { depth, tokens } => {
                    let flow = gtk::FlowBox::builder()
                        .selection_mode(gtk::SelectionMode::None)
                        .row_spacing(2)
                        .column_spacing(2)
                        .margin_start(18 + (*depth as i32).min(4) * 14)
                        .margin_top(1)
                        .margin_bottom(2)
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
                        let text = format!("{open}{prefix}{}{}{close}", tok.san, tok.nags);
                        let mut classes = vec!["flat", "chess-move-btn"];
                        if tok.node_id == current_node {
                            classes.push("move-current");
                        }
                        let btn = gtk::Button::builder()
                            .label(&text)
                            .css_classes(classes)
                            .build();
                        let node_id = tok.node_id;
                        let cb = Rc::clone(&on_select);
                        btn.connect_clicked(move |_| cb(node_id));
                        flow.insert(&btn, -1);
                    }
                    self.rows_box.append(&flow);
                }
            }
        }
    }
}

fn make_move_button<F>(
    tok: &MoveToken,
    current_node: usize,
    expand: bool,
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
    } else {
        format!("{}{}", tok.san, tok.nags)
    };
    let san = gtk::Label::builder()
        .label(&label_text)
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

    let mut classes = vec!["flat", "chess-move-btn"];
    if tok.node_id == current_node {
        classes.push("move-current");
    }
    let btn = gtk::Button::builder()
        .hexpand(expand)
        .css_classes(classes)
        .child(&inner)
        .build();
    let node_id = tok.node_id;
    btn.connect_clicked(move |_| on_select(node_id));
    btn
}
