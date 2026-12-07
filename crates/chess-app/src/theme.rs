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
    let mut css = palette.gtk_css();
    css.push_str(
        r#"
.chess-engine-pill {
  border-radius: 999px;
  padding: 2px 10px;
  font-size: 0.82em;
  font-weight: 600;
}
.chess-engine-pill.searching {
  color: @chess_accent;
}
.chess-engine-pill.unset {
  color: @chess_muted;
}
.chess-move-btn {
  padding: 2px 6px;
  min-height: 24px;
  min-width: 0;
  font-variant-numeric: tabular-nums;
}
.chess-var-row {
  color: @chess_muted;
  font-size: 0.9em;
}
.chess-back-pill {
  padding: 2px 10px;
  border-radius: 999px;
  font-size: 0.85em;
}
.chess-key-moment {
  background-color: @chess_surface_2;
  border-radius: 8px;
  padding: 8px 10px;
}
.chess-wdl-label {
  font-size: 0.82em;
  font-variant-numeric: tabular-nums;
}
"#,
    );
    provider.load_from_string(&css);
}
