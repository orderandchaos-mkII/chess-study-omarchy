//! Generates the GTK 4 + Libadwaita CSS overlay derived from the active Omarchy
//! `colors.toml` palette, theming both standard chrome (window, headerbar, cards,
//! popovers, dialogs, accent) and chess-specific semantic classes live.

use crate::{OmarchyPalette, Rgb, SemanticTokens};

struct GradeTextColors {
    brilliant: Rgb,
    great: Rgb,
    best: Rgb,
    excellent: Rgb,
    good: Rgb,
    inaccuracy: Rgb,
    mistake: Rgb,
    blunder: Rgb,
    accent_text: Rgb,
}

fn readable_grade_colors(palette: &OmarchyPalette, t: &SemanticTokens) -> GradeTextColors {
    let target = if palette.is_light {
        Rgb::new(0x10, 0x11, 0x16)
    } else {
        Rgb::new(0xf7, 0xf8, 0xfb)
    };
    let on_pill = |color: Rgb, alpha: f32| -> Rgb {
        let backdrop = color.over(t.surface_raised, alpha);
        color.ensure_contrast(backdrop, target, 4.5)
    };
    GradeTextColors {
        brilliant: on_pill(t.grades.brilliant, 0.16),
        great: on_pill(t.grades.great, 0.16),
        best: on_pill(t.grades.best, 0.16),
        excellent: on_pill(t.grades.excellent, 0.16),
        good: on_pill(t.grades.good, 0.14),
        inaccuracy: on_pill(t.grades.inaccuracy, 0.16),
        mistake: on_pill(t.grades.mistake, 0.16),
        blunder: on_pill(t.grades.blunder, 0.18),
        accent_text: t
            .accent
            .ensure_contrast(t.accent.over(t.surface_raised, 0.16), target, 4.5),
    }
}

/// Generates GTK 4.14 / Libadwaita 1.5 compatible CSS using `@define-color` tokens.
pub fn generate_gtk_css(palette: &OmarchyPalette) -> String {
    let t: SemanticTokens = palette.semantic();
    let gt = readable_grade_colors(palette, &t);
    let border = t.border_color.to_rgba(0.14);
    let border_strong = t.border_color.to_rgba(0.24);
    let accent_soft = t.accent.to_rgba(0.16);
    let brilliant_bg = t.grades.brilliant.to_rgba(0.16);
    let great_bg = t.grades.great.to_rgba(0.16);
    let best_bg = t.grades.best.to_rgba(0.16);
    let excellent_bg = t.grades.excellent.to_rgba(0.16);
    let good_bg = t.grades.good.to_rgba(0.14);
    let inaccuracy_bg = t.grades.inaccuracy.to_rgba(0.16);
    let mistake_bg = t.grades.mistake.to_rgba(0.16);
    let blunder_bg = t.grades.blunder.to_rgba(0.18);
    let header_bg = if palette.is_light {
        t.surface_base.mix(t.text_primary, 0.03)
    } else {
        t.surface_base.mix(Rgb::new(0x00, 0x00, 0x00), 0.16)
    };
    let sel_fg = palette.selection_foreground.ensure_contrast(
        palette.selection_background,
        if palette.is_light {
            Rgb::new(0x10, 0x11, 0x16)
        } else {
            Rgb::new(0xf7, 0xf8, 0xfb)
        },
        4.5,
    );

    format!(
        r#"/* Generated dynamically by chess-theme from Omarchy colors.toml */
@define-color window_bg_color {bg};
@define-color window_fg_color {fg};
@define-color view_bg_color {s1};
@define-color view_fg_color {fg};
@define-color headerbar_bg_color {header_bg};
@define-color headerbar_fg_color {fg};
@define-color headerbar_border_color {border_strong};
@define-color headerbar_backdrop_color {bg};
@define-color card_bg_color {s2};
@define-color card_fg_color {fg};
@define-color dialog_bg_color {s1};
@define-color dialog_fg_color {fg};
@define-color popover_bg_color {s2};
@define-color popover_fg_color {fg};
@define-color sidebar_bg_color {s1};
@define-color sidebar_fg_color {fg};
@define-color accent_bg_color {accent};
@define-color accent_fg_color {accent_fg};
@define-color accent_color {accent_text};

@define-color chess_bg {bg};
@define-color chess_fg {fg};
@define-color chess_muted {muted};
@define-color chess_surface_1 {s1};
@define-color chess_surface_2 {s2};
@define-color chess_surface_3 {s3};
@define-color chess_accent {accent};
@define-color chess_accent_fg {accent_fg};
@define-color chess_accent_text {accent_text};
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
  background-color: {header_bg};
  color: {fg};
  min-height: 44px;
  border-bottom: 1px solid {border};
}}

.chess-surface {{
  background-color: {s1};
  border: 1px solid {border};
  border-radius: 10px;
}}

.chess-card {{
  background-color: {s2};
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
  color: {muted};
  font-size: 0.85em;
}}

.chess-pill {{
  background-color: {s3};
  border: 1px solid {border};
  border-radius: 999px;
  padding: 2px 10px;
  font-size: 0.85em;
}}

.chess-pill.active {{
  background-color: {accent_soft};
  border-color: {accent};
  color: {accent_text};
}}

.chess-banner {{
  background-color: {s2};
  border-bottom: 1px solid {border_strong};
  padding: 6px 12px;
}}

.move-current {{
  background-color: {sel_bg};
  color: {sel_fg};
  border-radius: 6px;
  font-weight: 600;
}}

.grade-brilliant {{
  color: {gt_brilliant};
  background-color: {brilliant_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-great {{
  color: {gt_great};
  background-color: {great_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-best {{
  color: {gt_best};
  background-color: {best_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-excellent {{
  color: {gt_excellent};
  background-color: {excellent_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-good {{
  color: {gt_good};
  background-color: {good_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-inaccuracy {{
  color: {gt_inaccuracy};
  background-color: {inaccuracy_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-mistake {{
  color: {gt_mistake};
  background-color: {mistake_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-blunder {{
  color: {gt_blunder};
  background-color: {blunder_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}
"#,
        bg = t.surface_base.to_hex(),
        header_bg = header_bg.to_hex(),
        fg = t.text_primary.to_hex(),
        muted = t.text_muted.to_hex(),
        s1 = t.surface_raised.to_hex(),
        s2 = t.surface_card.to_hex(),
        s3 = t.surface_overlay.to_hex(),
        accent = t.accent.to_hex(),
        accent_fg = t.accent_fg.to_hex(),
        accent_text = gt.accent_text.to_hex(),
        sel_bg = palette.selection_background.to_hex(),
        sel_fg = sel_fg.to_hex(),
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
        gt_brilliant = gt.brilliant.to_hex(),
        gt_great = gt.great.to_hex(),
        gt_best = gt.best.to_hex(),
        gt_excellent = gt.excellent.to_hex(),
        gt_good = gt.good.to_hex(),
        gt_inaccuracy = gt.inaccuracy.to_hex(),
        gt_mistake = gt.mistake.to_hex(),
        gt_blunder = gt.blunder.to_hex(),
    )
}

/// Generates modern CSS custom-property rules (`:root { --* }` / `var(--*)`)
/// for GTK 4.16+ / Libadwaita 1.6+, avoiding `@define-color` deprecation warnings
/// while theming the entire Libadwaita window live from Omarchy's `colors.toml`.
pub fn generate_gtk_css_modern(palette: &OmarchyPalette) -> String {
    let t: SemanticTokens = palette.semantic();
    let gt = readable_grade_colors(palette, &t);
    let border = t.border_color.to_rgba(0.14);
    let border_strong = t.border_color.to_rgba(0.24);
    let accent_soft = t.accent.to_rgba(0.16);
    let hover_soft = t.text_primary.to_rgba(0.06);
    let brilliant_bg = t.grades.brilliant.to_rgba(0.16);
    let great_bg = t.grades.great.to_rgba(0.16);
    let best_bg = t.grades.best.to_rgba(0.16);
    let excellent_bg = t.grades.excellent.to_rgba(0.16);
    let good_bg = t.grades.good.to_rgba(0.14);
    let inaccuracy_bg = t.grades.inaccuracy.to_rgba(0.16);
    let mistake_bg = t.grades.mistake.to_rgba(0.16);
    let blunder_bg = t.grades.blunder.to_rgba(0.18);
    let header_bg = if palette.is_light {
        t.surface_base.mix(t.text_primary, 0.03)
    } else {
        t.surface_base.mix(Rgb::new(0x00, 0x00, 0x00), 0.16)
    };
    let sel_fg = palette.selection_foreground.ensure_contrast(
        palette.selection_background,
        if palette.is_light {
            Rgb::new(0x10, 0x11, 0x16)
        } else {
            Rgb::new(0xf7, 0xf8, 0xfb)
        },
        4.5,
    );

    format!(
        r#"/* Generated dynamically by chess-theme from Omarchy colors.toml */
:root {{
  --window-bg-color: {bg};
  --window-fg-color: {fg};
  --view-bg-color: {s1};
  --view-fg-color: {fg};
  --headerbar-bg-color: {header_bg};
  --headerbar-fg-color: {fg};
  --headerbar-border-color: {border_strong};
  --headerbar-backdrop-color: {bg};
  --card-bg-color: {s2};
  --card-fg-color: {fg};
  --dialog-bg-color: {s1};
  --dialog-fg-color: {fg};
  --popover-bg-color: {s2};
  --popover-fg-color: {fg};
  --sidebar-bg-color: {s1};
  --sidebar-fg-color: {fg};
  --sidebar-backdrop-color: {bg};
  --secondary-sidebar-bg-color: {s1};
  --secondary-sidebar-fg-color: {fg};
  --toast-bg-color: {s3};
  --toast-fg-color: {fg};
  --accent-bg-color: {accent};
  --accent-fg-color: {accent_fg};
  --accent-color: {accent_text};
  --chess-bg: {bg};
  --chess-fg: {fg};
  --chess-muted: {muted};
  --chess-border: {border};
  --chess-border-strong: {border_strong};
  --chess-surface-1: {s1};
  --chess-surface-2: {s2};
  --chess-surface-3: {s3};
  --chess-hover: {hover_soft};
  --chess-accent: {accent};
  --chess-accent-fg: {accent_fg};
  --chess-accent-text: {accent_text};
  --chess-accent-soft: {accent_soft};
  --chess-selection-bg: {sel_bg};
  --chess-selection-fg: {sel_fg};
  --chess-grade-brilliant: {gt_brilliant};
  --chess-grade-great: {gt_great};
  --chess-grade-best: {gt_best};
  --chess-grade-excellent: {gt_excellent};
  --chess-grade-good: {gt_good};
  --chess-grade-inaccuracy: {gt_inaccuracy};
  --chess-grade-mistake: {gt_mistake};
  --chess-grade-blunder: {gt_blunder};
}}

.tabular-nums {{
  font-variant-numeric: tabular-nums;
}}

.chess-header {{
  background-color: {header_bg};
  color: var(--chess-fg);
  min-height: 44px;
  border-bottom: 1px solid var(--chess-border);
}}

.chess-surface {{
  background-color: var(--chess-surface-1);
  border: 1px solid var(--chess-border);
  border-radius: 10px;
}}

.chess-card {{
  background-color: var(--chess-surface-2);
  border: 1px solid var(--chess-border);
  border-radius: 10px;
  padding: 12px 14px;
}}

.chess-kpi-value {{
  font-size: 1.45em;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
}}

.chess-kpi-label {{
  color: var(--chess-muted);
  font-size: 0.85em;
}}

.chess-pill {{
  background-color: var(--chess-surface-3);
  border: 1px solid var(--chess-border);
  border-radius: 999px;
  padding: 2px 10px;
  font-size: 0.85em;
}}

.chess-pill.active {{
  background-color: var(--chess-accent-soft);
  border-color: var(--chess-accent);
  color: var(--chess-accent-text);
}}

.chess-banner {{
  background-color: var(--chess-surface-2);
  border-bottom: 1px solid var(--chess-border-strong);
  padding: 6px 12px;
}}

.move-current {{
  background-color: var(--chess-selection-bg);
  color: var(--chess-selection-fg);
  border-radius: 6px;
  font-weight: 600;
}}

.grade-brilliant {{
  color: var(--chess-grade-brilliant);
  background-color: {brilliant_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-great {{
  color: var(--chess-grade-great);
  background-color: {great_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-best {{
  color: var(--chess-grade-best);
  background-color: {best_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-excellent {{
  color: var(--chess-grade-excellent);
  background-color: {excellent_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-good {{
  color: var(--chess-grade-good);
  background-color: {good_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-inaccuracy {{
  color: var(--chess-grade-inaccuracy);
  background-color: {inaccuracy_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-mistake {{
  color: var(--chess-grade-mistake);
  background-color: {mistake_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}

.grade-blunder {{
  color: var(--chess-grade-blunder);
  background-color: {blunder_bg};
  border-radius: 6px;
  padding: 1px 6px;
  font-weight: 600;
}}
"#,
        bg = t.surface_base.to_hex(),
        header_bg = header_bg.to_hex(),
        fg = t.text_primary.to_hex(),
        muted = t.text_muted.to_hex(),
        s1 = t.surface_raised.to_hex(),
        s2 = t.surface_card.to_hex(),
        s3 = t.surface_overlay.to_hex(),
        accent = t.accent.to_hex(),
        accent_fg = t.accent_fg.to_hex(),
        accent_text = gt.accent_text.to_hex(),
        sel_bg = palette.selection_background.to_hex(),
        sel_fg = sel_fg.to_hex(),
        gt_brilliant = gt.brilliant.to_hex(),
        gt_great = gt.great.to_hex(),
        gt_best = gt.best.to_hex(),
        gt_excellent = gt.excellent.to_hex(),
        gt_good = gt.good.to_hex(),
        gt_inaccuracy = gt.inaccuracy.to_hex(),
        gt_mistake = gt.mistake.to_hex(),
        gt_blunder = gt.blunder.to_hex(),
    )
}
