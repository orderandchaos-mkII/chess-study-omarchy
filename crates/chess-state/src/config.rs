//! XDG path resolution and atomic `config.toml` persistence.

use crate::{CoordMode, PieceSet, ThemeMode};
use chess_theme::BoardPreset;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub const APP_ID: &str = "dev.orderandchaos.ChessStudy";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub database: PathBuf,
    pub audio_dir: PathBuf,
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub assets_dir: Option<PathBuf>,
}

impl AppPaths {
    /// Resolves standard XDG / Omarchy locations:
    /// - Data: `$CHESS_STUDY_DATA` -> `$XDG_DATA_HOME/chess-study` -> `~/.local/share/chess-study`
    /// - Config: `$XDG_CONFIG_HOME/chess-study/config.toml` -> `~/.config/chess-study/config.toml`
    /// - Assets: `$CHESS_STUDY_ASSETS` -> `/usr/share/chess-study` -> repo-relative `assets/`
    pub fn resolve() -> Self {
        let data_dir = std::env::var_os("CHESS_STUDY_DATA")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .or_else(|| {
                std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| p.join("chess-study"))
            })
            .or_else(|| dirs::data_local_dir().map(|p| p.join("chess-study")))
            .or_else(|| dirs::home_dir().map(|p| p.join(".local/share/chess-study")))
            .unwrap_or_else(|| PathBuf::from(".chess-study-data"));

        let config_dir = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.join("chess-study"))
            .or_else(|| dirs::config_dir().map(|p| p.join("chess-study")))
            .or_else(|| dirs::home_dir().map(|p| p.join(".config/chess-study")))
            .unwrap_or_else(|| PathBuf::from(".chess-study-config"));

        Self {
            database: data_dir.join("study.sqlite"),
            audio_dir: data_dir.join("audio"),
            data_dir,
            config_file: config_dir.join("config.toml"),
            config_dir,
            assets_dir: resolve_assets_dir(),
        }
    }

    pub fn ensure_dirs(&self) -> Result<(), String> {
        fs::create_dir_all(&self.data_dir)
            .map_err(|e| format!("failed to create data dir {}: {e}", self.data_dir.display()))?;
        fs::create_dir_all(&self.audio_dir).map_err(|e| {
            format!(
                "failed to create audio dir {}: {e}",
                self.audio_dir.display()
            )
        })?;
        fs::create_dir_all(&self.config_dir).map_err(|e| {
            format!(
                "failed to create config dir {}: {e}",
                self.config_dir.display()
            )
        })?;
        Ok(())
    }

    pub fn piece_svg(&self, set: PieceSet, piece_code: &str) -> Option<PathBuf> {
        let dir = self.assets_dir.as_ref()?;
        let path = dir
            .join("pieces")
            .join(format!("piece-{}-{piece_code}.svg", set.slug()));
        path.is_file().then_some(path)
    }

    pub fn texture_jpg(&self, name: &str) -> Option<PathBuf> {
        let dir = self.assets_dir.as_ref()?;
        let path = dir.join("textures").join(name);
        path.is_file().then_some(path)
    }
}

fn looks_like_assets_dir(path: &Path) -> bool {
    path.join("pieces").is_dir()
}

pub fn resolve_assets_dir() -> Option<PathBuf> {
    if let Some(override_dir) = std::env::var_os("CHESS_STUDY_ASSETS") {
        let p = PathBuf::from(override_dir);
        if looks_like_assets_dir(&p) {
            return Some(p);
        }
    }
    let system = PathBuf::from("/usr/share/chess-study");
    if looks_like_assets_dir(&system) {
        return Some(system);
    }
    if let Ok(cwd) = std::env::current_dir() {
        for rel in ["assets", "../assets", "../../assets"] {
            let p = cwd.join(rel);
            if looks_like_assets_dir(&p) {
                return Some(p);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(5) {
            let direct = ancestor.join("assets");
            if looks_like_assets_dir(&direct) {
                return Some(direct);
            }
            let shared = ancestor.join("share/chess-study");
            if looks_like_assets_dir(&shared) {
                return Some(shared);
            }
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub theme_mode: ThemeMode,
    pub board_preset: BoardPreset,
    pub piece_set: PieceSet,
    /// Texture opacity `0.0..=1.0` applied on textured presets (`Oak`, `Table`).
    pub wood_grain: f64,
    pub coords: CoordMode,
    pub show_eval_bar: bool,
    pub move_sound: bool,
    pub record_audio: bool,
    pub auto_sync_on_open: bool,
    pub engine_auto_detect: bool,
    pub engine_path: Option<PathBuf>,
    pub engine_nodes: u64,
    pub engine_multipv: usize,
    pub whisper_path: Option<PathBuf>,
    pub whisper_model: Option<PathBuf>,
    pub whisper_language: String,
    pub default_database: Option<String>,
    pub lichess_token: Option<String>,
    /// Minimum thinking countdown (seconds) before playing a move in Guess the Move (`0` = off).
    pub guess_think_seconds: u64,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::FollowOmarchy,
            board_preset: BoardPreset::Omarchy,
            piece_set: PieceSet::Cburnett,
            wood_grain: 0.45,
            coords: CoordMode::Inside,
            show_eval_bar: true,
            move_sound: true,
            record_audio: true,
            auto_sync_on_open: false,
            engine_auto_detect: true,
            engine_path: None,
            engine_nodes: 100_000,
            engine_multipv: 2,
            whisper_path: None,
            whisper_model: None,
            whisper_language: "en".into(),
            default_database: None,
            lichess_token: None,
            guess_think_seconds: 120,
        }
    }
}

impl AppConfig {
    pub fn sanitized(mut self) -> Self {
        if !self.wood_grain.is_finite() {
            self.wood_grain = 0.45;
        }
        self.wood_grain = self.wood_grain.clamp(0.0, 1.0);
        self.engine_nodes = self
            .engine_nodes
            .clamp(5_000, chess_core::engine::MAX_ENGINE_NODES);
        self.engine_multipv = self.engine_multipv.clamp(1, 3);
        self.guess_think_seconds = self.guess_think_seconds.min(600);
        let lang = self.whisper_language.trim();
        if lang.is_empty()
            || lang.len() > 16
            || !lang.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            || lang.ends_with('-')
            || !lang.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            self.whisper_language = "en".into();
        } else {
            self.whisper_language = lang.to_string();
        }
        self
    }

    /// Resolves the active UCI engine executable path honoring explicit custom
    /// configuration and auto-detection.
    pub fn effective_engine_path(&self) -> Option<PathBuf> {
        if !self.engine_auto_detect {
            return self
                .engine_path
                .as_ref()
                .filter(|p| chess_core::engine::is_executable(p))
                .cloned();
        }
        if let Some(custom) = self
            .engine_path
            .as_ref()
            .filter(|p| chess_core::engine::is_executable(p))
        {
            return Some(custom.clone());
        }
        chess_core::engine::detect_stockfish()
    }

    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        toml::from_str::<Self>(&raw)
            .map(Self::sanitized)
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let clean = self.clone().sanitized();
        let encoded =
            toml::to_string_pretty(&clean).map_err(|e| format!("failed to encode config: {e}"))?;
        // Preserve symlinks (e.g. stowed/chezmoi dotfiles) by replacing the resolved target.
        let target = if fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        } else {
            path.to_path_buf()
        };
        let parent = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|e| format!("failed to create config dir: {e}"))?;
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let mut opened = None;
        for _ in 0..32 {
            let candidate = parent.join(format!(
                ".config-{}-{}.tmp",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&candidate) {
                Ok(file) => {
                    opened = Some((candidate, file));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        let (tmp, mut file) =
            opened.ok_or_else(|| "failed to allocate unique temp config file".to_string())?;
        let res = (|| -> Result<(), String> {
            file.write_all(encoded.as_bytes())
                .map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            drop(file);
            fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
            Ok(())
        })();
        if res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trips_and_clamps_invalid_values() {
        let dir = std::env::temp_dir().join(format!("chess-state-cfg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");

        let cfg = AppConfig {
            theme_mode: ThemeMode::FallbackLight,
            board_preset: BoardPreset::Olive,
            piece_set: PieceSet::Merida,
            wood_grain: 9.0,
            engine_nodes: 1,
            engine_multipv: 99,
            whisper_language: "bad language!".into(),
            ..Default::default()
        };
        cfg.save(&path).unwrap();
        let loaded = AppConfig::load(&path);
        assert_eq!(loaded.theme_mode, ThemeMode::FallbackLight);
        assert_eq!(loaded.board_preset, BoardPreset::Olive);
        assert_eq!(loaded.piece_set, PieceSet::Merida);
        assert_eq!(loaded.wood_grain, 1.0);
        assert_eq!(loaded.engine_nodes, 5_000);
        assert_eq!(loaded.engine_multipv, 3);
        assert_eq!(loaded.whisper_language, "en");

        // Corrupt file gracefully falls back to defaults.
        fs::write(&path, "not valid = = toml [[[").unwrap();
        assert_eq!(AppConfig::load(&path), AppConfig::default());

        fs::remove_dir_all(&dir).unwrap();
    }
}
