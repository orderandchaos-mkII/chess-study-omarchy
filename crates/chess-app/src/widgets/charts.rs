//! Cairo clickable evaluation chart (`-6..+6` pawns) for Study -> Review.

use chess_state::eval::{EvalPoint, MoveGrade};
use chess_theme::OmarchyPalette;
use gtk4::{self as gtk, cairo, prelude::*};
use std::{cell::RefCell, f64::consts::TAU, rc::Rc};

type SelectCallback = Rc<RefCell<Option<Rc<dyn Fn(usize)>>>>;

struct EvalChartState {
    points: Vec<EvalPoint>,
    current_node: usize,
    palette: OmarchyPalette,
}

pub struct EvalChartWidget {
    area: gtk::DrawingArea,
    state: Rc<RefCell<EvalChartState>>,
    on_select: SelectCallback,
}

impl EvalChartWidget {
    pub fn new(palette: OmarchyPalette) -> Self {
        let area = gtk::DrawingArea::builder()
            .hexpand(true)
            .content_height(136)
            .height_request(136)
            .tooltip_text("Click anywhere on the evaluation graph to jump to that move")
            .build();
        area.set_cursor_from_name(Some("pointer"));
        let state = Rc::new(RefCell::new(EvalChartState {
            points: Vec::new(),
            current_node: 0,
            palette,
        }));
        let on_select: SelectCallback = Rc::new(RefCell::new(None));

        {
            let state = Rc::clone(&state);
            area.set_draw_func(move |_, cr, w, h| {
                let st = state.borrow();
                draw_eval_chart(cr, f64::from(w), f64::from(h), &st);
            });
        }

        let click = gtk::GestureClick::builder().button(1).build();
        {
            let area = area.clone();
            let state = Rc::clone(&state);
            let on_select = Rc::clone(&on_select);
            click.connect_released(move |_, _, x, _| {
                let w = f64::from(area.width()).max(1.0);
                let pad = 8.0;
                let inner_w = (w - pad * 2.0).max(1.0);
                let node = {
                    let st = state.borrow();
                    if st.points.is_empty() {
                        None
                    } else if st.points.len() == 1 {
                        Some(st.points[0].node)
                    } else {
                        let frac = ((x - pad) / inner_w).clamp(0.0, 1.0);
                        let idx = (frac * (st.points.len() - 1) as f64).round() as usize;
                        st.points.get(idx).map(|p| p.node)
                    }
                };
                let cb = on_select.borrow().as_ref().cloned();
                if let (Some(node_id), Some(cb)) = (node, cb) {
                    cb(node_id);
                }
            });
        }
        area.add_controller(click);

        Self {
            area,
            state,
            on_select,
        }
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    pub fn connect_select<F>(&self, cb: F)
    where
        F: Fn(usize) + 'static,
    {
        *self.on_select.borrow_mut() = Some(Rc::new(cb));
    }

    pub fn update(&self, points: Vec<EvalPoint>, current_node: usize, palette: &OmarchyPalette) {
        {
            let mut st = self.state.borrow_mut();
            st.points = points;
            st.current_node = current_node;
            st.palette = palette.clone();
        }
        self.area.queue_draw();
    }
}

fn draw_eval_chart(cr: &cairo::Context, width: f64, height: f64, st: &EvalChartState) {
    if width < 16.0 || height < 24.0 {
        return;
    }
    let tokens = st.palette.semantic();
    let pad = 8.0;
    let inner_w = (width - pad * 2.0).max(1.0);
    let inner_h = (height - pad * 2.0).max(1.0);
    let mid_y = pad + inner_h * 0.5;

    // Background card
    let (sr, sg, sb) = tokens.surface_card.to_floats();
    cr.set_source_rgb(sr, sg, sb);
    cr.rectangle(0.0, 0.0, width, height);
    let _ = cr.fill();

    // Subtle +/-3 and 0 reference rules
    let (fr, fg, fb) = st.palette.foreground.to_floats();
    cr.set_line_width(1.0);
    cr.set_source_rgba(fr, fg, fb, 0.12);
    for pawns in [-3.0_f64, 3.0_f64] {
        let y = mid_y - (pawns / 6.0) * (inner_h * 0.5);
        cr.move_to(pad, y);
        cr.line_to(width - pad, y);
        let _ = cr.stroke();
    }
    cr.set_source_rgba(fr, fg, fb, 0.28);
    cr.move_to(pad, mid_y);
    cr.line_to(width - pad, mid_y);
    let _ = cr.stroke();

    if st.points.len() < 2 {
        cr.set_source_rgba(fr, fg, fb, 0.16);
        cr.set_line_width(1.0);
        cr.rectangle(0.5, 0.5, width - 1.0, height - 1.0);
        let _ = cr.stroke();
        return;
    }

    let x_for = |i: usize| pad + (i as f64 / (st.points.len() - 1) as f64) * inner_w;
    let y_for = |pawns: f64| mid_y - (pawns.clamp(-6.0, 6.0) / 6.0) * (inner_h * 0.5);

    // Soft shaded white area above midline
    let _ = cr.save();
    cr.rectangle(pad, pad, inner_w, inner_h * 0.5);
    cr.clip();
    cr.move_to(x_for(0), mid_y);
    for (i, pt) in st.points.iter().enumerate() {
        cr.line_to(x_for(i), y_for(pt.clamped_pawns));
    }
    cr.line_to(x_for(st.points.len() - 1), mid_y);
    cr.close_path();
    let (wr, wg, wb) = tokens.eval_bar.white_fill.to_floats();
    cr.set_source_rgba(wr, wg, wb, 0.34);
    let _ = cr.fill();
    let _ = cr.restore();

    // Soft shaded black area below midline
    let _ = cr.save();
    cr.rectangle(pad, mid_y, inner_w, inner_h * 0.5);
    cr.clip();
    cr.move_to(x_for(0), mid_y);
    for (i, pt) in st.points.iter().enumerate() {
        cr.line_to(x_for(i), y_for(pt.clamped_pawns));
    }
    cr.line_to(x_for(st.points.len() - 1), mid_y);
    cr.close_path();
    let (br, bg, bb) = tokens.eval_bar.black_fill.to_floats();
    cr.set_source_rgba(br, bg, bb, 0.45);
    let _ = cr.fill();
    let _ = cr.restore();

    // Eval curve stroke
    let (ar, ag, ab) = tokens.accent.to_floats();
    cr.set_source_rgba(ar, ag, ab, 0.90);
    cr.set_line_width(1.75);
    cr.move_to(x_for(0), y_for(st.points[0].clamped_pawns));
    for (i, pt) in st.points.iter().enumerate().skip(1) {
        cr.line_to(x_for(i), y_for(pt.clamped_pawns));
    }
    let _ = cr.stroke();

    // Key-moment dots
    for (i, pt) in st.points.iter().enumerate() {
        if !pt.is_key_moment {
            continue;
        }
        let col = match pt.grade {
            Some(MoveGrade::Brilliant) => tokens.grades.brilliant,
            Some(MoveGrade::Great) => tokens.grades.great,
            Some(MoveGrade::Mistake) => tokens.grades.mistake,
            Some(MoveGrade::Blunder) => tokens.grades.blunder,
            _ => tokens.accent,
        };
        let (mr, mg, mb) = col.to_floats();
        cr.set_source_rgb(mr, mg, mb);
        cr.arc(x_for(i), y_for(pt.clamped_pawns), 3.6, 0.0, TAU);
        let _ = cr.fill();
    }

    // Active ply cursor line
    if let Some((idx, pt)) = st
        .points
        .iter()
        .enumerate()
        .find(|(_, p)| p.node == st.current_node)
    {
        let x = x_for(idx);
        let y = y_for(pt.clamped_pawns);
        cr.set_source_rgba(ar, ag, ab, 0.65);
        cr.set_line_width(1.2);
        cr.move_to(x, pad);
        cr.line_to(x, height - pad);
        let _ = cr.stroke();
        cr.set_source_rgb(ar, ag, ab);
        cr.arc(x, y, 4.2, 0.0, TAU);
        let _ = cr.fill();
    }

    // Hairline border
    cr.set_source_rgba(fr, fg, fb, 0.16);
    cr.set_line_width(1.0);
    cr.rectangle(0.5, 0.5, width - 1.0, height - 1.0);
    let _ = cr.stroke();
}
