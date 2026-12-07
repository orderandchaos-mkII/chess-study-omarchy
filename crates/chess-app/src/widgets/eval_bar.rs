//! Crisp monochrome vertical evaluation meter (`-6..+6` + forced mate).

use adw::prelude::*;
use chess_state::{board::Orientation, eval::EvalScore};
use chess_theme::OmarchyPalette;
use gtk4::{self as gtk, cairo};
use libadwaita as adw;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone)]
struct EvalBarState {
    score: Option<EvalScore>,
    orientation: Orientation,
    palette: OmarchyPalette,
}

pub struct EvalBarWidget {
    area: gtk::DrawingArea,
    state: Rc<RefCell<EvalBarState>>,
}

impl EvalBarWidget {
    pub fn new(palette: OmarchyPalette) -> Self {
        let area = gtk::DrawingArea::builder()
            .content_width(28)
            .width_request(28)
            .vexpand(true)
            .build();
        let state = Rc::new(RefCell::new(EvalBarState {
            score: None,
            orientation: Orientation::White,
            palette,
        }));

        {
            let state = Rc::clone(&state);
            area.set_draw_func(move |_, cr, width, height| {
                let st = state.borrow();
                draw_eval_bar(cr, f64::from(width), f64::from(height), &st);
            });
        }

        Self { area, state }
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    pub fn set_visible(&self, visible: bool) {
        self.area.set_visible(visible);
    }

    pub fn update(
        &self,
        score: Option<EvalScore>,
        orientation: Orientation,
        palette: &OmarchyPalette,
    ) {
        {
            let mut st = self.state.borrow_mut();
            st.score = score;
            st.orientation = orientation;
            st.palette = palette.clone();
        }
        self.area.queue_draw();
    }
}

fn draw_eval_bar(cr: &cairo::Context, width: f64, height: f64, st: &EvalBarState) {
    if width < 4.0 || height < 16.0 {
        return;
    }
    let tokens = st.palette.semantic();
    let colors = tokens.eval_bar;
    let white_share = st.score.map(EvalScore::white_share).unwrap_or(0.5);

    let radius = 5.0_f64.min(width * 0.4);
    rounded_rect(cr, 0.5, 0.5, width - 1.0, height - 1.0, radius);
    let _ = cr.save();
    cr.clip();

    // Base fill: black advantage colour
    let (br, bg, bb) = colors.black_fill.to_floats();
    cr.set_source_rgb(br, bg, bb);
    cr.rectangle(0.0, 0.0, width, height);
    let _ = cr.fill();

    // White portion (bottom when White oriented, top when flipped)
    let white_h = (height * white_share).clamp(0.0, height);
    let white_y = match st.orientation {
        Orientation::White => height - white_h,
        Orientation::Black => 0.0,
    };
    let (wr, wg, wb) = colors.white_fill.to_floats();
    cr.set_source_rgb(wr, wg, wb);
    cr.rectangle(0.0, white_y, width, white_h);
    let _ = cr.fill();

    // Subtle 0.0 equality midline
    let (mr, mg, mb) = colors.midline.to_floats();
    cr.set_source_rgba(mr, mg, mb, 0.45);
    cr.set_line_width(1.0);
    cr.move_to(0.0, height * 0.5);
    cr.line_to(width, height * 0.5);
    let _ = cr.stroke();

    // Compact numeric readout positioned in the larger half
    if let Some(score) = st.score {
        let label = score.format_label();
        let white_ahead = score.clamped_pawns() >= 0.0;
        let put_bottom = match st.orientation {
            Orientation::White => white_ahead,
            Orientation::Black => !white_ahead,
        };
        let (tr, tg, tb) = if white_ahead {
            colors.black_text.to_floats()
        } else {
            colors.white_text.to_floats()
        };
        cr.set_source_rgb(tr, tg, tb);
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        cr.set_font_size(if label.len() > 4 { 7.5 } else { 8.5 });
        if let Ok(ext) = cr.text_extents(&label) {
            let tx = (width - ext.width()) * 0.5 - ext.x_bearing();
            let ty = if put_bottom {
                height - 5.0
            } else {
                5.0 + ext.height()
            };
            cr.move_to(tx, ty);
            let _ = cr.show_text(&label);
        }
    }

    let _ = cr.restore();

    // Hairline border
    let (fr, fg, fb) = st.palette.foreground.to_floats();
    cr.set_source_rgba(fr, fg, fb, 0.22);
    cr.set_line_width(1.0);
    rounded_rect(cr, 0.5, 0.5, width - 1.0, height - 1.0, radius);
    let _ = cr.stroke();
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi * 0.5);
    cr.arc(x + r, y + h - r, r, pi * 0.5, pi);
    cr.arc(x + r, y + r, r, pi, pi * 1.5);
    cr.close_path();
}
