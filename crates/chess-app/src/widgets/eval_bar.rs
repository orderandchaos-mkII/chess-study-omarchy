//! Crisp monochrome vertical evaluation meter (`-6..+6` + forced mate).

use chess_state::{board::Orientation, eval::EvalScore};
use chess_theme::OmarchyPalette;
use gtk4::cairo;

/// Renders a rounded vertical monochrome evaluation bar into `cr` inside
/// `(x, y, width, height)` aligned directly alongside the chessboard.
#[allow(clippy::too_many_arguments)]
pub fn draw_eval_bar(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    score: Option<EvalScore>,
    orientation: Orientation,
    palette: &OmarchyPalette,
) {
    if width < 4.0 || height < 16.0 {
        return;
    }
    let _ = cr.save();
    cr.translate(x, y);

    let tokens = palette.semantic();
    let colors = tokens.eval_bar;
    let white_share = score.map(EvalScore::white_share).unwrap_or(0.5);

    let radius = 4.0_f64.min(width * 0.35);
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
    let white_y = match orientation {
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
    if let Some(score) = score {
        let label = score.format_label();
        let white_ahead = score.clamped_pawns() >= 0.0;
        let put_bottom = match orientation {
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
        let mut font_size = if label.chars().count() > 4 { 7.6 } else { 8.6 };
        cr.set_font_size(font_size);
        let max_w = (width - 4.0).max(8.0);
        if let Ok(ext) = cr.text_extents(&label)
            && ext.width() > max_w
        {
            font_size = (font_size * (max_w / ext.width())).max(6.2);
            cr.set_font_size(font_size);
        }
        if let Ok(ext) = cr.text_extents(&label) {
            let tx = (width - ext.width()) * 0.5 - ext.x_bearing();
            let ty = if put_bottom {
                height - 6.0
            } else {
                6.0 - ext.y_bearing()
            };
            cr.move_to(tx, ty);
            let _ = cr.show_text(&label);
        }
    }

    let _ = cr.restore();

    // Hairline border
    let (fr, fg, fb) = palette.foreground.to_floats();
    cr.set_source_rgba(fr, fg, fb, 0.22);
    cr.set_line_width(1.0);
    rounded_rect(cr, 0.5, 0.5, width - 1.0, height - 1.0, radius);
    let _ = cr.stroke();

    let _ = cr.restore();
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
