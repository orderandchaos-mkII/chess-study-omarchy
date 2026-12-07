//! Applies the active Omarchy `colors.toml` palette to GTK 4 CSS and
//! `AdwStyleManager`, and keeps it updated live on theme switches.

use chess_state::ThemeMode;
use chess_theme::{OmarchyPalette, ThemeWatcher};
use gtk4::{self as gtk, gdk};
use libadwaita as adw;
use std::time::Duration;

pub struct ThemeController {
    provider: gtk::CssProvider,
    watcher: Option<ThemeWatcher>,
    mode: ThemeMode,
    omarchy_palette: OmarchyPalette,
    active_palette: OmarchyPalette,
}

impl ThemeController {
    pub fn install(mode: ThemeMode) -> Self {
        let provider = gtk::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let omarchy_palette = chess_theme::load_active_theme();
        let watcher = ThemeWatcher::spawn_default(Duration::from_millis(250)).ok();
        let active_palette = resolve_palette(mode, &omarchy_palette);
        apply_to_gtk(&provider, &active_palette);
        Self {
            provider,
            watcher,
            mode,
            omarchy_palette,
            active_palette,
        }
    }

    pub fn palette(&self) -> &OmarchyPalette {
        &self.active_palette
    }

    pub fn set_mode(&mut self, mode: ThemeMode) -> bool {
        if self.mode == mode {
            return false;
        }
        self.mode = mode;
        let next = resolve_palette(mode, &self.omarchy_palette);
        let changed = next != self.active_palette;
        self.active_palette = next;
        apply_to_gtk(&self.provider, &self.active_palette);
        changed
    }

    /// Polls the live `ThemeWatcher` (file edits, symlink swaps, `SIGUSR1`).
    /// Returns `true` when the displayed palette changed and custom widgets
    /// (board, eval bar, charts) should redraw.
    pub fn poll_update(&mut self) -> bool {
        let Some(ref watcher) = self.watcher else {
            return false;
        };
        let Some(updated) = watcher.try_recv() else {
            return false;
        };
        self.omarchy_palette = updated;
        if self.mode != ThemeMode::FollowOmarchy {
            return false;
        }
        if self.omarchy_palette != self.active_palette {
            self.active_palette = self.omarchy_palette.clone();
            apply_to_gtk(&self.provider, &self.active_palette);
            return true;
        }
        false
    }
}

fn resolve_palette(mode: ThemeMode, omarchy: &OmarchyPalette) -> OmarchyPalette {
    match mode {
        ThemeMode::FollowOmarchy => omarchy.clone(),
        ThemeMode::FallbackDark => OmarchyPalette::fallback_dark(),
        ThemeMode::FallbackLight => OmarchyPalette::fallback_light(),
    }
}

fn apply_to_gtk(provider: &gtk::CssProvider, palette: &OmarchyPalette) {
    let style = adw::StyleManager::default();
    style.set_color_scheme(if palette.is_light {
        adw::ColorScheme::ForceLight
    } else {
        adw::ColorScheme::ForceDark
    });
    let modern =
        gtk::major_version() > 4 || (gtk::major_version() == 4 && gtk::minor_version() >= 16);
    let mut css = if modern {
        palette.gtk_css_modern()
    } else {
        palette.gtk_css()
    };
    let (accent_ref, muted_ref, s2_ref, s3_ref, border_ref, accent_soft_ref) = if modern {
        (
            "var(--chess-accent-text)",
            "var(--chess-muted)",
            "var(--chess-surface-2)",
            "var(--chess-surface-3)",
            "var(--chess-border)",
            "var(--chess-accent-soft)",
        )
    } else {
        (
            "@chess_accent_text",
            "@chess_muted",
            "@chess_surface_2",
            "@chess_surface_3",
            "alpha(@chess_fg, 0.14)",
            "alpha(@chess_accent, 0.16)",
        )
    };
    css.push_str(&format!(
        r#"
.chess-engine-pill {{
  border-radius: 999px;
  padding: 2px 10px;
  font-size: 0.82em;
  font-weight: 600;
  background-color: {s2_ref};
  border: 1px solid {border_ref};
}}
.chess-engine-pill.searching {{
  color: {accent_ref};
  background-color: {accent_soft_ref};
}}
.chess-engine-pill.unset {{
  color: {muted_ref};
}}
.chess-move-btn {{
  padding: 3px 8px;
  min-height: 26px;
  min-width: 0;
  border-radius: 6px;
  font-variant-numeric: tabular-nums;
}}
.chess-move-btn.variation {{
  padding: 1px 5px;
  min-height: 22px;
  font-size: 0.92em;
}}
.chess-var-row {{
  color: {muted_ref};
  border-left: 2px solid {border_ref};
  padding-left: 6px;
}}
.chess-back-pill {{
  padding: 2px 10px;
  border-radius: 999px;
  font-size: 0.85em;
}}
.chess-key-moment {{
  background-color: {s2_ref};
  border: 1px solid {border_ref};
  border-radius: 8px;
  padding: 8px 10px;
}}
.chess-key-moment:hover {{
  background-color: {s3_ref};
}}
.chess-wdl-label {{
  font-size: 0.82em;
  font-variant-numeric: tabular-nums;
  color: {muted_ref};
}}
.chess-tab-strip {{
  padding: 2px;
}}
.chess-tab-strip button {{
  min-height: 32px;
  padding: 2px 10px;
  font-size: 0.90em;
  font-weight: 500;
}}
.chess-tab-strip button:checked {{
  background-color: {accent_soft_ref};
  color: {accent_ref};
  font-weight: 600;
}}
.chess-brand {{
  font-size: 0.92em;
  font-weight: 700;
  letter-spacing: -0.01em;
}}
.chess-side-dot {{
  min-width: 11px;
  min-height: 11px;
  border-radius: 999px;
  border: 1px solid {border_ref};
}}
.chess-side-dot.white {{
  background-color: #f0eee9;
  border-color: rgba(20, 20, 24, 0.42);
}}
.chess-side-dot.black {{
  background-color: #1c1d22;
  border-color: rgba(240, 240, 245, 0.36);
}}
.chess-side-dot.turn {{
  outline: 2px solid {accent_ref};
  outline-offset: 1px;
}}
.chess-player-bar {{
  padding: 2px 0;
}}
.chess-promo-btn {{
  padding: 4px;
  min-width: 48px;
  min-height: 48px;
  border-radius: 8px;
}}
.chess-kbd {{
  background-color: {s3_ref};
  border: 1px solid {border_ref};
  border-radius: 6px;
  padding: 1px 7px;
  font-size: 0.82em;
  font-family: monospace;
}}
.chess-row-btn {{
  padding: 5px 8px;
  border-radius: 7px;
  min-height: 30px;
}}
.chess-section-label {{
  color: {muted_ref};
  font-size: 0.78em;
  font-weight: 700;
  letter-spacing: 0.04em;
}}
.chess-kpi-card {{
  background-color: {s2_ref};
  border: 1px solid {border_ref};
  border-radius: 10px;
  padding: 12px 14px;
}}
.chess-kpi-value {{
  font-size: 1.65em;
  font-weight: 700;
  letter-spacing: -0.02em;
  font-variant-numeric: tabular-nums;
}}
.chess-chip {{
  background-color: {accent_soft_ref};
  color: {accent_ref};
  border: 1px solid {border_ref};
  border-radius: 999px;
  padding: 1px 9px;
  min-height: 24px;
  font-size: 0.80em;
  font-weight: 600;
}}
.chess-games-row {{
  border-radius: 8px;
  padding: 4px 6px;
}}
.chess-games-row:hover {{
  background-color: {s2_ref};
}}
.chess-stat-card {{
  background-color: {s2_ref};
  border: 1px solid {border_ref};
  border-radius: 10px;
  padding: 12px 14px;
}}
.chess-example-pill {{
  background-color: {s3_ref};
  border: 1px solid {border_ref};
  border-radius: 7px;
  padding: 3px 9px;
  min-height: 26px;
  font-size: 0.82em;
}}
.chess-example-pill:hover {{
  background-color: {accent_soft_ref};
  color: {accent_ref};
}}
"#
    ));
    provider.load_from_string(&css);
}
