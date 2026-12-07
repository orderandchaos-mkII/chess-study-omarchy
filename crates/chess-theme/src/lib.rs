//! Omarchy live theme integration for Chess Study.
//!
//! Resolves `~/.config/omarchy/current/theme/colors.toml` (with `$OMARCHY_THEME_DIR`
//! override and `~/.local/state/omarchy/current/theme` fallback), detects sibling
//! `light.mode`, parses both flat and nested `[colors]` TOML formats, derives
//! calm semantic surfaces / move-grade colors / flat Omarchy board tones, emits
//! a GTK 4 CSS overlay string, and watches for symlink swaps or `SIGUSR1`.

pub mod css;
pub mod watch;

pub use css::{generate_gtk_css, generate_gtk_css_modern};
pub use watch::ThemeWatcher;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use toml::{Table, Value};

/// 8-bit sRGB color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parses `#rrggbb`, `#rgb`, `0xrrggbb`, or bare `rrggbb` hex strings.
    pub fn parse_hex(input: &str) -> Result<Self, String> {
        let s = input.trim();
        let hex = s
            .strip_prefix('#')
            .or_else(|| s.strip_prefix("0x"))
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s);
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("invalid hex color '{input}'"));
        }
        match hex.len() {
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16)
                    .map_err(|_| format!("invalid hex color '{input}'"))?;
                let g = u8::from_str_radix(&hex[2..4], 16)
                    .map_err(|_| format!("invalid hex color '{input}'"))?;
                let b = u8::from_str_radix(&hex[4..6], 16)
                    .map_err(|_| format!("invalid hex color '{input}'"))?;
                Ok(Self { r, g, b })
            }
            3 => {
                let expand = |i: usize| -> Result<u8, String> {
                    let nibble = u8::from_str_radix(&hex[i..=i], 16)
                        .map_err(|_| format!("invalid hex color '{input}'"))?;
                    Ok((nibble << 4) | nibble)
                };
                Ok(Self {
                    r: expand(0)?,
                    g: expand(1)?,
                    b: expand(2)?,
                })
            }
            _ => Err(format!("invalid hex color '{input}'")),
        }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    pub fn to_rgba(self, alpha: f32) -> String {
        let a = if alpha.is_finite() {
            alpha.clamp(0.0, 1.0)
        } else {
            1.0
        };
        format!("rgba({}, {}, {}, {:.3})", self.r, self.g, self.b, a)
    }

    pub fn to_floats(self) -> (f64, f64, f64) {
        (
            f64::from(self.r) / 255.0,
            f64::from(self.g) / 255.0,
            f64::from(self.b) / 255.0,
        )
    }

    /// Relative WCAG 2.1 luminance in `0.0..=1.0`.
    pub fn luminance(self) -> f64 {
        fn channel(v: u8) -> f64 {
            let s = f64::from(v) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// WCAG 2.1 contrast ratio in `1.0..=21.0`.
    pub fn contrast_ratio(self, other: Self) -> f64 {
        let l1 = self.luminance();
        let l2 = other.luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Linearly blends `self` toward `other` by `t` (`0.0` = `self`, `1.0` = `other`).
    pub fn mix(self, other: Self, t: f32) -> Self {
        let k = f64::from(t.clamp(0.0, 1.0));
        let blend = |a: u8, b: u8| -> u8 {
            ((f64::from(a) * (1.0 - k)) + (f64::from(b) * k))
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Self {
            r: blend(self.r, other.r),
            g: blend(self.g, other.g),
            b: blend(self.b, other.b),
        }
    }

    /// Composites `self` over `backdrop` at `alpha` (`0.0..=1.0`).
    pub fn over(self, backdrop: Self, alpha: f32) -> Self {
        backdrop.mix(self, alpha)
    }

    /// Gently nudges `self` toward `target` until WCAG contrast against `backdrop`
    /// reaches at least `min_ratio` (or stops after 16 steps).
    pub fn ensure_contrast(self, backdrop: Self, target: Self, min_ratio: f64) -> Self {
        let mut color = self;
        for _ in 0..16 {
            if color.contrast_ratio(backdrop) >= min_ratio {
                break;
            }
            color = color.mix(target, 0.14);
        }
        color
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeSource {
    EnvOverride(PathBuf),
    OmarchyConfig(PathBuf),
    OmarchyState(PathBuf),
    CustomPath(PathBuf),
    FallbackDark,
    FallbackLight,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmarchyPalette {
    pub background: Rgb,
    pub foreground: Rgb,
    pub accent: Rgb,
    pub cursor: Rgb,
    pub selection_background: Rgb,
    pub selection_foreground: Rgb,
    pub ansi: [Rgb; 16],
    pub is_light: bool,
    pub source: ThemeSource,
}

impl OmarchyPalette {
    pub fn black(&self) -> Rgb {
        self.ansi[0]
    }
    pub fn red(&self) -> Rgb {
        self.ansi[1]
    }
    pub fn green(&self) -> Rgb {
        self.ansi[2]
    }
    pub fn yellow(&self) -> Rgb {
        self.ansi[3]
    }
    pub fn blue(&self) -> Rgb {
        self.ansi[4]
    }
    pub fn magenta(&self) -> Rgb {
        self.ansi[5]
    }
    pub fn cyan(&self) -> Rgb {
        self.ansi[6]
    }
    pub fn white(&self) -> Rgb {
        self.ansi[7]
    }
    pub fn bright_black(&self) -> Rgb {
        self.ansi[8]
    }
    pub fn bright_red(&self) -> Rgb {
        self.ansi[9]
    }
    pub fn bright_green(&self) -> Rgb {
        self.ansi[10]
    }
    pub fn bright_yellow(&self) -> Rgb {
        self.ansi[11]
    }
    pub fn bright_blue(&self) -> Rgb {
        self.ansi[12]
    }
    pub fn bright_magenta(&self) -> Rgb {
        self.ansi[13]
    }
    pub fn bright_cyan(&self) -> Rgb {
        self.ansi[14]
    }
    pub fn bright_white(&self) -> Rgb {
        self.ansi[15]
    }

    /// Warm dark fallback used outside Omarchy or when no `colors.toml` is found.
    pub fn fallback_dark() -> Self {
        Self {
            background: Rgb::new(0x1a, 0x1b, 0x26),
            foreground: Rgb::new(0xc0, 0xca, 0xf5),
            accent: Rgb::new(0x7a, 0xa2, 0xf7),
            cursor: Rgb::new(0xc0, 0xca, 0xf5),
            selection_background: Rgb::new(0x33, 0x46, 0x7c),
            selection_foreground: Rgb::new(0xc0, 0xca, 0xf5),
            ansi: [
                Rgb::new(0x15, 0x16, 0x1e),
                Rgb::new(0xf7, 0x76, 0x8e),
                Rgb::new(0x9e, 0xce, 0x6a),
                Rgb::new(0xe0, 0xaf, 0x68),
                Rgb::new(0x7a, 0xa2, 0xf7),
                Rgb::new(0xbb, 0x9a, 0xf7),
                Rgb::new(0x7d, 0xcf, 0xff),
                Rgb::new(0xa9, 0xb1, 0xd6),
                Rgb::new(0x41, 0x48, 0x68),
                Rgb::new(0xf7, 0x76, 0x8e),
                Rgb::new(0x9e, 0xce, 0x6a),
                Rgb::new(0xe0, 0xaf, 0x68),
                Rgb::new(0x7a, 0xa2, 0xf7),
                Rgb::new(0xbb, 0x9a, 0xf7),
                Rgb::new(0x7d, 0xcf, 0xff),
                Rgb::new(0xc0, 0xca, 0xf5),
            ],
            is_light: false,
            source: ThemeSource::FallbackDark,
        }
    }

    /// Calm light fallback when running outside Omarchy with light preference.
    pub fn fallback_light() -> Self {
        Self {
            background: Rgb::new(0xef, 0xf1, 0xf5),
            foreground: Rgb::new(0x4c, 0x4f, 0x69),
            accent: Rgb::new(0x1e, 0x66, 0xf5),
            cursor: Rgb::new(0x4c, 0x4f, 0x69),
            selection_background: Rgb::new(0xcc, 0xd0, 0xda),
            selection_foreground: Rgb::new(0x4c, 0x4f, 0x69),
            ansi: [
                Rgb::new(0x5c, 0x5f, 0x77),
                Rgb::new(0xd2, 0x0f, 0x39),
                Rgb::new(0x40, 0xa0, 0x2b),
                Rgb::new(0xdf, 0x8e, 0x1d),
                Rgb::new(0x1e, 0x66, 0xf5),
                Rgb::new(0x88, 0x39, 0xef),
                Rgb::new(0x17, 0x92, 0x99),
                Rgb::new(0xac, 0xb0, 0xbe),
                Rgb::new(0x6c, 0x6f, 0x85),
                Rgb::new(0xd2, 0x0f, 0x39),
                Rgb::new(0x40, 0xa0, 0x2b),
                Rgb::new(0xdf, 0x8e, 0x1d),
                Rgb::new(0x1e, 0x66, 0xf5),
                Rgb::new(0x88, 0x39, 0xef),
                Rgb::new(0x17, 0x92, 0x99),
                Rgb::new(0xbc, 0xc0, 0xcc),
            ],
            is_light: true,
            source: ThemeSource::FallbackLight,
        }
    }

    pub fn semantic(&self) -> SemanticTokens {
        SemanticTokens::from_palette(self)
    }

    pub fn gtk_css(&self) -> String {
        css::generate_gtk_css(self)
    }

    /// Generates modern CSS custom-property styling (`:root { --* }` / `var(--*)`)
    /// for GTK 4.16+ / Libadwaita 1.6+ without deprecated `@define-color` rules.
    pub fn gtk_css_modern(&self) -> String {
        css::generate_gtk_css_modern(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GradeColors {
    pub brilliant: Rgb,
    pub great: Rgb,
    pub best: Rgb,
    pub excellent: Rgb,
    pub good: Rgb,
    pub inaccuracy: Rgb,
    pub mistake: Rgb,
    pub blunder: Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardColors {
    pub light_square: Rgb,
    pub dark_square: Rgb,
    pub coord_on_light: Rgb,
    pub coord_on_dark: Rgb,
    pub last_move: Rgb,
    pub selected: Rgb,
    pub check: Rgb,
    pub arrow_primary: Rgb,
    pub arrow_secondary: Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalBarColors {
    pub white_fill: Rgb,
    pub black_fill: Rgb,
    pub white_text: Rgb,
    pub black_text: Rgb,
    pub midline: Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoardPreset {
    Omarchy,
    Oak,
    Walnut,
    Table,
    Olive,
    Slate,
    Parchment,
}

impl BoardPreset {
    pub fn colors(self, palette: &OmarchyPalette) -> BoardColors {
        let base = derive_omarchy_board(palette);
        let (light, dark) = match self {
            Self::Omarchy => return base,
            Self::Oak => (Rgb::new(0xe6, 0xd3, 0xb3), Rgb::new(0xb5, 0x87, 0x5c)),
            Self::Walnut => (Rgb::new(0xd9, 0xc6, 0xae), Rgb::new(0x7c, 0x57, 0x3c)),
            Self::Table => (Rgb::new(0xdf, 0xd1, 0xbc), Rgb::new(0x96, 0x6f, 0x4e)),
            Self::Olive => (Rgb::new(0xeb, 0xec, 0xd0), Rgb::new(0x77, 0x95, 0x56)),
            Self::Slate => (Rgb::new(0xde, 0xe3, 0xe6), Rgb::new(0x8c, 0xa2, 0xad)),
            Self::Parchment => (Rgb::new(0xf2, 0xe8, 0xd5), Rgb::new(0xc2, 0xad, 0x8d)),
        };
        BoardColors {
            light_square: light,
            dark_square: dark,
            coord_on_light: dark.mix(Rgb::new(0x18, 0x18, 0x18), 0.35),
            coord_on_dark: light.mix(Rgb::new(0xf8, 0xf8, 0xf8), 0.25),
            ..base
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticTokens {
    pub surface_base: Rgb,
    pub surface_raised: Rgb,
    pub surface_card: Rgb,
    pub surface_overlay: Rgb,
    pub border_color: Rgb,
    pub text_primary: Rgb,
    pub text_muted: Rgb,
    pub accent: Rgb,
    pub accent_fg: Rgb,
    pub grades: GradeColors,
    pub board: BoardColors,
    pub eval_bar: EvalBarColors,
}

impl SemanticTokens {
    pub fn from_palette(p: &OmarchyPalette) -> Self {
        let surface_base = p.background;
        let surface_raised = p.background.mix(p.foreground, 0.04);
        let surface_card = p.background.mix(p.foreground, 0.08);
        let surface_overlay = p.background.mix(p.foreground, 0.14);
        let text_primary = p.foreground;
        let dark_ink = Rgb::new(0x11, 0x12, 0x17);
        let light_ink = Rgb::new(0xf8, 0xf9, 0xfc);
        let ink_target = if p.is_light { dark_ink } else { light_ink };
        let text_muted = p
            .foreground
            .mix(p.background, 0.34)
            .ensure_contrast(surface_card, p.foreground, 4.5)
            .ensure_contrast(surface_card, ink_target, 4.5);
        let accent_fg = if p.accent.contrast_ratio(dark_ink) >= p.accent.contrast_ratio(light_ink) {
            dark_ink
        } else {
            light_ink
        };
        let grades = GradeColors {
            brilliant: p.cyan(),
            great: p.blue(),
            best: p.green(),
            excellent: p.green().mix(p.cyan(), 0.25),
            good: p.green().mix(p.foreground, 0.35),
            inaccuracy: p.yellow(),
            mistake: p.yellow().mix(p.red(), 0.48),
            blunder: p.red(),
        };
        let board = derive_omarchy_board(p);
        let eval_white = if p.is_light {
            Rgb::new(0xf7, 0xf7, 0xf7).mix(p.background, 0.12)
        } else {
            Rgb::new(0xec, 0xee, 0xf2).mix(p.foreground, 0.2)
        };
        let eval_black = if p.is_light {
            Rgb::new(0x28, 0x2b, 0x33).mix(p.foreground, 0.2)
        } else {
            p.background.mix(Rgb::new(0x0c, 0x0d, 0x12), 0.35)
        };
        let eval_bar = EvalBarColors {
            white_fill: eval_white,
            black_fill: eval_black,
            white_text: eval_white.mix(Rgb::new(0xff, 0xff, 0xff), 0.4),
            black_text: eval_black.mix(Rgb::new(0x00, 0x00, 0x00), 0.3),
            midline: p.foreground.mix(p.background, 0.5),
        };
        Self {
            surface_base,
            surface_raised,
            surface_card,
            surface_overlay,
            border_color: p.foreground,
            text_primary,
            text_muted,
            accent: p.accent,
            accent_fg,
            grades,
            board,
            eval_bar,
        }
    }
}

/// Derives a calm, flat chessboard preset from the active Omarchy palette with
/// light/dark square contrast kept in a comfortable calculation range (`~1.8..=3.2`).
fn derive_omarchy_board(p: &OmarchyPalette) -> BoardColors {
    let (mut light, mut dark) = if p.is_light {
        let l = p.background.mix(Rgb::new(0xff, 0xff, 0xff), 0.35);
        let d = p.background.mix(p.accent, 0.24).mix(p.foreground, 0.22);
        (l, d)
    } else {
        let l = p.background.mix(p.foreground, 0.62).mix(p.accent, 0.08);
        let d = p.background.mix(p.accent, 0.26).mix(p.foreground, 0.14);
        (l, d)
    };

    // Gently nudge separation toward a comfortable band for long calculation.
    for _ in 0..8 {
        let ratio = light.contrast_ratio(dark);
        if ratio < 1.8 {
            light = light.mix(Rgb::new(0xf2, 0xf2, 0xf2), 0.12);
            dark = dark.mix(Rgb::new(0x16, 0x16, 0x1a), 0.12);
        } else if ratio > 3.2 {
            let mid = light.mix(dark, 0.5);
            light = light.mix(mid, 0.14);
            dark = dark.mix(mid, 0.14);
        } else {
            break;
        }
    }

    let dark_coord_ink = Rgb::new(0x14, 0x14, 0x18);
    let light_coord_ink = Rgb::new(0xf6, 0xf6, 0xfa);
    let pick_coord = |square: Rgb, counterpart: Rgb| {
        let target_ink =
            if dark_coord_ink.contrast_ratio(square) >= light_coord_ink.contrast_ratio(square) {
                dark_coord_ink
            } else {
                light_coord_ink
            };
        counterpart
            .mix(target_ink, 0.35)
            .ensure_contrast(square, target_ink, 3.6)
    };
    BoardColors {
        light_square: light,
        dark_square: dark,
        coord_on_light: pick_coord(light, dark),
        coord_on_dark: pick_coord(dark, light),
        last_move: p.yellow(),
        selected: p.accent,
        check: p.red(),
        arrow_primary: p.accent,
        arrow_secondary: p.green(),
    }
}

fn find_color(tables: &[&Table], keys: &[&str]) -> Result<Option<Rgb>, String> {
    for table in tables {
        for key in keys {
            if let Some(val) = table.get(*key) {
                if val.is_table() {
                    continue;
                }
                let raw = val
                    .as_str()
                    .ok_or_else(|| format!("color key '{key}' must be a hex string"))?;
                return Ok(Some(Rgb::parse_hex(raw)?));
            }
        }
    }
    Ok(None)
}

/// Like `find_color`, but resolves Alacritty symbolic strings (`CellForeground` /
/// `CellBackground`) and skips non-hex optional values instead of discarding the
/// entire theme file.
fn find_optional_color(
    tables: &[&Table],
    keys: &[&str],
    foreground: Rgb,
    background: Rgb,
) -> Option<Rgb> {
    for table in tables {
        for key in keys {
            if let Some(raw) = table.get(*key).and_then(Value::as_str) {
                let trimmed = raw.trim();
                if trimmed.eq_ignore_ascii_case("CellForeground") {
                    return Some(foreground);
                }
                if trimmed.eq_ignore_ascii_case("CellBackground") {
                    return Some(background);
                }
                if let Ok(rgb) = Rgb::parse_hex(trimmed) {
                    return Some(rgb);
                }
            }
        }
    }
    None
}

fn find_mode_hint(tables: &[&Table]) -> Option<bool> {
    for table in tables {
        for key in ["mode", "theme_type"] {
            if let Some(raw) = table.get(key).and_then(Value::as_str) {
                match raw.trim().to_ascii_lowercase().as_str() {
                    "light" => return Some(true),
                    "dark" => return Some(false),
                    _ => {}
                }
            }
        }
    }
    None
}

const ANSI_NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

/// Parses an Omarchy `colors.toml` document supporting both flat top-level keys
/// and nested `[colors]` / `[colors.primary]` / `[colors.normal]` / `[colors.bright]`
/// tables. `light_hint` should be `Some(true)` when a sibling `light.mode` file exists.
pub fn parse_colors_toml(src: &str, light_hint: Option<bool>) -> Result<OmarchyPalette, String> {
    let root: Table =
        toml::from_str(src).map_err(|e| format!("failed to parse colors.toml: {e}"))?;
    let colors_tbl = root.get("colors").and_then(Value::as_table);
    let primary_tbl = colors_tbl
        .and_then(|c| c.get("primary"))
        .and_then(Value::as_table)
        .or_else(|| root.get("primary").and_then(Value::as_table));
    let normal_tbl = colors_tbl
        .and_then(|c| c.get("normal"))
        .and_then(Value::as_table)
        .or_else(|| root.get("normal").and_then(Value::as_table));
    let bright_tbl = colors_tbl
        .and_then(|c| c.get("bright"))
        .and_then(Value::as_table)
        .or_else(|| root.get("bright").and_then(Value::as_table));
    let cursor_tbl = colors_tbl
        .and_then(|c| c.get("cursor"))
        .and_then(Value::as_table)
        .or_else(|| root.get("cursor").and_then(Value::as_table));
    let selection_tbl = colors_tbl
        .and_then(|c| c.get("selection"))
        .and_then(Value::as_table)
        .or_else(|| root.get("selection").and_then(Value::as_table));

    let mut base_tables: Vec<&Table> = vec![&root];
    if let Some(t) = colors_tbl {
        base_tables.push(t);
    }
    if let Some(t) = primary_tbl {
        base_tables.push(t);
    }

    let bg = find_color(&base_tables, &["background", "bg"])?;
    let fg = find_color(&base_tables, &["foreground", "fg"])?;
    let is_light = light_hint
        .or_else(|| find_mode_hint(&base_tables))
        .unwrap_or_else(|| bg.map(|c| c.luminance() > 0.36).unwrap_or(false));
    let defaults = if is_light {
        OmarchyPalette::fallback_light()
    } else {
        OmarchyPalette::fallback_dark()
    };

    let background = bg.unwrap_or(defaults.background);
    let foreground = fg.unwrap_or(defaults.foreground);
    let dark_bg = find_optional_color(
        &base_tables,
        &["dark_background", "darker_background"],
        foreground,
        background,
    );
    let bright_fg = find_optional_color(
        &base_tables,
        &["bright_foreground", "light_foreground"],
        foreground,
        background,
    );
    let muted = find_optional_color(
        &base_tables,
        &["muted", "dark_foreground"],
        foreground,
        background,
    );

    let mut ansi = defaults.ansi;
    for i in 0..8 {
        let color_key = format!("color{i}");
        let name = ANSI_NAMES[i];
        let mut normal_tables: Vec<&Table> = vec![&root];
        if let Some(t) = colors_tbl {
            normal_tables.push(t);
        }
        if let Some(t) = normal_tbl {
            normal_tables.push(t);
        }
        let parsed = if i == 5 {
            find_color(&normal_tables, &[color_key.as_str(), name, "purple"])?
        } else {
            find_color(&normal_tables, &[color_key.as_str(), name])?
        };
        if let Some(c) = parsed {
            ansi[i] = c;
        } else if i == 0 {
            ansi[0] = dark_bg.unwrap_or(background);
        } else if i == 7 {
            ansi[7] = foreground;
        }
    }
    for i in 0..8 {
        let color_key = format!("color{}", i + 8);
        let bright_key = format!("bright_{}", ANSI_NAMES[i]);
        let name = ANSI_NAMES[i];
        let mut tables_with_prefix: Vec<&Table> = vec![&root];
        if let Some(t) = colors_tbl {
            tables_with_prefix.push(t);
        }
        let direct = if i == 5 {
            find_color(
                &tables_with_prefix,
                &[color_key.as_str(), bright_key.as_str(), "bright_purple"],
            )?
        } else {
            find_color(
                &tables_with_prefix,
                &[color_key.as_str(), bright_key.as_str()],
            )?
        };
        let parsed = match direct {
            Some(c) => Some(c),
            None => match bright_tbl {
                Some(bt) if i == 5 => find_color(
                    &[bt],
                    &[name, "purple", color_key.as_str(), bright_key.as_str()],
                )?,
                Some(bt) => find_color(&[bt], &[name, color_key.as_str(), bright_key.as_str()])?,
                None => None,
            },
        };
        ansi[i + 8] = parsed.unwrap_or_else(|| match i {
            0 => muted.unwrap_or_else(|| ansi[0].mix(foreground, 0.18)),
            7 => bright_fg.unwrap_or_else(|| ansi[7].mix(foreground, 0.18)),
            _ => ansi[i].mix(foreground, 0.18),
        });
    }

    let accent = find_color(&base_tables, &["accent", "primary"])?.unwrap_or(ansi[4]);
    let cursor = find_optional_color(&base_tables, &["cursor"], foreground, background)
        .or_else(|| {
            cursor_tbl
                .and_then(|ct| find_optional_color(&[ct], &["cursor"], foreground, background))
        })
        .or(bright_fg)
        .unwrap_or(foreground);
    let selection_background = find_optional_color(
        &base_tables,
        &["selection_background", "selection_bg", "selection"],
        foreground,
        background,
    )
    .or_else(|| {
        selection_tbl
            .and_then(|st| find_optional_color(&[st], &["background"], foreground, background))
    })
    .unwrap_or_else(|| background.mix(accent, 0.30));
    let selection_foreground = find_optional_color(
        &base_tables,
        &["selection_foreground", "selection_fg"],
        foreground,
        background,
    )
    .or_else(|| {
        selection_tbl.and_then(|st| {
            find_optional_color(&[st], &["text", "foreground"], foreground, background)
        })
    })
    .or(bright_fg)
    .unwrap_or(foreground);

    Ok(OmarchyPalette {
        background,
        foreground,
        accent,
        cursor,
        selection_background,
        selection_foreground,
        ansi,
        is_light,
        source: if is_light {
            ThemeSource::FallbackLight
        } else {
            ThemeSource::FallbackDark
        },
    })
}

/// Loads `colors.toml` from an Omarchy theme directory and inspects sibling `light.mode`.
pub fn load_from_dir(dir: &Path, source: ThemeSource) -> Result<OmarchyPalette, String> {
    let colors_path = dir.join("colors.toml");
    let raw = std::fs::read_to_string(&colors_path)
        .map_err(|e| format!("failed to read {}: {e}", colors_path.display()))?;
    let light_hint = if dir.join("light.mode").exists() {
        Some(true)
    } else {
        None
    };
    let mut palette = parse_colors_toml(&raw, light_hint)?;
    palette.source = source;
    Ok(palette)
}

/// Resolves the candidate Omarchy theme directories in priority order:
/// 1. `$OMARCHY_THEME_DIR`
/// 2. `$XDG_STATE_HOME/omarchy/current/theme` (or `~/.local/state/omarchy/current/theme` — current Omarchy)
/// 3. `$XDG_CONFIG_HOME/omarchy/current/theme` (or `~/.config/omarchy/current/theme` — legacy Omarchy)
pub fn candidate_theme_dirs() -> Vec<(PathBuf, ThemeSource)> {
    let mut dirs_out: Vec<(PathBuf, ThemeSource)> = Vec::new();
    let mut push_unique = |p: PathBuf, source: ThemeSource| {
        if !dirs_out.iter().any(|(d, _)| d == &p) {
            dirs_out.push((p, source));
        }
    };
    if let Some(override_dir) = std::env::var_os("OMARCHY_THEME_DIR") {
        let p = PathBuf::from(override_dir);
        if !p.as_os_str().is_empty() {
            push_unique(p.clone(), ThemeSource::EnvOverride(p.join("colors.toml")));
        }
    }
    if let Some(xdg_state) = std::env::var_os("XDG_STATE_HOME") {
        let base = PathBuf::from(xdg_state);
        if base.is_absolute() {
            let p = base.join("omarchy/current/theme");
            push_unique(p.clone(), ThemeSource::OmarchyState(p.join("colors.toml")));
        }
    }
    if let Some(home) = dirs::home_dir() {
        let p = home.join(".local/state/omarchy/current/theme");
        push_unique(p.clone(), ThemeSource::OmarchyState(p.join("colors.toml")));
    }
    if let Some(cfg) = dirs::config_dir() {
        let p = cfg.join("omarchy/current/theme");
        push_unique(p.clone(), ThemeSource::OmarchyConfig(p.join("colors.toml")));
    }
    if let Some(home) = dirs::home_dir() {
        let p = home.join(".config/omarchy/current/theme");
        push_unique(p.clone(), ThemeSource::OmarchyConfig(p.join("colors.toml")));
    }
    dirs_out
}

/// Loads the active Omarchy palette, falling back cleanly to the built-in dark
/// palette when no readable `colors.toml` is found.
pub fn load_active_theme() -> OmarchyPalette {
    for (dir, source) in candidate_theme_dirs() {
        if dir.join("colors.toml").exists()
            && let Ok(palette) = load_from_dir(&dir, source)
        {
            return palette;
        }
    }
    OmarchyPalette::fallback_dark()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKYO_NIGHT: &str = r##"
accent = "#7aa2f7"
cursor = "#c0caf5"
foreground = "#c0caf5"
background = "#1a1b26"
selection_foreground = "#c0caf5"
selection_background = "#33467c"

color0 = "#15161e"
color1 = "#f7768e"
color2 = "#9ece6a"
color3 = "#e0af68"
color4 = "#7aa2f7"
color5 = "#bb9af7"
color6 = "#7dcfff"
color7 = "#a9b1d6"
color8 = "#414868"
color9 = "#f7768e"
color10 = "#9ece6a"
color11 = "#e0af68"
color12 = "#7aa2f7"
color13 = "#bb9af7"
color14 = "#7dcfff"
color15 = "#c0caf5"
"##;

    const GRUVBOX_DARK: &str = r##"
[colors]
background = "#282828"
foreground = "#ebdbb2"
accent = "#d79921"
black = "#282828"
red = "#cc241d"
green = "#98971a"
yellow = "#d79921"
blue = "#458588"
magenta = "#b16286"
cyan = "#689d6a"
white = "#a89984"
bright_red = "#fb4934"
"##;

    const CATPPUCCIN_MOCHA_NESTED: &str = r##"
[colors.primary]
background = "#1e1e2e"
foreground = "#cdd6f4"

[colors.normal]
black = "#45475a"
red = "#f38ba8"
green = "#a6e3a1"
yellow = "#f9e2af"
blue = "#89b4fa"
magenta = "#f5c2e7"
cyan = "#94e2d5"
white = "#bac2de"

[colors.cursor]
text = "#1e1e2e"
cursor = "#f5e0dc"

[colors.bright]
black = "#585b70"
blue = "#89b4fa"
"##;

    const CATPPUCCIN_LATTE: &str = r##"
accent = "#1e66f5"
foreground = "#4c4f69"
background = "#eff1f5"
color1 = "#d20f39"
color2 = "#40a02b"
color3 = "#df8e1d"
color4 = "#1e66f5"
color6 = "#179299"
"##;

    #[test]
    fn parses_hex_formats_and_rejects_garbage() {
        assert_eq!(
            Rgb::parse_hex("#7aa2f7").unwrap(),
            Rgb::new(0x7a, 0xa2, 0xf7)
        );
        assert_eq!(Rgb::parse_hex("#abc").unwrap(), Rgb::new(0xaa, 0xbb, 0xcc));
        assert_eq!(
            Rgb::parse_hex("0x1a1b26").unwrap(),
            Rgb::new(0x1a, 0x1b, 0x26)
        );
        assert_eq!(
            Rgb::parse_hex("ff0088").unwrap(),
            Rgb::new(0xff, 0x00, 0x88)
        );
        assert!(Rgb::parse_hex("#12345").is_err());
        assert!(Rgb::parse_hex("#zzzzzz").is_err());
    }

    #[test]
    fn parses_flat_tokyo_night_and_derives_comfortable_board_contrast() {
        let p = parse_colors_toml(TOKYO_NIGHT, None).unwrap();
        assert!(!p.is_light);
        assert_eq!(p.background.to_hex(), "#1a1b26");
        assert_eq!(p.accent.to_hex(), "#7aa2f7");
        assert_eq!(p.cyan().to_hex(), "#7dcfff");

        let tokens = p.semantic();
        let ratio = tokens
            .board
            .light_square
            .contrast_ratio(tokens.board.dark_square);
        assert!(
            (1.7..=3.4).contains(&ratio),
            "expected comfortable board contrast, got {ratio:.2}"
        );
        assert!(tokens.surface_card.luminance() > tokens.surface_raised.luminance());
        assert!(tokens.surface_raised.luminance() > tokens.surface_base.luminance());
    }

    #[test]
    fn parses_grouped_colors_table_and_named_ansi_keys() {
        let p = parse_colors_toml(GRUVBOX_DARK, None).unwrap();
        assert!(!p.is_light);
        assert_eq!(p.accent.to_hex(), "#d79921");
        assert_eq!(p.red().to_hex(), "#cc241d");
        assert_eq!(p.bright_red().to_hex(), "#fb4934");
        assert_eq!(p.cyan().to_hex(), "#689d6a");
        // Missing bright green falls back to slight mix toward foreground.
        assert_ne!(p.bright_green(), p.green());
    }

    #[test]
    fn parses_alacritty_nested_tables_and_defaults_accent_to_blue() {
        let p = parse_colors_toml(CATPPUCCIN_MOCHA_NESTED, None).unwrap();
        assert_eq!(p.background.to_hex(), "#1e1e2e");
        assert_eq!(p.accent.to_hex(), "#89b4fa");
        assert_eq!(p.cursor.to_hex(), "#f5e0dc");
        assert_eq!(p.bright_black().to_hex(), "#585b70");
    }

    #[test]
    fn detects_light_theme_from_luminance_and_sibling_light_mode_file() {
        let auto = parse_colors_toml(CATPPUCCIN_LATTE, None).unwrap();
        assert!(auto.is_light);
        let ratio = auto
            .semantic()
            .board
            .light_square
            .contrast_ratio(auto.semantic().board.dark_square);
        assert!(
            (1.7..=3.4).contains(&ratio),
            "light board contrast out of range: {ratio:.2}"
        );

        // Even a mid-dark background honors explicit sibling `light.mode`.
        let dir = std::env::temp_dir().join(format!("chess-theme-light-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("colors.toml"), TOKYO_NIGHT).unwrap();
        std::fs::write(dir.join("light.mode"), "").unwrap();
        let loaded = load_from_dir(&dir, ThemeSource::CustomPath(dir.join("colors.toml"))).unwrap();
        assert!(loaded.is_light);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn generates_valid_gtk_css_with_tokens_and_grade_classes() {
        let p = parse_colors_toml(TOKYO_NIGHT, None).unwrap();
        let css = p.gtk_css();
        assert!(css.contains("@define-color chess_bg #1a1b26;"));
        assert!(css.contains("@define-color chess_accent #7aa2f7;"));
        assert!(css.contains("@define-color chess_grade_brilliant #7dcfff;"));
        assert!(css.contains("@define-color chess_grade_blunder #f7768e;"));
        assert!(css.contains("font-variant-numeric: tabular-nums;"));
        assert!(css.contains(".grade-blunder"));
    }

    #[test]
    fn classic_board_presets_preserve_distinct_square_pairs() {
        let p = OmarchyPalette::fallback_dark();
        let oak = BoardPreset::Oak.colors(&p);
        let olive = BoardPreset::Olive.colors(&p);
        assert_ne!(oak.dark_square, olive.dark_square);
        assert!(oak.light_square.contrast_ratio(oak.dark_square) > 1.5);
    }

    #[test]
    fn rejects_multibyte_and_signed_hex_without_panicking() {
        assert!(Rgb::parse_hex("#€").is_err());
        assert!(Rgb::parse_hex("#ééé").is_err());
        assert!(Rgb::parse_hex("+a+b+c").is_err());
        assert!(Rgb::parse_hex("#+1+2+3").is_err());
        let rgba = Rgb::new(10, 20, 30).to_rgba(f32::NAN);
        assert!(rgba.starts_with("rgba(10, 20, 30,"));
        assert!(!rgba.contains("NaN"));
    }

    #[test]
    fn parses_modern_omarchy_schema_and_meets_contrast_targets() {
        let raw = r##"
            mode = "light"
            background = "#fbf1c7"
            dark_background = "#ebdbb2"
            foreground = "#3c3836"
            bright_foreground = "#282828"
            accent = "#076678"
            selection = "#d5c4a1"
            muted = "#928374"
            red = "#cc241d"
            green = "#98971a"
            yellow = "#d79921"
            blue = "#458588"
            purple = "#b16286"
            cyan = "#689d6a"
        "##;
        let light = parse_colors_toml(raw, None).unwrap();
        assert!(light.is_light);
        assert_eq!(light.selection_background.to_hex(), "#d5c4a1");
        let sem_l = light.semantic();
        assert!(sem_l.text_muted.contrast_ratio(sem_l.surface_card) >= 4.4);
        assert!(
            sem_l
                .board
                .coord_on_light
                .contrast_ratio(sem_l.board.light_square)
                >= 3.3
        );
        assert!(
            sem_l
                .board
                .coord_on_dark
                .contrast_ratio(sem_l.board.dark_square)
                >= 3.3
        );

        let dark = parse_colors_toml(TOKYO_NIGHT, None).unwrap();
        let sem_d = dark.semantic();
        assert!(sem_d.text_muted.contrast_ratio(sem_d.surface_card) >= 4.4);
        assert!(
            sem_d
                .board
                .coord_on_light
                .contrast_ratio(sem_d.board.light_square)
                >= 3.3
        );
        assert!(
            sem_d
                .board
                .coord_on_dark
                .contrast_ratio(sem_d.board.dark_square)
                >= 3.3
        );

        let modern = dark.gtk_css_modern();
        assert!(modern.contains(":root {"));
        assert!(modern.contains("--chess-bg:"));
        assert!(!modern.contains("@define-color"));
    }
}
