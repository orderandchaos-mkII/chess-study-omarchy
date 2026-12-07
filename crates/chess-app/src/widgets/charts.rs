//! Cairo clickable evaluation chart (`-6..+6` pawns) for Study -> Review.

use chess_state::{
    eval::{EvalPoint, MoveGrade},
    games::{ChartSeriesPoint, OverviewChartMode},
    moves::{MoveTimePoint, format_clock_exact, format_think_time},
};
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

// ── Overview Trend / Bar Chart ───────────────────────────────────────────────

struct TrendChartState {
    points: Vec<ChartSeriesPoint>,
    mode: OverviewChartMode,
    palette: OmarchyPalette,
    hover_idx: Option<usize>,
}

/// Interactive Cairo line/bar chart used inside `Games → Overview` (`Rating` | `Accuracy` | `Activity`).
pub struct TrendChartWidget {
    area: gtk::DrawingArea,
    state: Rc<RefCell<TrendChartState>>,
}

impl TrendChartWidget {
    pub fn new(palette: OmarchyPalette) -> Self {
        let area = gtk::DrawingArea::builder()
            .hexpand(true)
            .content_height(186)
            .height_request(186)
            .build();
        let state = Rc::new(RefCell::new(TrendChartState {
            points: Vec::new(),
            mode: OverviewChartMode::Rating,
            palette,
            hover_idx: None,
        }));

        {
            let state = Rc::clone(&state);
            area.set_draw_func(move |_, cr, w, h| {
                draw_trend_chart(cr, f64::from(w), f64::from(h), &state.borrow());
            });
        }

        let motion = gtk::EventControllerMotion::new();
        {
            let area = area.clone();
            let state = Rc::clone(&state);
            motion.connect_motion(move |_, x, _| {
                let w = f64::from(area.width()).max(1.0);
                let pad_l = 44.0;
                let pad_r = 14.0;
                let inner_w = (w - pad_l - pad_r).max(1.0);
                let mut st = state.borrow_mut();
                let next = if st.points.is_empty() {
                    None
                } else if st.points.len() == 1 {
                    Some(0)
                } else if st.mode == OverviewChartMode::Activity {
                    let frac = ((x - pad_l) / inner_w).clamp(0.0, 0.9999);
                    Some((frac * st.points.len() as f64) as usize)
                } else {
                    let frac = ((x - pad_l) / inner_w).clamp(0.0, 1.0);
                    Some((frac * (st.points.len() - 1) as f64).round() as usize)
                };
                if st.hover_idx != next {
                    st.hover_idx = next;
                    let tip = next
                        .and_then(|i| st.points.get(i))
                        .map(|p| p.detail.clone());
                    drop(st);
                    area.set_tooltip_text(tip.as_deref());
                    area.queue_draw();
                }
            });
        }
        {
            let area = area.clone();
            let state = Rc::clone(&state);
            motion.connect_leave(move |_| {
                let mut st = state.borrow_mut();
                if st.hover_idx.take().is_some() {
                    drop(st);
                    area.set_tooltip_text(None);
                    area.queue_draw();
                }
            });
        }
        area.add_controller(motion);

        Self { area, state }
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    pub fn update(
        &self,
        points: Vec<ChartSeriesPoint>,
        mode: OverviewChartMode,
        palette: &OmarchyPalette,
    ) {
        {
            let mut st = self.state.borrow_mut();
            st.points = points;
            st.mode = mode;
            st.palette = palette.clone();
            st.hover_idx = None;
        }
        self.area.set_tooltip_text(None);
        self.area.queue_draw();
    }
}

fn draw_trend_chart(cr: &cairo::Context, width: f64, height: f64, st: &TrendChartState) {
    if width < 64.0 || height < 48.0 {
        return;
    }
    let tokens = st.palette.semantic();
    let pad_l = 44.0;
    let pad_r = 14.0;
    let pad_t = 14.0;
    let pad_b = 26.0;
    let inner_w = (width - pad_l - pad_r).max(1.0);
    let inner_h = (height - pad_t - pad_b).max(1.0);

    let (sr, sg, sb) = tokens.surface_card.to_floats();
    rounded_rect(cr, 0.0, 0.0, width, height, 8.0);
    cr.set_source_rgb(sr, sg, sb);
    let _ = cr.fill();

    let (fr, fg, fb) = st.palette.foreground.to_floats();
    let (mr, mg, mb) = tokens.text_muted.to_floats();
    let (ar, ag, ab) = tokens.accent.to_floats();

    if st.points.is_empty() {
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(12.0);
        let msg = match st.mode {
            OverviewChartMode::Rating => "No rated monthly data yet for these filters.",
            OverviewChartMode::Accuracy => "No accuracy data recorded for these filters.",
            OverviewChartMode::Activity => "No monthly game activity for these filters.",
        };
        if let Ok(ext) = cr.text_extents(msg) {
            cr.set_source_rgba(mr, mg, mb, 0.9);
            cr.move_to(
                (width - ext.width()) * 0.5 - ext.x_bearing(),
                (height - ext.height()) * 0.5 - ext.y_bearing(),
            );
            let _ = cr.show_text(msg);
        }
        rounded_rect(cr, 0.5, 0.5, width - 1.0, height - 1.0, 8.0);
        cr.set_source_rgba(fr, fg, fb, 0.14);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        return;
    }

    let raw_min = st
        .points
        .iter()
        .map(|p| p.value)
        .fold(f64::INFINITY, f64::min);
    let raw_max = st
        .points
        .iter()
        .map(|p| p.value)
        .fold(f64::NEG_INFINITY, f64::max);
    let (min_v, max_v) = match st.mode {
        OverviewChartMode::Activity => (0.0, raw_max.max(4.0)),
        OverviewChartMode::Accuracy => {
            let lo = (raw_min - 5.0).floor().clamp(0.0, 95.0);
            let hi = (raw_max + 5.0).ceil().clamp(lo + 5.0, 100.0);
            (lo, hi)
        }
        OverviewChartMode::Rating => {
            let span = (raw_max - raw_min).max(40.0);
            let pad = (span * 0.15).ceil();
            ((raw_min - pad).floor(), (raw_max + pad).ceil())
        }
    };
    let span = (max_v - min_v).max(1.0);
    let y_for = |v: f64| pad_t + inner_h - ((v - min_v) / span).clamp(0.0, 1.0) * inner_h;

    // 3 horizontal gridlines + Y-axis labels
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(10.0);
    for step in 0..=2 {
        let frac = f64::from(step) / 2.0;
        let v = max_v - frac * span;
        let y = pad_t + frac * inner_h;
        cr.set_source_rgba(fr, fg, fb, if step == 2 { 0.22 } else { 0.10 });
        cr.set_line_width(1.0);
        cr.move_to(pad_l, y);
        cr.line_to(width - pad_r, y);
        let _ = cr.stroke();

        let lbl = match st.mode {
            OverviewChartMode::Accuracy => format!("{v:.0}%"),
            _ => format!("{v:.0}"),
        };
        if let Ok(ext) = cr.text_extents(&lbl) {
            cr.set_source_rgba(mr, mg, mb, 0.88);
            cr.move_to(
                pad_l - ext.width() - 6.0 - ext.x_bearing(),
                y + ext.height() * 0.35,
            );
            let _ = cr.show_text(&lbl);
        }
    }

    let n = st.points.len();
    if st.mode == OverviewChartMode::Activity {
        let slot = inner_w / n as f64;
        let bar_w = (slot * 0.68).clamp(3.0, 34.0);
        for (i, pt) in st.points.iter().enumerate() {
            let cx = pad_l + (i as f64 + 0.5) * slot;
            let x = cx - bar_w * 0.5;
            let y = y_for(pt.value);
            let bh = (pad_t + inner_h - y).max(2.0);
            let is_hover = st.hover_idx == Some(i);
            rounded_rect(cr, x, y, bar_w, bh, 3.0_f64.min(bar_w * 0.4));
            cr.set_source_rgba(ar, ag, ab, if is_hover { 0.95 } else { 0.68 });
            let _ = cr.fill();
        }
    } else {
        let x_for = |i: usize| {
            if n == 1 {
                pad_l + inner_w * 0.5
            } else {
                pad_l + (i as f64 / (n - 1) as f64) * inner_w
            }
        };
        if n >= 2 {
            // Subtle area fill
            cr.move_to(x_for(0), pad_t + inner_h);
            for (i, pt) in st.points.iter().enumerate() {
                cr.line_to(x_for(i), y_for(pt.value));
            }
            cr.line_to(x_for(n - 1), pad_t + inner_h);
            cr.close_path();
            let grad = cairo::LinearGradient::new(0.0, pad_t, 0.0, pad_t + inner_h);
            grad.add_color_stop_rgba(0.0, ar, ag, ab, 0.28);
            grad.add_color_stop_rgba(1.0, ar, ag, ab, 0.02);
            let _ = cr.set_source(&grad);
            let _ = cr.fill();

            // Stroke
            cr.set_source_rgba(ar, ag, ab, 0.94);
            cr.set_line_width(2.0);
            cr.move_to(x_for(0), y_for(st.points[0].value));
            for (i, pt) in st.points.iter().enumerate().skip(1) {
                cr.line_to(x_for(i), y_for(pt.value));
            }
            let _ = cr.stroke();
        }
        // Data point markers (always show if <= 18 points, plus hovered / last)
        for (i, pt) in st.points.iter().enumerate() {
            let is_hover = st.hover_idx == Some(i);
            if n <= 18 || is_hover || i + 1 == n {
                let x = x_for(i);
                let y = y_for(pt.value);
                if is_hover {
                    cr.set_source_rgba(ar, ag, ab, 0.25);
                    cr.set_line_width(1.0);
                    cr.move_to(x, pad_t);
                    cr.line_to(x, pad_t + inner_h);
                    let _ = cr.stroke();
                }
                cr.set_source_rgb(ar, ag, ab);
                cr.arc(x, y, if is_hover { 4.5 } else { 2.8 }, 0.0, TAU);
                let _ = cr.fill();
            }
        }
    }

    // X-axis sparse labels (first, middle, last or up to 5)
    let label_indices: Vec<usize> = if n <= 5 {
        (0..n).collect()
    } else {
        let max_labels = ((inner_w / 72.0).floor() as usize).clamp(2, 6);
        (0..max_labels)
            .map(|k| k * (n - 1) / (max_labels - 1))
            .collect()
    };
    cr.set_font_size(9.8);
    cr.set_source_rgba(mr, mg, mb, 0.88);
    for idx in label_indices {
        let lbl = &st.points[idx].label;
        let cx = if st.mode == OverviewChartMode::Activity {
            pad_l + (idx as f64 + 0.5) * (inner_w / n as f64)
        } else if n == 1 {
            pad_l + inner_w * 0.5
        } else {
            pad_l + (idx as f64 / (n - 1) as f64) * inner_w
        };
        if let Ok(ext) = cr.text_extents(lbl) {
            let tx =
                (cx - ext.width() * 0.5).clamp(pad_l, (width - pad_r - ext.width()).max(pad_l));
            cr.move_to(tx - ext.x_bearing(), height - 8.0);
            let _ = cr.show_text(lbl);
        }
    }

    // Hovered detail callout badge top-right
    if let Some(hi) = st.hover_idx
        && let Some(pt) = st.points.get(hi)
    {
        cr.set_font_size(10.2);
        if let Ok(ext) = cr.text_extents(&pt.detail) {
            let bw = ext.width() + 12.0;
            let bh = 18.0;
            let bx = width - pad_r - bw;
            let by = 4.0;
            rounded_rect(cr, bx, by, bw, bh, 5.0);
            let (or, og, ob) = tokens.surface_overlay.to_floats();
            cr.set_source_rgba(or, og, ob, 0.94);
            let _ = cr.fill();
            cr.set_source_rgba(fr, fg, fb, 0.92);
            cr.move_to(bx + 6.0 - ext.x_bearing(), by + 13.0);
            let _ = cr.show_text(&pt.detail);
        }
    }

    rounded_rect(cr, 0.5, 0.5, width - 1.0, height - 1.0, 8.0);
    cr.set_source_rgba(fr, fg, fb, 0.14);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

/// Compact rounded Win / Draw / Loss bar shared across Games hub tables & KPI cards.
pub fn wdl_bar_widget(
    wins: u64,
    draws: u64,
    losses: u64,
    unfinished: u64,
    width_px: i32,
    height_px: i32,
    palette: &OmarchyPalette,
) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_width(width_px)
        .width_request(width_px)
        .content_height(height_px)
        .height_request(height_px)
        .valign(gtk::Align::Center)
        .build();
    let tokens = palette.semantic();
    let fg = palette.foreground;
    area.set_draw_func(move |_, cr, w, h| {
        let w = f64::from(w);
        let h = f64::from(h);
        if w < 4.0 || h < 4.0 {
            return;
        }
        let radius = (h * 0.42).min(5.0);
        let _ = cr.save();
        rounded_rect(cr, 0.0, 0.0, w, h, radius);
        cr.clip();

        let total = (wins + draws + losses + unfinished).max(1) as f64;
        let ww = (wins as f64 / total) * w;
        let dw = (draws as f64 / total) * w;
        let lw = (losses as f64 / total) * w;
        let uw = (w - ww - dw - lw).max(0.0);

        let (wr, wg, wb) = tokens.grades.best.to_floats();
        cr.set_source_rgba(wr, wg, wb, 0.85);
        cr.rectangle(0.0, 0.0, ww, h);
        let _ = cr.fill();

        let (dr, dg, db) = tokens.text_muted.to_floats();
        cr.set_source_rgba(dr, dg, db, 0.55);
        cr.rectangle(ww, 0.0, dw, h);
        let _ = cr.fill();

        let (lr, lg, lb) = tokens.grades.blunder.to_floats();
        cr.set_source_rgba(lr, lg, lb, 0.82);
        cr.rectangle(ww + dw, 0.0, lw, h);
        let _ = cr.fill();

        if uw > 0.25 {
            let (ur, ug, ub) = tokens.surface_overlay.to_floats();
            cr.set_source_rgb(ur, ug, ub);
            cr.rectangle(ww + dw + lw, 0.0, uw, h);
            let _ = cr.fill();
        }
        let _ = cr.restore();

        let (fr, fg_c, fb) = fg.to_floats();
        cr.set_source_rgba(fr, fg_c, fb, 0.24);
        cr.set_line_width(1.0);
        rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, radius);
        let _ = cr.stroke();
    });
    area
}

struct TimeChartState {
    points: Vec<MoveTimePoint>,
    current_node: usize,
    palette: OmarchyPalette,
}

/// Clickable mirror bar chart of think time per move (`White` up / `Black` down).
pub struct TimeChartWidget {
    area: gtk::DrawingArea,
    state: Rc<RefCell<TimeChartState>>,
    on_select: SelectCallback,
}

impl TimeChartWidget {
    pub fn new(palette: OmarchyPalette) -> Self {
        let area = gtk::DrawingArea::builder()
            .hexpand(true)
            .content_height(88)
            .height_request(88)
            .tooltip_text("Click any bar to jump to that move (White up · Black down)")
            .build();
        area.set_cursor_from_name(Some("pointer"));
        let state = Rc::new(RefCell::new(TimeChartState {
            points: Vec::new(),
            current_node: 0,
            palette,
        }));
        let on_select: SelectCallback = Rc::new(RefCell::new(None));

        {
            let state = Rc::clone(&state);
            area.set_draw_func(move |_, cr, w, h| {
                let st = state.borrow();
                draw_time_chart(cr, f64::from(w), f64::from(h), &st);
            });
        }
        {
            let area_c = area.clone();
            let state = Rc::clone(&state);
            let on_select = Rc::clone(&on_select);
            let click = gtk::GestureClick::builder().button(1).build();
            click.connect_pressed(move |_, _, x, _| {
                let w = f64::from(area_c.width());
                let picked = {
                    let st = state.borrow();
                    time_chart_hit(&st.points, w, x).map(|p| p.node_id)
                };
                if let Some(nid) = picked
                    && let Some(cb) = on_select.borrow().as_ref().cloned()
                {
                    cb(nid);
                }
            });
            area.add_controller(click);
        }
        {
            let area_c = area.clone();
            let state = Rc::clone(&state);
            let motion = gtk::EventControllerMotion::new();
            motion.connect_motion(move |_, x, _| {
                let w = f64::from(area_c.width());
                let tip = {
                    let st = state.borrow();
                    time_chart_hit(&st.points, w, x).map(|p| {
                        let pfx = if p.is_black {
                            format!("{}… {}", p.move_number, p.san)
                        } else {
                            format!("{}. {}", p.move_number, p.san)
                        };
                        format!(
                            "{pfx} · Spent {} ({} left)",
                            format_think_time(p.spent_secs),
                            format_clock_exact(p.clock_secs)
                        )
                    })
                };
                area_c.set_tooltip_text(tip.as_deref());
            });
            area.add_controller(motion);
        }

        Self {
            area,
            state,
            on_select,
        }
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    pub fn connect_select<F>(&self, callback: F)
    where
        F: Fn(usize) + 'static,
    {
        *self.on_select.borrow_mut() = Some(Rc::new(callback));
    }

    pub fn update(
        &self,
        points: Vec<MoveTimePoint>,
        current_node: usize,
        palette: &OmarchyPalette,
    ) {
        {
            let mut st = self.state.borrow_mut();
            st.points = points;
            st.current_node = current_node;
            st.palette = palette.clone();
        }
        self.area.queue_draw();
    }
}

fn time_chart_hit(points: &[MoveTimePoint], w: f64, x: f64) -> Option<&MoveTimePoint> {
    if points.is_empty() || w < 24.0 {
        return None;
    }
    let pad_x = 10.0;
    let inner_w = (w - pad_x * 2.0).max(1.0);
    let idx = (((x - pad_x) / inner_w) * points.len() as f64).floor() as isize;
    points.get(idx.clamp(0, points.len() as isize - 1) as usize)
}

fn draw_time_chart(cr: &cairo::Context, w: f64, h: f64, st: &TimeChartState) {
    if w < 16.0 || h < 16.0 {
        return;
    }
    let tokens = st.palette.semantic();
    let (sr, sg, sb) = tokens.surface_raised.to_floats();
    rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, 8.0);
    cr.set_source_rgb(sr, sg, sb);
    let _ = cr.fill_preserve();
    let (fr, fg, fb) = st.palette.foreground.to_floats();
    cr.set_source_rgba(fr, fg, fb, 0.14);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    if st.points.is_empty() {
        return;
    }
    let pad_x = 10.0;
    let pad_y = 8.0;
    let inner_w = (w - pad_x * 2.0).max(1.0);
    let mid_y = h * 0.5;
    let half_h = (mid_y - pad_y).max(4.0);

    // Center baseline separating White (above) and Black (below)
    cr.set_source_rgba(fr, fg, fb, 0.20);
    cr.set_line_width(1.0);
    cr.move_to(pad_x, mid_y);
    cr.line_to(w - pad_x, mid_y);
    let _ = cr.stroke();

    let max_spent = st
        .points
        .iter()
        .map(|p| p.spent_secs)
        .fold(10.0_f64, f64::max);
    let step = inner_w / st.points.len() as f64;
    let bar_w = (step * 0.78).clamp(1.6, 12.0);
    let (ar, ag, ab) = tokens.accent.to_floats();

    for (i, p) in st.points.iter().enumerate() {
        let cx = pad_x + (i as f64 + 0.5) * step;
        let frac = (p.spent_secs / max_spent).clamp(0.0, 1.0).sqrt();
        let bh = (half_h * frac).max(1.5);
        let is_cur = p.node_id == st.current_node;
        let is_crit = p.clock_secs < 20.0;
        let is_long = p.spent_secs >= 30.0 && frac >= 0.65;

        if is_cur {
            cr.set_source_rgba(ar, ag, ab, 0.45);
            cr.set_line_width(1.5);
            cr.move_to(cx, pad_y * 0.6);
            cr.line_to(cx, h - pad_y * 0.6);
            let _ = cr.stroke();
        }
        if is_cur {
            cr.set_source_rgba(ar, ag, ab, 0.96);
        } else if is_crit {
            cr.set_source_rgba(0.85, 0.35, 0.35, 0.88);
        } else if is_long {
            cr.set_source_rgba(0.85, 0.57, 0.15, 0.85);
        } else if p.is_black {
            cr.set_source_rgba(fr, fg, fb, 0.42);
        } else {
            cr.set_source_rgba(fr, fg, fb, 0.72);
        }
        let x = cx - bar_w * 0.5;
        let y = if p.is_black {
            mid_y + 0.5
        } else {
            mid_y - bh - 0.5
        };
        cr.rectangle(x, y, bar_w, bh);
        let _ = cr.fill();
    }
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi * 0.5);
    cr.arc(x + r, y + h - r, r, pi * 0.5, pi);
    cr.arc(x + r, y + r, r, pi, pi * 1.5);
    cr.close_path();
}
