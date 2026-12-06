//! Generates the GTK 4 custom CSS overlay layered atop Omarchy's inherited
//! `~/.config/gtk-4.0/gtk.css` styling.

use crate::{OmarchyPalette, SemanticTokens};

pub fn generate_gtk_css(palette: &OmarchyPalette) -> String {
    let t: SemanticTokens = palette.semantic();
    let border = t.border_color.to_rgba(0.16);
    let border_strong = t.border_color.to_rgba(0.28);
    let accent_soft = t.accent.to_rgba(0.16);
    let brilliant_bg = t.grades.brilliant.to_rgba(0.16);
    let great_bg = t.grades.great.to_rgba(0.16);
    let best_bg = t.grades.best.to_rgba(0.16);
    let good_bg = t.grades.good.to_rgba(0.14);
    let inaccuracy_bg = t.grades.inaccuracy.to_rgba(0.16);
    let mistake_bg = t.grades.mistake.to_rgba(0.16);
    let blunder_bg = t.grades.blunder.to_rgba(0.18);

    format!(
        r#"/* Generated dynamically by chess-theme from Omarchy colors.toml */
@define-color chess_bg {bg};
@define-color chess_fg {fg};
@define-color chess_muted {muted};
@define-color chess_surface_1 {s1};
@define-color chess_surface_2 {s2};
@define-color chess_surface_3 {s3};
@define-color chess_accent {accent};
@define-color chess_accent_fg {accent_fg};
@define-color chess_selection_bg {sel_bg};
@define-color chess_selection_fg {sel_fg};
@define-color chess_board_light {b_light};
@define-color chess_board_dark {b_dark};
@define-color chess_eval_white {e_white};
@define-color chess_eval_black {e_black};
@define-color chess_grade_brilliant {g_brilliant};
@define-color chess_grade_great {g_great};
@define-color chess_grade_best {g_best};
@define-color chess_grade_excellent {g_excellent};
@define-color chess_grade_good {g_good};
@define-color chess_grade_inaccuracy {g_inaccuracy};
@define-color chess_grade_mistake {g_mistake};
@define-color chess_grade_blunder {g_blunder};

.tabular-nums {{
  font-variant-numeric: tabular-nums;
}}

.chess-header {{
  min-height: 42px;
  border-bottom: 1px solid {border};
}}

.chess-surface {{
  background-color: @chess_surface_1;
  border: 1px solid {border};
  border-radius: 10px;
}}

.chess-card {{
  background-color: @chess_surface_2;
  border: 1px solid {border};
  border-radius: 10px;
  padding: 12px 14px;
}}

.chess-kpi-value {{
  font-size: 1.45em;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
}}

.chess-kpi-label {{
  color: @chess_muted;
  font-size: 0.85em;
}}

.chess-pill {{
  background-color: @chess_surface_3;
  border: 1px solid {border};
  border-radius: 999px;
  padding: 2px 10px;
  font-size: 0.85em;
}}

.chess-pill.active {{
  background-color: {accent_soft};
  border-color: @chess_accent;
  color: @chess_accent;
}}

.chess-banner {{
  background-color: @chess_surface_2;
  border-bottom: 1px solid {border_strong};
  padding: 6px 12px;
}}

.move-current {{
  background-color: @chess_selection_bg;
  color: @chess_selection_fg;
  border-radius: 5px;
}}

.grade-brilliant {{
  color: @chess_grade_brilliant;
  background-color: {brilliant_bg};
  border-radius: 6px;
  padding: 1px 6px;
}}

.grade-great {{
  color: @chess_grade_great;
  background-color: {great_bg};
  border-radius: 6px;
  padding: 1px 6px;
}}

.grade-best,
.grade-excellent {{
  color: @chess_grade_best;
  background-color: {best_bg};
  border-radius: 6px;
  padding: 1px 6px;
}}

.grade-good {{
  color: @chess_grade_good;
  background-color: {good_bg};
  border-radius: 6px;
  padding: 1px 6px;
}}

.grade-inaccuracy {{
  color: @chess_grade_inaccuracy;
  background-color: {inaccuracy_bg};
  border-radius: 6px;
  padding: 1px 6px;
}}

.grade-mistake {{
  color: @chess_grade_mistake;
  background-color: {mistake_bg};
  border-radius: 6px;
  padding: 1px 6px;
}}

.grade-blunder {{
  color: @chess_grade_blunder;
  background-color: {blunder_bg};
  border-radius: 6px;
  padding: 1px 6px;
}}
"#,
        bg = t.surface_base.to_hex(),
        fg = t.text_primary.to_hex(),
        muted = t.text_muted.to_hex(),
        s1 = t.surface_raised.to_hex(),
        s2 = t.surface_card.to_hex(),
        s3 = t.surface_overlay.to_hex(),
        accent = t.accent.to_hex(),
        accent_fg = t.accent_fg.to_hex(),
        sel_bg = palette.selection_background.to_hex(),
        sel_fg = palette.selection_foreground.to_hex(),
        b_light = t.board.light_square.to_hex(),
        b_dark = t.board.dark_square.to_hex(),
        e_white = t.eval_bar.white_fill.to_hex(),
        e_black = t.eval_bar.black_fill.to_hex(),
        g_brilliant = t.grades.brilliant.to_hex(),
        g_great = t.grades.great.to_hex(),
        g_best = t.grades.best.to_hex(),
        g_excellent = t.grades.excellent.to_hex(),
        g_good = t.grades.good.to_hex(),
        g_inaccuracy = t.grades.inaccuracy.to_hex(),
        g_mistake = t.grades.mistake.to_hex(),
        g_blunder = t.grades.blunder.to_hex(),
    )
}
