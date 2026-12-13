//! End-to-end in-app user tests for `chess-study` (GTK 4 + Libadwaita).
//!
//! Runs the real `adw::ApplicationWindow`, all 5 hubs (`Study`, `Studies`,
//! `Games`, `Train`, `Repertoire`), real GTK widgets/dialogs/popovers, real
//! `BoardWidget`, real SQLite persistence, and async GLib event pumping inside
//! an isolated headless `gtk4-broadwayd` display (zero desktop windows opened,
//! zero changes to `~/.local/share/chess-study` or `~/.config/chess-study`).

use adw::prelude::*;
use chess_app::{
    app::{AppHandle, build_window_handle},
    views::{games::GamesAction, study::StudyAction, train::TrainAction},
};
use chess_core::{
    chess, gym,
    puzzles::{self, Puzzle},
    store,
};
use chess_state::{
    ExplorerScope, ExplorerSource, Hub, StudyTab,
    board::{AnnotationColor, Orientation, PieceRole, Square},
    config::{APP_ID, AppConfig, AppPaths},
    games::{GamesTab, OverviewChartMode},
    train::{PuzzleMode, PuzzleSource, TrainTab},
};
use gtk4::{self as gtk, gdk, gio, glib};
use libadwaita as adw;
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

// ---------------------------------------------------------------------------
// Headless GTK 4 / Broadway display harness (100% isolated from user desktop)
// ---------------------------------------------------------------------------

struct HeadlessDisplay {
    child: Child,
    runtime_dir: PathBuf,
    theme_dir: PathBuf,
}

impl HeadlessDisplay {
    fn start() -> Self {
        let pid = std::process::id();
        let runtime_dir = env::temp_dir().join(format!("chess-study-broadway-{pid}"));
        let theme_dir = runtime_dir.join("theme");
        let _ = fs::remove_dir_all(&runtime_dir);
        fs::create_dir_all(&theme_dir).expect("create temp runtime/theme dirs");
        // Stable dark Omarchy palette so host live theme changes never interfere.
        fs::write(
            theme_dir.join("colors.toml"),
            r##"
background = "#1a1b26"
foreground = "#c0caf5"
accent = "#7aa2f7"
color0 = "#15161e"
color1 = "#f7768e"
color2 = "#9ece6a"
color3 = "#e0af68"
color4 = "#7aa2f7"
color5 = "#bb9af7"
color6 = "#7dcfff"
color7 = "#a9b1d6"
"##,
        )
        .expect("write temp colors.toml");

        // Pick a deterministic per-process Broadway display number (:50..:149).
        let disp_num = 50 + (pid % 100);
        let display_arg = format!(":{disp_num}");
        let http_sock = runtime_dir.join("broadway-http.sock");

        let child = Command::new("gtk4-broadwayd")
            .arg("-u")
            .arg(&http_sock)
            .arg(&display_arg)
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect(
                "failed to launch gtk4-broadwayd (installed with gtk4 on Arch / libgtk-4-bin on Debian/Ubuntu)",
            );

        // Wait up to 2s for broadway socket to appear.
        let sock_path = runtime_dir.join(format!("broadway{}.socket", disp_num + 1));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !sock_path.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(15));
        }
        assert!(
            sock_path.exists(),
            "gtk4-broadwayd did not create socket {}",
            sock_path.display()
        );

        // SAFETY: Called once on main thread before GTK/GLib spawns any threads.
        unsafe {
            env::set_var("XDG_RUNTIME_DIR", &runtime_dir);
            env::set_var("GDK_BACKEND", "broadway");
            env::set_var("BROADWAY_DISPLAY", &display_arg);
            env::set_var("GSETTINGS_BACKEND", "memory");
            env::set_var("GTK_A11Y", "none");
            env::set_var("OMARCHY_THEME_DIR", &theme_dir);
            env::remove_var("WAYLAND_DISPLAY");
            env::remove_var("DISPLAY");
        }

        Self {
            child,
            runtime_dir,
            theme_dir,
        }
    }
}

impl Drop for HeadlessDisplay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.theme_dir);
        let _ = fs::remove_dir_all(&self.runtime_dir);
    }
}

struct TestEnv {
    root: PathBuf,
    paths: AppPaths,
}

impl TestEnv {
    fn new(name: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = env::temp_dir().join(format!(
            "chess-study-user-flow-{}-{n}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let data_dir = root.join("data");
        let audio_dir = data_dir.join("audio");
        let config_dir = root.join("config");
        let assets_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets");
        let paths = AppPaths {
            database: data_dir.join("study.sqlite"),
            data_dir,
            audio_dir,
            config_file: config_dir.join("config.toml"),
            config_dir,
            assets_dir: Some(assets_dir),
        };
        paths.ensure_dirs().expect("create test dirs");
        store::initialize(&paths.database).expect("initialize test sqlite");
        Self { root, paths }
    }

    fn write_config(&self, cfg: &AppConfig) {
        cfg.save(&self.paths.config_file)
            .expect("save test config.toml");
    }

    fn launch(&self, gtk_app: &adw::Application) -> AppHandle {
        let handle = build_window_handle(gtk_app, self.paths.clone(), None, true);
        handle.set_layout_for_size(1240, 820);
        pump(60);
        handle
    }

    /// Creates a fast, deterministic mock UCI engine script that returns valid
    /// MultiPV lines for the positions used across engine/review/gym tests.
    fn write_mock_uci_engine(&self) -> PathBuf {
        let script_path = self.root.join("mock-uci.py");
        let script = r#"#!/usr/bin/env python3
import sys

def legal_fallback(moves):
    # Deterministic legal replies for test lines (startpos + common openings + mate tests).
    seq = tuple(moves)
    table = {
        (): [("e2e4", 35, "e2e4 e7e5 g1f3"), ("d2d4", 30, "d2d4 d7d5 c2c4"), ("c2c4", 20, "c2c4 e7e5")],
        ("e2e4",): [("e7e5", 25, "e7e5 g1f3 b8c6"), ("c7c5", 22, "c7c5 g1f3 d7d6"), ("e7e6", 18, "e7e6 d2d4")],
        ("e2e4", "e7e5"): [("g1f3", 32, "g1f3 b8c6 f1b5"), ("f1c4", 24, "f1c4 g8f6"), ("b1c3", 15, "b1c3 g8f6")],
        ("e2e4", "e7e5", "g1f3"): [("b8c6", 28, "b8c6 f1b5 a7a6"), ("g8f6", 20, "g8f6 f3e5")],
        ("e2e4", "e7e5", "g1f3", "b8c6"): [("f1b5", 35, "f1b5 a7a6 b5a4"), ("f1c4", 28, "f1c4 f8c5")],
        ("e2e4", "e7e5", "g1f3", "b8c6", "f1b5"): [("a7a6", 30, "a7a6 b5a4 g8f6"), ("g8f6", 25, "g8f6 e1g1")],
        ("e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "a7a6"): [("b5a4", 35, "b5a4 g8f6 e1g1"), ("b5c6", 15, "b5c6 d7c6")],
        ("e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "a7a6", "b5a4"): [("g8f6", 30, "g8f6 e1g1 f8e7")],
        ("e2e4", "e7e5", "g1f3", "b8c6", "f1c4"): [("f8c5", 20, "f8c5 c2c3"), ("g8f6", 18, "g8f6 d2d3")],
        ("e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5"): [("c2c3", 25, "c2c3 g8f6")],
        ("e2e4", "e7e5", "d1h5"): [("b8c6", 20, "b8c6 f1c4 g7g6"), ("g7g6", -400, "g7g6 h5e5")],
        ("e2e4", "e7e5", "d1h5", "b8c6"): [("f1c4", 25, "f1c4 g8f6"), ("g1f3", 20, "g1f3 g8f6")],
        ("e2e4", "e7e5", "d1h5", "b8c6", "f1c4"): [("g8f6", 10, "g8f6 h5f7"), ("g7g6", 15, "g7g6 h5f3")],
        ("e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g8f6"): [("h5f7", 900, "h5f7"), ("h5f3", 20, "h5f3")],
        ("f2f3",): [("e7e5", 150, "e7e5 g2g4 d8h4")],
        ("f2f3", "e7e5"): [("e2e4", 10, "e2e4 g8f6"), ("g2g4", -900, "g2g4 d8h4")],
        ("f2f3", "e7e5", "g2g4"): [("d8h4", 9999, "d8h4")],
    }
    if seq in table:
        return table[seq]
    # Generic fallback for other test positions
    return [("e2e4", 15, "e2e4 e7e5"), ("d2d4", 10, "d2d4 d7d5")]

multipv = 1
moves = []
for raw in sys.stdin:
    line = raw.strip()
    if line == "uci":
        print("id name MockUCI")
        print("option name MultiPV type spin default 1 min 1 max 5")
        print("option name Threads type spin default 1 min 1 max 4")
        print("option name Hash type spin default 16 min 1 max 1024")
        print("option name UCI_LimitStrength type check default false")
        print("option name UCI_Elo type spin default 1500 min 1320 max 3190")
        print("uciok", flush=True)
    elif line == "isready":
        print("readyok", flush=True)
    elif line.startswith("setoption name MultiPV value "):
        try:
            multipv = max(1, int(line.split()[-1]))
        except Exception:
            multipv = 1
    elif line.startswith("position "):
        parts = line.split()
        if "moves" in parts:
            idx = parts.index("moves")
            moves = parts[idx + 1:]
        else:
            moves = []
    elif line.startswith("go "):
        lines = legal_fallback(moves)[:multipv]
        for i, (bm, cp, pv) in enumerate(lines, start=1):
            print(f"info depth 12 multipv {i} score cp {cp} nodes 10000 pv {pv}", flush=True)
        print(f"bestmove {lines[0][0]}", flush=True)
    elif line == "stop":
        pass
    elif line == "quit":
        break
"#;
        fs::write(&script_path, script).expect("write mock UCI script");
        let mut perms = fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script_path, perms).expect("chmod +x mock UCI");
        script_path
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// ---------------------------------------------------------------------------
// GLib event pumping & real GTK 4 widget-tree query/interaction helpers
// ---------------------------------------------------------------------------

fn pump_once() {
    let ctx = glib::MainContext::default();
    while ctx.pending() {
        ctx.iteration(false);
    }
}

fn pump(ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        pump_once();
        thread::sleep(Duration::from_millis(5));
    }
    pump_once();
}

fn wait_until<F>(timeout_ms: u64, what: &str, mut pred: F)
where
    F: FnMut() -> bool,
{
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        pump_once();
        if pred() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out after {timeout_ms}ms waiting for: {what}"
        );
        thread::sleep(Duration::from_millis(8));
    }
}

fn collect_widgets(root: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
    out.push(root.clone());
    // Also descend into MenuButton popovers when present.
    if let Ok(mb) = root.clone().downcast::<gtk::MenuButton>()
        && let Some(pop) = mb.popover()
    {
        collect_widgets(pop.upcast_ref::<gtk::Widget>(), out);
    }
    let mut child = root.first_child();
    while let Some(c) = child {
        collect_widgets(&c, out);
        child = c.next_sibling();
    }
}

fn widgets_in(root: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
    let mut out = Vec::new();
    collect_widgets(root.upcast_ref::<gtk::Widget>(), &mut out);
    out
}

fn parse_pgn_one(pgn: &str) -> chess::Game {
    chess::parse_games(pgn.as_bytes())
        .expect("parse PGN")
        .into_iter()
        .next()
        .expect("expected 1 game in PGN")
}

fn is_effectively_visible(w: &impl IsA<gtk::Widget>) -> bool {
    let mut cur = Some(w.upcast_ref::<gtk::Widget>().clone());
    while let Some(node) = cur {
        if !node.is_visible() {
            return false;
        }
        // Stop at top-level window or dialog boundary.
        if node.is::<gtk::Window>() || node.is::<adw::Dialog>() {
            break;
        }
        if let Some(parent) = node.parent() {
            if let Ok(stack) = parent.clone().downcast::<gtk::Stack>()
                && stack.visible_child().as_ref() != Some(&node)
            {
                return false;
            }
            if let Ok(vstack) = parent.clone().downcast::<adw::ViewStack>()
                && vstack.visible_child().as_ref() != Some(&node)
            {
                return false;
            }
            cur = Some(parent);
        } else {
            break;
        }
    }
    true
}

fn button_text(btn: &gtk::Button) -> String {
    if let Some(l) = btn.label() {
        return l.to_string();
    }
    if let Some(child) = btn.child() {
        let labels: Vec<String> = widgets_in(&child)
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Label>().ok())
            .map(|l| l.text().to_string())
            .filter(|s| !s.trim().is_empty())
            .collect();
        if !labels.is_empty() {
            return labels.join(" ");
        }
    }
    String::new()
}

fn find_button_by_label(root: &impl IsA<gtk::Widget>, label: &str) -> Option<gtk::Button> {
    widgets_in(root).into_iter().find_map(|w| {
        let btn = w.downcast::<gtk::Button>().ok()?;
        (is_effectively_visible(&btn) && button_text(&btn).trim() == label).then_some(btn)
    })
}

fn find_button_containing(root: &impl IsA<gtk::Widget>, needle: &str) -> Option<gtk::Button> {
    widgets_in(root).into_iter().find_map(|w| {
        let btn = w.downcast::<gtk::Button>().ok()?;
        (is_effectively_visible(&btn) && button_text(&btn).contains(needle)).then_some(btn)
    })
}

fn find_button_by_tooltip(root: &impl IsA<gtk::Widget>, needle: &str) -> Option<gtk::Button> {
    widgets_in(root).into_iter().find_map(|w| {
        let btn = w.downcast::<gtk::Button>().ok()?;
        let tip = btn.tooltip_text()?;
        (is_effectively_visible(&btn) && tip.contains(needle)).then_some(btn)
    })
}

fn find_toggle_by_label(root: &impl IsA<gtk::Widget>, label: &str) -> Option<gtk::ToggleButton> {
    widgets_in(root).into_iter().find_map(|w| {
        let btn = w.downcast::<gtk::ToggleButton>().ok()?;
        let txt = btn
            .label()
            .map(|s| s.to_string())
            .unwrap_or_else(|| button_text(btn.upcast_ref()));
        (is_effectively_visible(&btn) && txt.trim() == label).then_some(btn)
    })
}

fn activate_tab(root: &impl IsA<gtk::Widget>, label: &str) {
    let btn = widgets_in(root)
        .into_iter()
        .find_map(|w| {
            let b = w.downcast::<gtk::ToggleButton>().ok()?;
            let in_strip = b
                .parent()
                .is_some_and(|p| p.has_css_class("chess-tab-strip"));
            let txt = b
                .label()
                .map(|s| s.to_string())
                .unwrap_or_else(|| button_text(b.upcast_ref()));
            (in_strip && is_effectively_visible(&b) && txt.trim() == label).then_some(b)
        })
        .unwrap_or_else(|| panic!("expected visible tab toggle labeled '{label}'"));
    btn.set_active(true);
    pump(40);
}

fn find_entry_by_placeholder(root: &impl IsA<gtk::Widget>, needle: &str) -> Option<gtk::Entry> {
    widgets_in(root).into_iter().find_map(|w| {
        let e = w.downcast::<gtk::Entry>().ok()?;
        let ph = e.placeholder_text()?;
        ph.contains(needle).then_some(e)
    })
}

fn find_search_entry(root: &impl IsA<gtk::Widget>, needle: &str) -> Option<gtk::SearchEntry> {
    widgets_in(root).into_iter().find_map(|w| {
        let e = w.downcast::<gtk::SearchEntry>().ok()?;
        let ph = e.placeholder_text().unwrap_or_default();
        (is_effectively_visible(&e) && ph.contains(needle)).then_some(e)
    })
}

fn find_text_view(root: &impl IsA<gtk::Widget>) -> Option<gtk::TextView> {
    widgets_in(root).into_iter().find_map(|w| {
        let tv = w.downcast::<gtk::TextView>().ok()?;
        is_effectively_visible(&tv).then_some(tv)
    })
}

fn find_check_buttons(root: &impl IsA<gtk::Widget>, tooltip_needle: &str) -> Vec<gtk::CheckButton> {
    widgets_in(root)
        .into_iter()
        .filter_map(|w| {
            let cb = w.downcast::<gtk::CheckButton>().ok()?;
            let tip = cb.tooltip_text().unwrap_or_default();
            (is_effectively_visible(&cb) && tip.contains(tooltip_needle)).then_some(cb)
        })
        .collect()
}

fn visible_labels_in(root: &impl IsA<gtk::Widget>) -> Vec<String> {
    widgets_in(root)
        .into_iter()
        .filter_map(|w| {
            let lbl = w.downcast::<gtk::Label>().ok()?;
            is_effectively_visible(&lbl).then(|| lbl.text().to_string())
        })
        .filter(|s| !s.trim().is_empty())
        .collect()
}

fn has_visible_label(root: &impl IsA<gtk::Widget>, needle: &str) -> bool {
    visible_labels_in(root).iter().any(|s| s.contains(needle))
}

fn click_button(root: &impl IsA<gtk::Widget>, label: &str) {
    let btn = find_button_by_label(root, label)
        .unwrap_or_else(|| panic!("expected visible button labeled '{label}'"));
    assert!(btn.is_sensitive(), "button '{label}' is insensitive");
    btn.emit_clicked();
    pump(40);
}

fn click_button_tooltip(root: &impl IsA<gtk::Widget>, needle: &str) {
    let btn = find_button_by_tooltip(root, needle)
        .unwrap_or_else(|| panic!("expected visible button with tooltip containing '{needle}'"));
    assert!(
        btn.is_sensitive(),
        "button with tooltip '{needle}' is insensitive"
    );
    btn.emit_clicked();
    pump(40);
}

fn activate_toggle(root: &impl IsA<gtk::Widget>, label: &str, active: bool) {
    let btn = find_toggle_by_label(root, label)
        .unwrap_or_else(|| panic!("expected visible toggle labeled '{label}'"));
    btn.set_active(active);
    pump(40);
}

fn dialog_widget(app: &AppHandle) -> adw::Dialog {
    app.window()
        .visible_dialog()
        .expect("expected an open AdwDialog on the window")
}

fn respond_alert_dialog(app: &AppHandle, response: &str) {
    let dlg = dialog_widget(app);
    let alert = dlg
        .downcast::<adw::AlertDialog>()
        .expect("expected visible dialog to be an AdwAlertDialog");
    alert.emit_by_name::<()>("response", &[&response]);
    alert.force_close();
    pump(60);
}

fn sq(name: &str) -> Square {
    Square::from_algebraic(name).unwrap_or_else(|| panic!("invalid square '{name}'"))
}

fn play_squares(click: impl Fn(Square), uci: &str) {
    let from = sq(&uci[0..2]);
    let to = sq(&uci[2..4]);
    click(from);
    click(to);
    pump(25);
}

// ---------------------------------------------------------------------------
// Test Fixtures
// ---------------------------------------------------------------------------

const SAMPLE_RUY_PGN: &str = r#"[Event "Club Rapid"]
[Site "Omarchy"]
[Date "2026.11.01"]
[White "alice"]
[Black "bob"]
[Result "1-0"]
[ECO "C78"]
[Opening "Ruy Lopez: Morphy Defense"]
[TimeControl "600+0"]
[WhiteElo "1720"]
[BlackElo "1690"]

1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 4. Ba4 Nf6 5. O-O Be7 6. Re1 b5 7. Bb3 O-O 1-0
"#;

const SAMPLE_SICILIAN_PGN: &str = r#"[Event "Club Blitz"]
[Site "Omarchy"]
[Date "2026.11.05"]
[White "carol"]
[Black "alice"]
[Result "0-1"]
[ECO "B20"]
[Opening "Sicilian Defense"]
[TimeControl "180+2"]
[WhiteElo "1650"]
[BlackElo "1730"]

1. e4 c5 2. Nf3 d6 3. d4 cxd4 4. Nxd4 Nf6 5. Nc3 a6 0-1
"#;

const SAMPLE_SCHOLAR_PGN: &str = r#"[Event "Quick Tactics"]
[Site "Omarchy"]
[Date "2026.11.10"]
[White "alice"]
[Black "dave"]
[Result "1-0"]
[ECO "C20"]
[TimeControl "300+0"]

1. e4 e5 2. Qh5 Nc6 3. Bc4 Nf6 4. Qxf7# 1-0
"#;

/// Seeds a linked Chess.com account (`alice`) with reviewed games that produce:
/// - Overview KPIs, rating/accuracy trends, and breakdowns
/// - Openings rows
/// - Insights: Opening Strength (White Ruy Lopez) + Recurring Mistake across 2 distinct games
/// - Gym: Blunder Avoidance & Tactics exercises
fn seed_chesscom_account_with_reviews(db_path: &Path) -> (i64, Vec<i64>) {
    let conn = store::open(db_path).expect("open db");
    conn.execute_batch(
        "INSERT INTO chesscom_accounts(id, username, collection, profile, aliases)
         VALUES(1, 'alice', 'Chess.com · alice', '{}', '[]');
         INSERT OR IGNORE INTO databases(name) VALUES('Chess.com · alice');",
    )
    .expect("seed chesscom account");
    drop(conn);

    // A 12-ply game where White plays 4. Bc4? missing 4. Ba4 (repeated mistake in 2 games)
    // and also has a clear blunder for Gym Blunder Avoidance.
    let base_pgn_white = |n: usize, res: &str, tc: &str, speed: &str, ended: i64| {
        let pgn = format!(
            "[Event \"Live Chess {n}\"]\n\
             [Site \"Chess.com\"]\n\
             [Date \"2026.11.{:02}\"]\n\
             [White \"alice\"]\n\
             [Black \"opponent{n}\"]\n\
             [Result \"{res}\"]\n\
             [ECO \"C70\"]\n\
             [Opening \"Ruy Lopez: Morphy Defense\"]\n\
             [TimeControl \"{tc}\"]\n\
             [WhiteElo \"{}\"]\n\
             [BlackElo \"1700\"]\n\n\
             1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 4. Ba4 Nf6 5. O-O Be7 6. Re1 b5 7. Bb3 O-O 8. c3 d6 9. h3 Na5 10. Bc2 c5 {res}\n",
            1 + (n % 25),
            1700 + (n as i64 * 8)
        );
        (pgn, speed.to_string(), ended)
    };

    let mut game_ids = Vec::new();
    let specs = [
        (
            1,
            "1-0",
            "900+10",
            "rapid",
            1_760_000_000,
            "win",
            "resigned",
            86.0,
        ),
        (
            2,
            "0-1",
            "900+10",
            "rapid",
            1_760_100_000,
            "loss",
            "resigned",
            72.0,
        ),
        (
            3,
            "1-0",
            "180+2",
            "blitz",
            1_760_200_000,
            "win",
            "checkmated",
            91.0,
        ),
        (
            4,
            "0-1",
            "180+2",
            "blitz",
            1_760_300_000,
            "loss",
            "timeout",
            68.0,
        ),
        (
            5,
            "1/2-1/2",
            "900+10",
            "rapid",
            1_760_400_000,
            "draw",
            "agreed",
            84.0,
        ),
    ];

    for (n, res, tc, speed, ended, outcome, term, acc) in specs {
        let (pgn, sp, ts) = base_pgn_white(n, res, tc, speed, ended);
        let parsed = parse_pgn_one(&pgn);
        let gid = store::import_single_game(db_path, "Chess.com · alice", &parsed)
            .expect("import seeded game");
        game_ids.push(gid);

        // Build a complete, schema-valid game analysis JSON matching `personal_analysis` / `insights` / `gym`.
        let main = parsed.mainline();
        let mut moves_json = Vec::new();
        for (idx, win) in main.windows(2).enumerate() {
            let parent_id = win[0];
            let child_id = win[1];
            let child_node = &parsed.nodes[child_id];
            let mover = if idx % 2 == 0 { "white" } else { "black" };
            let is_blunder = idx == 6; // 4. Ba4 slot (White's 4th move) flagged as Mistake/Blunder for Insights + Gym
            let (before_cp, after_cp, loss_cp, class_name, best_uci, pv) = if is_blunder {
                (
                    120,
                    -180,
                    300,
                    "Blunder",
                    "b5c6",
                    serde_json::json!(["b5c6", "d7c6", "d2d3", "f8d6"]),
                )
            } else {
                (
                    45,
                    45,
                    5,
                    "Best",
                    child_node.uci.as_str(),
                    serde_json::json!([child_node.uci.as_str()]),
                )
            };
            moves_json.push(serde_json::json!({
                "ply": idx + 1,
                "node": parent_id,
                "parent": parent_id,
                "child": child_id,
                "side": mover,
                "played": child_node.san,
                "played_uci": child_node.uci,
                "best": best_uci,
                "loss_cp": loss_cp,
                "label": class_name,
                "classification": { "name": class_name },
                "before": {
                    "score": { "kind": "cp", "value": before_cp },
                    "cp_white": before_cp,
                    "mate_white": serde_json::Value::Null,
                    "best": best_uci,
                    "pv": pv,
                    "depth": 14,
                    "lines": [
                        { "uci": best_uci, "cp_white": before_cp, "score": { "kind": "cp", "value": before_cp }, "pv": pv },
                        { "uci": child_node.uci, "cp_white": after_cp, "score": { "kind": "cp", "value": after_cp }, "pv": [child_node.uci] }
                    ]
                },
                "after": {
                    "score": { "kind": "cp", "value": after_cp },
                    "cp_white": after_cp,
                    "mate_white": serde_json::Value::Null,
                    "best": child_node.uci,
                    "depth": 14
                },
                "alternatives": [],
                "pv": pv
            }));
        }

        let mut analysis = serde_json::json!({
            "version": 4,
            "summary": {
                "white": { "accuracy": acc, "avg_cp_loss": 28.0, "moves": 10 },
                "black": { "accuracy": 80.0, "avg_cp_loss": 35.0, "moves": 10 }
            },
            "moves": moves_json
        });
        let _ = chess_core::personal_analysis::enrich(&parsed, &mut analysis);
        let summary_str = analysis["summary"].to_string().replace('\'', "''");
        let analysis_str = analysis.to_string().replace('\'', "''");

        let conn = store::open(db_path).expect("open db for chesscom row");
        conn.execute_batch(&format!(
            "INSERT INTO chesscom_games(
                account, url, game_id, ended, time_class, rated, side,
                opponent, rating, opponent_rating, outcome, termination,
                opening, accuracy, raw
             ) VALUES (
                1, 'https://www.chess.com/game/live/{n}', {gid}, {ts}, '{sp}', 1, 'white',
                'opponent{n}', {}, 1700, '{outcome}', '{term}',
                'Ruy Lopez: Morphy Defense', {acc}, '{{}}'
             );
             INSERT INTO game_analyses(game_id, engine, nodes, version, summary, data, updated)
             VALUES({gid}, 'mock-uci', 10000, 4, '{summary_str}', '{analysis_str}', {ts});",
            1700 + (n as i64 * 8)
        ))
        .expect("insert chesscom_games + game_analyses");
    }

    // Sync Gym exercises from those reviewed games so Gym has real Blunder Avoidance positions.
    let conn = store::open(db_path).expect("open db for gym sync");
    gym::personal::refresh(&conn, 1).expect("refresh gym pool");

    (1, game_ids)
}

fn seed_offline_puzzles(db_path: &Path) {
    // 1) White to move: Scholar's mate in 1 (Qxf7#)
    let p1 = Puzzle {
        id: "TEST_P1".into(),
        fen: "r1bqkb1r/pppp1ppp/2n2n2/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR w KQkq - 4 4".into(),
        last_move: "g8f6".into(),
        solution: vec!["h5f7".into()],
        rating: 1200,
        popularity: 96,
        plays: 5000,
        themes: vec!["mateIn1".into(), "short".into(), "opening".into()],
        opening_tags: vec!["Kings_Pawn_Game".into()],
        game_url: "https://lichess.org/test1".into(),
        pgn: String::new(),
        daily_date: None,
    };
    // 2) Multi-move back-rank mate in 2: 1. Re8+ Rxe8 2. Rxe8#
    let p2 = Puzzle {
        id: "TEST_P2".into(),
        fen: "1r4k1/5ppp/8/8/8/8/4RPPP/4R1K1 w - - 0 1".into(),
        last_move: "a8b8".into(),
        solution: vec!["e2e8".into(), "b8e8".into(), "e1e8".into()],
        rating: 1450,
        popularity: 95,
        plays: 12000,
        themes: vec!["backRankMate".into(), "mateIn2".into(), "short".into()],
        opening_tags: Vec::new(),
        game_url: "https://lichess.org/test2".into(),
        pgn: String::new(),
        daily_date: None,
    };
    puzzles::save_puzzle(db_path, &p1).expect("save puzzle 1");
    puzzles::save_puzzle(db_path, &p2).expect("save puzzle 2");
}

// ===========================================================================
// 1. Shell, 5 Hubs, Command Palette, Shortcuts, Preferences & Breakpoints
// ===========================================================================

fn test_shell_hubs_palette_shortcuts_preferences_and_breakpoints(gtk_app: &adw::Application) {
    let env = TestEnv::new("shell");
    let app = env.launch(gtk_app);

    // 1) Switch all 5 hubs via Ctrl+1..5
    assert_eq!(app.current_hub(), Hub::Study);
    for (key, expected) in [
        (gdk::Key::_2, Hub::Studies),
        (gdk::Key::_3, Hub::Games),
        (gdk::Key::_4, Hub::Train),
        (gdk::Key::_5, Hub::Repertoire),
        (gdk::Key::_1, Hub::Study),
    ] {
        assert_eq!(
            app.press_key(key, gdk::ModifierType::CONTROL_MASK),
            glib::Propagation::Stop
        );
        pump(60);
        assert_eq!(app.current_hub(), expected, "Ctrl switch to {expected:?}");
    }

    // 2) Open Command Palette (Ctrl+K), fuzzy-search "Flip", activate -> board flips
    assert_eq!(app.study_orientation(), Orientation::White);
    assert_eq!(
        app.press_key(gdk::Key::k, gdk::ModifierType::CONTROL_MASK),
        glib::Propagation::Stop
    );
    pump(60);
    let palette_dlg = dialog_widget(&app);
    assert_eq!(palette_dlg.title(), "Command Palette");
    let search = find_search_entry(&palette_dlg, "Type a command").expect("palette search entry");
    search.set_text("flip board");
    pump(240); // GtkSearchEntry built-in 150ms search-delay
    // Activate the matching command via SearchEntry activate (same as pressing Enter)
    search.emit_activate();
    pump(60);
    assert_eq!(
        app.study_orientation(),
        Orientation::Black,
        "command palette should execute Flip Board"
    );
    assert!(
        app.window().visible_dialog().is_none(),
        "palette should close after executing command"
    );

    // 3) Open Keyboard Shortcuts (?) and verify removed roving cursor row is gone
    assert_eq!(
        app.press_key(gdk::Key::question, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    pump(50);
    let shortcuts_dlg = dialog_widget(&app);
    assert_eq!(shortcuts_dlg.title(), "Keyboard Shortcuts");
    assert!(
        has_visible_label(&shortcuts_dlg, "Previous / next move"),
        "shortcuts dialog should document move arrows"
    );
    assert!(
        !has_visible_label(&shortcuts_dlg, "roving cursor"),
        "removed board square-cursor shortcut must not appear"
    );
    shortcuts_dlg.force_close();
    pump(40);

    // 4) Open Preferences (Ctrl+,), toggle Move placement sound, persist across restart
    assert!(app.config_snapshot().move_sound);
    assert_eq!(
        app.press_key(gdk::Key::comma, gdk::ModifierType::CONTROL_MASK),
        glib::Propagation::Stop
    );
    pump(60);
    let prefs_dlg = dialog_widget(&app);
    let sound_row = widgets_in(&prefs_dlg)
        .into_iter()
        .find_map(|w| {
            let sr = w.downcast::<adw::SwitchRow>().ok()?;
            (sr.title() == "Move placement sound").then_some(sr)
        })
        .expect("Move placement sound SwitchRow");
    sound_row.set_active(false);
    pump(50);
    prefs_dlg.force_close();
    app.flush_pending_saves();
    pump(40);
    assert!(!app.config_snapshot().move_sound);

    // 5) Exercise Hyprland responsive breakpoints (wide, compact, narrow stacked)
    for (w, h) in [(1280, 800), (860, 860), (560, 920), (1240, 820)] {
        app.set_layout_for_size(w, h);
        pump(30);
    }

    // 6) Restart app against same config/DB -> preference persists
    app.close();
    pump(40);
    let app2 = env.launch(gtk_app);
    assert!(
        !app2.config_snapshot().move_sound,
        "move_sound=false should persist across restart"
    );
    app2.close();
}

// ===========================================================================
// 2. Regression: Left Arrow ALWAYS Steps Back (Never Stuck on Board Square)
// ===========================================================================

fn test_keyboard_left_arrow_never_stuck_and_respects_typing(gtk_app: &adw::Application) {
    let env = TestEnv::new("left_arrow");
    let app = env.launch(gtk_app);

    // Board must NOT be focusable for keyboard square navigation.
    assert!(
        !app.study_board_focusable(),
        "BoardWidget DrawingArea must not accept keyboard focus"
    );

    // Play 1. e4 e5 2. Nf3 Nc6 via real board clicks
    for uci in ["e2e4", "e7e5", "g1f3", "b8c6"] {
        play_squares(|s| app.click_study_square(s), uci);
    }
    assert_eq!(app.study_node(), 4);
    assert_eq!(app.study_san(), "Nc6");

    // Explicitly put GTK focus onto a toolbar button (simulating user clicking a button
    // before pressing Left Arrow) AND click an empty board square -> Left must STILL step back!
    let next_btn = find_button_by_tooltip(app.window(), "Next move").expect("Next move button");
    next_btn.grab_focus();
    pump(30);
    app.click_study_square(sq("a4"));
    pump(20);

    // Step all the way back with Left Arrow
    for (expected_node, expected_san) in [(3, "Nf3"), (2, "e5"), (1, "e4"), (0, "")] {
        assert_eq!(
            app.press_key(gdk::Key::Left, gdk::ModifierType::empty()),
            glib::Propagation::Stop
        );
        pump(20);
        assert_eq!(app.study_node(), expected_node);
        assert_eq!(app.study_san(), expected_san);
    }

    // Step forward with Right Arrow, jump End / Home
    assert_eq!(
        app.press_key(gdk::Key::Right, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(app.study_node(), 1);
    assert_eq!(
        app.press_key(gdk::Key::End, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(app.study_node(), 4);
    assert_eq!(
        app.press_key(gdk::Key::Home, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(app.study_node(), 0);

    // Create side variation 2. Bc4 after 1. e4 e5, then test Shift+Left / Shift+Right
    assert_eq!(
        app.press_key(gdk::Key::Right, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(
        app.press_key(gdk::Key::Right, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    play_squares(|s| app.click_study_square(s), "f1c4");
    assert_eq!(app.study_san(), "Bc4");
    // Shift+Left exits variation back to mainline parent
    assert_eq!(
        app.press_key(gdk::Key::Left, gdk::ModifierType::SHIFT_MASK),
        glib::Propagation::Stop
    );
    assert_eq!(app.study_san(), "e5");
    // Shift+Right enters side variation
    assert_eq!(
        app.press_key(gdk::Key::Right, gdk::ModifierType::SHIFT_MASK),
        glib::Propagation::Stop
    );
    assert_eq!(app.study_san(), "Bc4");
    // Plain Left steps back from variation to e5
    assert_eq!(
        app.press_key(gdk::Key::Left, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(app.study_san(), "e5");

    // Pressing 'c' focuses comment TextView: while typing, Left Arrow MUST Proceed (not step move!)
    assert_eq!(
        app.press_key(gdk::Key::c, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    pump(30);
    let node_before = app.study_node();
    assert_eq!(
        app.press_key(gdk::Key::Left, gdk::ModifierType::empty()),
        glib::Propagation::Proceed,
        "Left Arrow inside focused comment TextView must move text cursor, not board"
    );
    assert_eq!(app.study_node(), node_before);

    // Escape leaves comment TextView -> Left Arrow immediately navigates back again!
    assert_eq!(
        app.press_key(gdk::Key::Escape, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    pump(20);
    assert_eq!(
        app.press_key(gdk::Key::Left, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(app.study_node(), node_before - 1);

    // Regression: switching from Games with a focused SearchEntry back to Study via Ctrl+1
    // must NOT let the hidden Games SearchEntry swallow Left Arrow in Study!
    assert_eq!(
        app.press_key(gdk::Key::_3, gdk::ModifierType::CONTROL_MASK),
        glib::Propagation::Stop
    );
    pump(60);
    assert_eq!(
        app.press_key(gdk::Key::slash, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    pump(30);
    assert_eq!(
        app.press_key(gdk::Key::_1, gdk::ModifierType::CONTROL_MASK),
        glib::Propagation::Stop
    );
    pump(60);
    assert_eq!(app.current_hub(), Hub::Study);
    let node_now = app.study_node();
    assert!(node_now >= 1);
    assert_eq!(
        app.press_key(gdk::Key::Left, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(app.study_node(), node_now - 1);

    app.close();
}

// ===========================================================================
// 3. Study: Board Moves, Promotion, Set FEN, Variations, Comments, NAGs, Draw
// ===========================================================================

fn test_study_moves_promotion_fen_comments_nags_and_annotations(gtk_app: &adw::Application) {
    let env = TestEnv::new("study_core");
    let app = env.launch(gtk_app);

    // Play 1. e4 e5 2. Nf3 and branch 2. Bc4
    for uci in ["e2e4", "e7e5", "g1f3"] {
        play_squares(|s| app.click_study_square(s), uci);
    }
    app.press_key(gdk::Key::Left, gdk::ModifierType::empty());
    play_squares(|s| app.click_study_square(s), "f1c4");
    let bc4_node = app.study_node();
    assert_eq!(app.study_san(), "Bc4");

    // Promote Bc4 variation to mainline and verify navigation follows Bc4
    app.trigger_study_action(StudyAction::MakeMainline(bc4_node));
    pump(30);
    app.press_key(gdk::Key::Home, gdk::ModifierType::empty());
    for _ in 0..3 {
        app.press_key(gdk::Key::Right, gdk::ModifierType::empty());
    }
    assert_eq!(app.study_san(), "Bc4");

    // Type a comment into the real comment TextView -> auto-saves Draft study in SQLite
    let tv = find_text_view(app.window()).expect("Study comment TextView");
    tv.buffer().set_text("Italian development targeting f7");
    pump(80);
    assert_eq!(app.study_comment(), "Italian development targeting f7");

    // Toggle inline comments (Shift+C toggles default true -> false -> true) and NAG (!)
    assert!(app.study_inline_comments());
    assert_eq!(
        app.press_key(gdk::Key::C, gdk::ModifierType::SHIFT_MASK),
        glib::Propagation::Stop
    );
    pump(20);
    assert!(!app.study_inline_comments());
    assert_eq!(
        app.press_key(gdk::Key::C, gdk::ModifierType::SHIFT_MASK),
        glib::Propagation::Stop
    );
    pump(20);
    assert!(app.study_inline_comments());
    click_button(app.window(), "!");
    assert!(app.study_nags().contains(&1));

    // Toggle Draw mode ('d') and draw a highlight + arrow on the board
    assert_eq!(
        app.press_key(gdk::Key::d, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    pump(20);
    assert!(app.study_draw_mode());
    app.click_study_square(sq("f7"));
    pump(20);
    app.right_drag_study_squares(sq("c4"), sq("f7"), AnnotationColor::Green);
    pump(40);
    let (hls, arrs) = app.study_annotations();
    assert!(!hls.is_empty(), "highlight should be recorded on f7");
    assert_eq!(arrs.len(), 1, "green arrow c4->f7 should be recorded");
    // Escape exits Draw mode
    app.press_key(gdk::Key::Escape, gdk::ModifierType::empty());
    assert!(!app.study_draw_mode());

    // Flush auto-save and verify auto-saved draft persisted in SQLite with comment + marks!
    app.flush_pending_saves();
    let (draft_id, _title, is_draft) = app
        .study_source()
        .expect("editing on blank board should auto-create a draft study");
    assert!(is_draft);
    let saved = store::load_study(&env.paths.database, draft_id).expect("load draft from sqlite");
    assert!(saved.pgn.contains("Italian development targeting f7"));
    assert!(saved.pgn.contains("[%cal Gc4f7]"));

    // Save current Study line directly into Repertoire via the real modal dialog
    app.trigger_study_action(StudyAction::SaveLineToRepertoire);
    pump(50);
    let rep_dlg = dialog_widget(&app);
    assert_eq!(rep_dlg.title(), "Save Line to Repertoire");
    let ch_entry = find_entry_by_placeholder(&rep_dlg, "Chapter title").expect("chapter entry");
    ch_entry.set_text("Saved From Study");
    click_button(&rep_dlg, "Save chapter");
    pump(60);
    assert!(app.window().visible_dialog().is_none());
    let chapters = store::chapters(&env.paths.database).expect("load chapters");
    assert!(
        chapters.iter().any(|c| c.title == "Saved From Study"),
        "Save Line to Repertoire dialog must persist chapter to SQLite"
    );

    // Test Set FEN dialog (invalid error + valid promotion FEN) -> click a7 -> a8 -> Promote to Queen
    app.trigger_study_action(StudyAction::PromptSetFen);
    pump(50);
    let fen_dlg = dialog_widget(&app);
    assert_eq!(fen_dlg.title(), "Set FEN Position");
    let fen_entry = widgets_in(&fen_dlg)
        .into_iter()
        .find_map(|w| w.downcast::<gtk::Entry>().ok())
        .expect("FEN entry");
    fen_entry.set_text("not-a-valid-fen");
    click_button(&fen_dlg, "Load position");
    assert!(
        app.window().visible_dialog().is_some(),
        "invalid FEN must keep dialog open with validation error"
    );
    fen_entry.set_text("4k3/P7/8/8/8/8/8/4K3 w - - 0 1");
    click_button(&fen_dlg, "Load position");
    pump(40);
    assert!(app.window().visible_dialog().is_none());
    assert!(app.study_fen().starts_with("4k3/P7/"));

    // Click a7 then a8 -> real promotion popover opens -> click Promote to Queen
    app.click_study_square(sq("a7"));
    app.click_study_square(sq("a8"));
    pump(40);
    assert!(
        app.study_board_is_promotion_open(),
        "promotion popover should open when pawn moves to rank 8"
    );
    assert!(app.select_study_promotion(PieceRole::Queen));
    pump(40);
    assert_eq!(app.study_san(), "a8=Q+");

    // Copy FEN toast + New Board reset
    app.clear_toasts();
    app.trigger_study_action(StudyAction::CopyFen);
    pump(20);
    assert!(
        app.recent_toasts().iter().any(|t| t.contains("Copied FEN")),
        "Copy FEN should show toast"
    );
    app.trigger_study_action(StudyAction::NewBoard);
    pump(30);
    assert_eq!(app.study_node(), 0);
    assert!(app.study_fen().starts_with("rnbqkbnr/pppppppp/"));

    app.close();
}

// ===========================================================================
// 4. Study Save Copy + Studies Hub Full Lifecycle (Create/Search/Rename/Dup/Del)
// ===========================================================================

fn test_studies_hub_full_lifecycle(gtk_app: &adw::Application) {
    let env = TestEnv::new("studies");
    let parsed = parse_pgn_one(SAMPLE_RUY_PGN);
    let gid = store::import_single_game(&env.paths.database, "Club", &parsed).unwrap();

    let app = env.launch(gtk_app);

    // Open played game in Study -> verify mainline is locked, playing 1. d4 creates variation
    app.trigger_games_action(GamesAction::OpenGame {
        game_id: gid,
        node: 0,
        open_review: false,
    });
    pump(60);
    assert_eq!(app.current_hub(), Hub::Study);
    assert_eq!(app.study_game_id(), Some(gid));
    play_squares(|s| app.click_study_square(s), "d2d4");
    assert_eq!(app.study_san(), "d4");
    // Original game mainline still starts with 1. e4
    app.press_key(gdk::Key::Home, gdk::ModifierType::empty());
    app.press_key(gdk::Key::Right, gdk::ModifierType::empty());
    assert_eq!(app.study_san(), "e4");

    // Click "Save as Study" -> forks unlocked copy linked to the game
    click_button(app.window(), "Save as Study");
    pump(60);
    let (study_id, orig_title, is_draft) = app
        .study_source()
        .expect("Save as Study should switch to saved study copy");
    assert!(!is_draft);
    assert_eq!(app.study_back_label().as_deref(), Some("Back to Studies"));

    // Navigate to Studies hub (Ctrl+2)
    app.press_key(gdk::Key::_2, gdk::ModifierType::CONTROL_MASK);
    pump(80);
    assert_eq!(app.current_hub(), Hub::Studies);
    assert_eq!(app.studies_count(), 1);
    assert!(has_visible_label(app.window(), &orig_title));

    // Create a second draft study by clicking "New study" -> play a move -> return to Studies
    click_button_tooltip(app.window(), "Open a fresh board in Study");
    pump(50);
    assert_eq!(app.current_hub(), Hub::Study);
    play_squares(|s| app.click_study_square(s), "c2c4");
    app.flush_pending_saves();
    app.press_key(gdk::Key::_2, gdk::ModifierType::CONTROL_MASK);
    pump(80);
    assert_eq!(app.studies_count(), 2);

    // Filter From games vs Drafts vs All + search with '/'
    activate_tab(app.window(), "From games");
    assert_eq!(app.studies_filtered_count(), 1);
    activate_tab(app.window(), "Drafts");
    assert_eq!(app.studies_filtered_count(), 1);
    activate_tab(app.window(), "All");
    assert_eq!(app.studies_filtered_count(), 2);

    assert_eq!(
        app.press_key(gdk::Key::slash, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    let search = find_search_entry(app.window(), "Search studies").expect("studies search");
    search.set_text("zzzz_nomatch");
    wait_until(2000, "studies search filters to 0", || {
        app.studies_filtered_count() == 0
    });
    click_button(app.window(), "Clear filters");
    wait_until(2000, "clear filters restores 2 studies", || {
        app.studies_filtered_count() == 2
    });

    // Rename study via real Rename Study dialog (test validation error + valid save)
    click_button_tooltip(app.window(), "Rename study");
    pump(50);
    let rename_dlg = dialog_widget(&app);
    assert_eq!(rename_dlg.title(), "Rename Study");
    let entry = find_entry_by_placeholder(&rename_dlg, "Study title").expect("rename entry");
    entry.set_text("   ");
    click_button(&rename_dlg, "Save title");
    assert!(
        app.window().visible_dialog().is_some(),
        "empty title should show validation error"
    );
    entry.set_text("My Ruy Prep");
    click_button(&rename_dlg, "Save title");
    pump(60);
    assert!(app.window().visible_dialog().is_none());
    assert!(has_visible_label(app.window(), "My Ruy Prep"));

    // Duplicate study -> count becomes 3
    click_button_tooltip(app.window(), "Duplicate study");
    pump(60);
    assert_eq!(app.studies_count(), 3);

    // Delete study: Cancel keeps it, Delete removes it (without affecting Games table!)
    click_button_tooltip(app.window(), "Delete study");
    pump(50);
    respond_alert_dialog(&app, "cancel");
    assert_eq!(app.studies_count(), 3);

    click_button_tooltip(app.window(), "Delete study");
    pump(50);
    respond_alert_dialog(&app, "delete");
    assert_eq!(app.studies_count(), 2);

    // Verify original played game is untouched in SQLite
    assert!(store::load_game(&env.paths.database, gid).is_ok());
    let _ = study_id;
    app.close();
}

// ===========================================================================
// 5. Study Explorer (Local DB + Scope + Variations + Open Game + Masters)
// ===========================================================================

fn test_study_explorer_local_and_masters(gtk_app: &adw::Application) {
    let env = TestEnv::new("explorer");
    for pgn in [SAMPLE_RUY_PGN, SAMPLE_SICILIAN_PGN, SAMPLE_SCHOLAR_PGN] {
        let g = parse_pgn_one(pgn);
        store::import_single_game(&env.paths.database, "Club Games", &g).unwrap();
    }

    let app = env.launch(gtk_app);

    // Switch to Explorer tab by clicking the real Explorer tab button
    activate_tab(app.window(), "Explorer");
    assert_eq!(app.study_tab(), StudyTab::Explorer);

    // Wait for async local explorer search to populate starting-position continuations
    wait_until(4000, "explorer results for 3 games", || {
        app.study_explorer_total() == Some(3)
    });
    assert!(
        has_visible_label(app.window(), "e4"),
        "Explorer should show 1. e4 continuation"
    );

    // Play 1. e4 -> Explorer updates for 1. e4 (2 games with e5, 1 with c5)
    play_squares(|s| app.click_study_square(s), "e2e4");
    wait_until(4000, "explorer updated after 1. e4", || {
        has_visible_label(app.window(), "e5") && has_visible_label(app.window(), "c5")
    });

    // Switch scope to Opening ECO and back to Position, toggle Variations
    app.trigger_study_action(StudyAction::ExplorerSetScope(ExplorerScope::OpeningEco));
    pump(60);
    app.trigger_study_action(StudyAction::ExplorerToggleVariations(false));
    pump(60);
    app.trigger_study_action(StudyAction::ExplorerSetScope(ExplorerScope::Position));
    wait_until(4000, "explorer back in position scope", || {
        app.study_explorer_total() == Some(3)
    });

    // Click a matching game row in Explorer to load it into Study
    let game_btn = find_button_containing(app.window(), "alice")
        .expect("matching game button containing alice in Explorer");
    game_btn.emit_clicked();
    pump(60);
    assert!(
        app.study_game_id().is_some(),
        "clicking Explorer game should load it onto the Study board"
    );

    // Switch Explorer source to Masters and back to Local cleanly
    app.trigger_study_action(StudyAction::ExplorerSetSource(
        ExplorerSource::LichessMasters,
    ));
    pump(60);
    app.trigger_study_action(StudyAction::ExplorerSetSource(ExplorerSource::Local));
    pump(60);

    app.close();
}

// ===========================================================================
// 6. Study Engine: MultiPV, Append PV, Space Best Move, Play vs Engine
// ===========================================================================

fn test_study_engine_live_multipv_and_play_vs_engine(gtk_app: &adw::Application) {
    let env = TestEnv::new("engine");
    let mock_uci = env.write_mock_uci_engine();
    let cfg = AppConfig {
        engine_auto_detect: false,
        engine_path: Some(mock_uci),
        engine_multipv: 2,
        ..AppConfig::default()
    };
    env.write_config(&cfg);

    let app = env.launch(gtk_app);
    activate_tab(app.window(), "Engine");
    assert_eq!(app.study_tab(), StudyTab::Engine);

    // Press 'e' to enable live engine evaluation
    assert_eq!(
        app.press_key(gdk::Key::e, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert!(app.study_engine_enabled());

    wait_until(5000, "mock UCI MultiPV=2 evaluation", || {
        app.study_engine_best().as_deref() == Some("e2e4") && app.study_engine_lines_len() >= 2
    });

    // Click '+' (Append line as variation) on first PV line
    click_button_tooltip(app.window(), "Append line as variation");
    pump(50);
    assert!(
        app.study_nodes_len() > 1,
        "appending PV should add nodes to the Study game"
    );

    // Reset to start and press Space to play Stockfish's best move (e2e4)
    app.trigger_study_action(StudyAction::NewBoard);
    pump(40);
    wait_until(5000, "engine ready after NewBoard", || {
        app.study_engine_best().as_deref() == Some("e2e4")
    });
    assert_eq!(
        app.press_key(gdk::Key::space, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    pump(40);
    assert_eq!(app.study_san(), "e4", "Space should play engine best move");

    // Start Play vs Engine (White, 1600 Elo) from start position -> play e4 -> engine replies e5!
    app.trigger_study_action(StudyAction::NewBoard);
    pump(40);
    click_button(app.window(), "Play");
    pump(40);
    assert!(app.study_play_vs_engine_active());
    play_squares(|s| app.click_study_square(s), "e2e4");
    wait_until(5000, "engine auto-reply e5 in Play vs Engine", || {
        app.study_node() == 2 && app.study_san() == "e5"
    });

    // Stop Play vs Engine and disable engine
    click_button(app.window(), "Stop");
    pump(30);
    assert!(!app.study_play_vs_engine_active());
    app.press_key(gdk::Key::e, gdk::ModifierType::empty());
    assert!(!app.study_engine_enabled());

    app.close();
}

// ===========================================================================
// 7. Study Game Review & Key Moments (Saved + Live Mock Review)
// ===========================================================================

fn test_study_review_key_moments_and_live_review(gtk_app: &adw::Application) {
    let env = TestEnv::new("review");
    let mock_uci = env.write_mock_uci_engine();
    let cfg = AppConfig {
        engine_auto_detect: false,
        engine_path: Some(mock_uci),
        ..AppConfig::default()
    };
    env.write_config(&cfg);

    let (_acct_id, game_ids) = seed_chesscom_account_with_reviews(&env.paths.database);
    let reviewed_gid = game_ids[0];
    let unreviewed_game = parse_pgn_one(SAMPLE_SCHOLAR_PGN);
    let unreviewed_gid =
        store::import_single_game(&env.paths.database, "Club", &unreviewed_game).unwrap();

    let app = env.launch(gtk_app);

    // 1) Open already-reviewed game -> Review tab shows Key Moments -> click jumps to pre-move ply
    app.trigger_games_action(GamesAction::OpenGame {
        game_id: reviewed_gid,
        node: 0,
        open_review: true,
    });
    pump(80);
    assert_eq!(app.study_tab(), StudyTab::Review);
    assert!(
        app.study_review_moments_len() >= 1,
        "saved review should populate Key Moments"
    );
    assert!(
        has_visible_label(app.window(), "Blunder"),
        "Review tab should render the flagged Blunder Key Moment"
    );

    // Click the Key Moment button (contains "Blunder" or "Ba4") to jump to pre-move ply
    let moment_btn = find_button_containing(app.window(), "Blunder")
        .or_else(|| find_button_containing(app.window(), "Ba4"))
        .expect("Key Moment card button");
    moment_btn.emit_clicked();
    pump(50);
    assert!(
        app.study_node() > 0,
        "clicking Key Moment should jump to the critical ply"
    );

    // 2) Open unreviewed game -> click "Review this game" -> runs mock UCI review to completion!
    app.trigger_games_action(GamesAction::OpenGame {
        game_id: unreviewed_gid,
        node: 0,
        open_review: false,
    });
    pump(60);
    activate_tab(app.window(), "Review");
    click_button(app.window(), "Review this game");
    wait_until(8000, "live game review to complete", || {
        !app.job_is_active()
            && chess_core::personal_analysis::load(&env.paths.database, unreviewed_gid)
                .ok()
                .flatten()
                .is_some()
    });

    app.close();
}

// ===========================================================================
// 8. Games Hub: PGN Import, Pagination (>50), Filters, Batch Cap (10), Open, Delete
// ===========================================================================

fn test_games_hub_import_paginate_filter_select_open_and_delete(gtk_app: &adw::Application) {
    let env = TestEnv::new("games_list");

    // Create a 55-game PGN file (blitz + rapid + classical, White & Black) to prove pagination (>50)
    let pgn_path = env.root.join("club_60.pgn");
    let mut bulk = String::new();
    for i in 1..=55 {
        let (white, black, tc, res, eco, opening, moves) = if i % 3 == 0 {
            (
                "opponent_w",
                "alice",
                "180+2",
                "0-1",
                "B20",
                "Sicilian Defense",
                "1. e4 c5 2. Nf3 d6 3. d4 cxd4 4. Nxd4 Nf6 0-1",
            )
        } else if i % 3 == 1 {
            (
                "alice",
                "opponent_b",
                "900+10",
                "1-0",
                "C78",
                "Ruy Lopez",
                "1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 4. Ba4 Nf6 1-0",
            )
        } else {
            (
                "alice",
                "classical_foe",
                "3600+30",
                "1/2-1/2",
                "D06",
                "Queen's Gambit",
                "1. d4 d5 2. c4 e6 3. Nc3 Nf6 1/2-1/2",
            )
        };
        bulk.push_str(&format!(
            "[Event \"Round {i}\"]\n[Site \"Omarchy\"]\n[Date \"2026.10.{:02}\"]\n\
             [White \"{white}\"]\n[Black \"{black}\"]\n[Result \"{res}\"]\n\
             [ECO \"{eco}\"]\n[Opening \"{opening}\"]\n[TimeControl \"{tc}\"]\n\n{moves}\n\n",
            1 + (i % 28)
        ));
    }
    fs::write(&pgn_path, &bulk).expect("write 55-game PGN");

    let app = env.launch(gtk_app);

    // Trigger real background PGN import (exact same path as dropping a .pgn file)
    app.trigger_pgn_import(pgn_path, "Club 55".into());
    wait_until(8000, "background PGN import of 55 games", || {
        !app.job_is_active()
            && store::collections(&env.paths.database)
                .ok()
                .is_some_and(|cols| cols.iter().any(|(n, c)| n == "Club 55" && *c == 55))
    });

    // Switch to Games hub (Ctrl+3) -> page 1 shows 50 rows of 55
    app.press_key(gdk::Key::_3, gdk::ModifierType::CONTROL_MASK);
    wait_until(4000, "Games hub to load 55 games", || {
        app.games_total() == 55 && app.games_rows_len() == 50
    });

    // Paginate Next 50 games -> page 2 shows 5 rows; Previous 50 games -> back to 50
    click_button_tooltip(app.window(), "Next 50 games");
    wait_until(4000, "page 2 (5 rows)", || app.games_rows_len() == 5);
    click_button_tooltip(app.window(), "Previous 50 games");
    wait_until(4000, "page 1 (50 rows)", || app.games_rows_len() == 50);

    // Search via '/' shortcut + real SearchEntry
    assert_eq!(
        app.press_key(gdk::Key::slash, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    let search =
        find_search_entry(app.window(), "Search player or opening").expect("Games search entry");
    search.set_text("classical_foe");
    wait_until(4000, "search filter matches classical_foe", || {
        app.games_total() == 18
    });
    search.set_text("");
    wait_until(4000, "clearing search restores 55 games", || {
        app.games_total() == 55
    });

    // Multi-speed filter (Blitz + Rapid) and Clear speeds
    app.trigger_games_action(GamesAction::ToggleSpeed {
        speed: "blitz".into(),
        active: true,
    });
    wait_until(4000, "blitz filter (18 games)", || app.games_total() == 18);
    app.trigger_games_action(GamesAction::ToggleSpeed {
        speed: "rapid".into(),
        active: true,
    });
    wait_until(4000, "blitz + rapid combined (37 games)", || {
        app.games_total() == 37
    });
    app.trigger_games_action(GamesAction::ClearSpeeds);
    wait_until(4000, "clear speeds restores 55", || app.games_total() == 55);

    // Batch selection checkboxes cap at 10 games
    let checks = find_check_buttons(app.window(), "Select for batch Stockfish review");
    assert!(
        checks.len() >= 11,
        "expected at least 11 visible row checkboxes"
    );
    for cb in checks.iter().take(11) {
        cb.set_active(true);
        pump(10);
    }
    assert_eq!(
        app.games_selected_len(),
        10,
        "batch selection must cap at MAX_BATCH_SELECT (10)"
    );
    app.trigger_games_action(GamesAction::ClearSelection);
    pump(30);
    assert_eq!(app.games_selected_len(), 0);

    // Single-click a game row -> opens in Study with "← Back to Games" -> click back returns to Games
    let first_game_btn =
        find_button_containing(app.window(), "alice").expect("clickable game row containing alice");
    first_game_btn.emit_clicked();
    pump(80);
    assert_eq!(app.current_hub(), Hub::Study);
    assert_eq!(app.study_back_label().as_deref(), Some("Back to Games"));
    click_button(app.window(), "← Back to Games");
    pump(60);
    assert_eq!(app.current_hub(), Hub::Games);

    // Delete a game -> real AlertDialog confirmation -> count drops from 55 to 54
    let first_id = store::search(
        &env.paths.database,
        &store::Filters {
            collection: "Club 55".into(),
            ..store::Filters::default()
        },
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap()
    .games[0]
        .id;
    app.trigger_games_action(GamesAction::DeleteGame(first_id));
    pump(50);
    respond_alert_dialog(&app, "delete");
    wait_until(4000, "games count drops to 54 after delete", || {
        app.games_total() == 54
    });

    app.close();
}

// ===========================================================================
// 9. Games Hub: Overview, Openings, Insights (Jump to Review), Scout & Dialogs
// ===========================================================================

fn test_games_overview_openings_insights_scout_and_dialogs(gtk_app: &adw::Application) {
    let env = TestEnv::new("games_analytics");
    seed_chesscom_account_with_reviews(&env.paths.database);

    let app = env.launch(gtk_app);
    app.press_key(gdk::Key::_3, gdk::ModifierType::CONTROL_MASK);
    wait_until(4000, "Games hub loads 5 seeded Chess.com games", || {
        app.games_total() == 5
    });

    // 1) Overview tab: 4 KPIs + chart mode switcher + breakdown drilldown into Games
    activate_toggle(app.window(), "Overview", true);
    assert_eq!(app.games_tab(), GamesTab::Overview);
    wait_until(4000, "Overview stats load", || app.games_has_stats());
    assert!(has_visible_label(app.window(), "GAMES"));
    assert!(has_visible_label(app.window(), "SCORE"));

    app.trigger_games_action(GamesAction::SetChartMode(OverviewChartMode::Accuracy));
    pump(30);
    app.trigger_games_action(GamesAction::SetChartMode(OverviewChartMode::Activity));
    pump(30);
    app.trigger_games_action(GamesAction::SetChartMode(OverviewChartMode::Rating));
    pump(30);

    // Click a time-control breakdown row ("Rapid") -> drills down into filtered Games tab!
    let rapid_btn =
        find_button_containing(app.window(), "Rapid").expect("clickable Rapid breakdown row");
    rapid_btn.emit_clicked();
    wait_until(
        4000,
        "breakdown drilldown switches to Games filtered to Rapid",
        || app.games_tab() == GamesTab::Games && app.games_total() == 3,
    );
    app.trigger_games_action(GamesAction::ClearAllFilters);
    wait_until(4000, "clear filters restores 5 games", || {
        app.games_total() == 5
    });

    // 2) Openings tab: toggle Exact line / By family + click opening row to filter Games
    activate_toggle(app.window(), "Openings", true);
    assert_eq!(app.games_tab(), GamesTab::Openings);
    wait_until(4000, "Openings table populates", || {
        has_visible_label(app.window(), "Ruy Lopez")
    });
    activate_toggle(app.window(), "Exact line", true);
    pump(40);
    activate_toggle(app.window(), "By family", true);
    pump(40);

    // 3) Insights tab: Opening Strength + Recurring Mistakes -> click example jumps to Study Review!
    activate_toggle(app.window(), "Insights", true);
    assert_eq!(app.games_tab(), GamesTab::Insights);
    wait_until(5000, "Insights computation finishes", || {
        app.games_has_insights()
    });
    assert!(
        has_visible_label(app.window(), "Opening Strength"),
        "Insights should render Opening Strength section"
    );
    assert!(
        app.games_insights_mistakes_len() >= 1,
        "5 identical reviewed games with 4. Ba4? should produce at least 1 recurring mistake"
    );
    // Click one of the recurring mistake example buttons (contains "vs opponent" or "opponent")
    let ex_btn = find_button_containing(app.window(), "opponent")
        .expect("clickable recurring-mistake example button");
    ex_btn.emit_clicked();
    pump(80);
    assert_eq!(app.current_hub(), Hub::Study);
    assert_eq!(app.study_tab(), StudyTab::Review);
    assert_eq!(
        app.study_node(),
        6,
        "clicking Insights mistake must jump to exact pre-move ply (node 6 before 4. Ba4)"
    );

    // 4) Return to Games -> Scout tab -> create New scout report -> snapshot loads
    click_button(app.window(), "← Back to Games");
    pump(50);
    activate_toggle(app.window(), "Scout", true);
    assert_eq!(app.games_tab(), GamesTab::Scout);
    click_button(app.window(), "New scout report");
    wait_until(5000, "Scout report created and loaded", || {
        app.games_scout_reports_len() >= 1 && app.games_scout_loaded()
    });

    // 5) Chess.com Accounts dialog opens showing linked 'alice' account & alias editor
    click_button(app.window(), "Accounts");
    pump(50);
    let accts_dlg = dialog_widget(&app);
    assert_eq!(accts_dlg.title(), "Chess.com Accounts");
    assert!(has_visible_label(&accts_dlg, "alice"));
    accts_dlg.force_close();
    pump(40);

    // 6) Pull Lichess Masters dialog opens & disables Download when all 4 speeds unchecked
    click_button(app.window(), "Masters");
    pump(50);
    let masters_dlg = dialog_widget(&app);
    assert_eq!(masters_dlg.title(), "Pull Lichess Masters");
    let dl_btn = find_button_by_label(&masters_dlg, "Download & index").expect("Download & index");
    assert!(dl_btn.is_sensitive());
    activate_toggle(&masters_dlg, "Classical", false);
    activate_toggle(&masters_dlg, "Rapid", false);
    assert!(
        !dl_btn.is_sensitive(),
        "Download & index must disable when zero time controls are selected"
    );
    masters_dlg.force_close();
    pump(40);

    app.close();
}

// ===========================================================================
// 10. Train -> Gym: Blunder Avoidance Focus Mode, Reveal, Arrows, Replay, Study
// ===========================================================================

fn test_train_gym_blunder_avoidance_flow(gtk_app: &adw::Application) {
    let env = TestEnv::new("train_gym");
    seed_chesscom_account_with_reviews(&env.paths.database);

    let app = env.launch(gtk_app);
    app.press_key(gdk::Key::_4, gdk::ModifierType::CONTROL_MASK);
    pump(100);
    assert_eq!(app.current_hub(), Hub::Train);
    assert_eq!(app.train_tab(), TrainTab::Gym);
    assert!(
        has_visible_label(app.window(), "BLUNDER AVOIDANCE"),
        "Gym home should render Blunder Avoidance card"
    );

    // Start Blunder Avoidance exercise
    click_button(app.window(), "Practise blunders");
    pump(80);
    let (mode, state, _) = app
        .train_gym_state()
        .expect("active Gym attempt after clicking Practise blunders");
    assert_eq!(mode, "avoidance");
    assert_eq!(state, "choosing");
    assert!(
        !app.train_gym_eval_bar_shown(),
        "Gym focus mode must hide eval bar while choosing"
    );

    // Open in Study before revealing -> hidden moves stripped & Back to Gym shown
    click_button(app.window(), "Open in Study");
    pump(60);
    assert_eq!(app.current_hub(), Hub::Study);
    assert_eq!(app.study_back_label().as_deref(), Some("Back to Gym"));
    click_button(app.window(), "← Back to Gym");
    pump(60);
    assert_eq!(app.current_hub(), Hub::Train);

    // Reveal solution -> state becomes complete -> step solution with Left/Right arrows!
    click_button(app.window(), "Reveal");
    pump(60);
    let (_, state_after, _) = app.train_gym_state().unwrap();
    assert_eq!(state_after, "complete");

    assert_eq!(
        app.press_key(gdk::Key::Home, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    pump(30);
    let (_, _, sol_start) = app.train_gym_state().unwrap();
    assert_eq!(
        app.press_key(gdk::Key::Right, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    pump(30);
    let (_, _, sol_next) = app.train_gym_state().unwrap();
    assert_ne!(sol_start, sol_next, "Right Arrow should step Gym solution");
    assert_eq!(
        app.press_key(gdk::Key::Left, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    pump(30);
    assert_eq!(
        app.train_gym_state().unwrap().2,
        sol_start,
        "Left Arrow should step Gym solution backward"
    );

    // Unscored Replay resets attempt to choosing without corrupting stats
    click_button(app.window(), "Replay");
    pump(60);
    assert_eq!(app.train_gym_state().unwrap().1, "choosing");

    // Exit back to Gym home
    click_button(app.window(), "← Home");
    pump(50);
    assert!(app.train_gym_state().is_none());

    app.close();
}

// ===========================================================================
// 11. Train -> Lichess Puzzles: Offline Pack, Wrong Move, Hint, Multi-Move Solve,
//     Rating Update, Arrows, Open in Study, Reset Rating Dialog
// ===========================================================================

fn test_train_lichess_puzzles_offline_full_flow(gtk_app: &adw::Application) {
    let env = TestEnv::new("train_puzzles");
    seed_offline_puzzles(&env.paths.database);

    let app = env.launch(gtk_app);
    app.press_key(gdk::Key::_4, gdk::ModifierType::CONTROL_MASK);
    pump(80);
    activate_toggle(app.window(), "Puzzles", true);
    assert_eq!(app.train_tab(), TrainTab::Puzzles);

    // Switch to Offline pack source and Rated mode, filter to backRankMate -> loads TEST_P2
    app.trigger_train_action(TrainAction::PuzzleSetSource(PuzzleSource::Offline));
    app.trigger_train_action(TrainAction::PuzzleSetMode(PuzzleMode::Adaptive));
    app.trigger_train_action(TrainAction::PuzzleToggleTheme {
        theme: "backRankMate".into(),
        active: true,
    });
    wait_until(4000, "offline puzzle TEST_P2 loaded", || {
        app.train_puzzle_summary()
            .is_some_and(|(id, done, _, _)| id == "TEST_P2" && !done)
    });

    // 1) Play a wrong move (g1f1) -> mistake feedback shown
    play_squares(|s| app.click_puzzle_square(s), "g1f1");
    pump(40);
    assert!(
        !app.train_puzzle_summary().unwrap().1,
        "wrong move must not mark puzzle complete"
    );

    // Click Try again to retry same puzzle cleanly, then test Hint + full multi-move solve:
    // 1. Re8+ (auto-plays Rxe8) 2. Rxe8#
    click_button(app.window(), "Try again");
    pump(40);
    click_button(app.window(), "Hint");
    pump(30);
    assert_eq!(app.train_puzzle_next_uci().as_deref(), Some("e2e8"));
    play_squares(|s| app.click_puzzle_square(s), "e2e8");
    // Opponent auto-reply (b8e8) advances cursor to 2 -> expect e1e8!
    wait_until(2000, "opponent reply b8e8 auto-played", || {
        app.train_puzzle_next_uci().as_deref() == Some("e1e8")
    });
    play_squares(|s| app.click_puzzle_square(s), "e1e8");
    pump(60);
    let (_id, complete, _cursor, _sol) = app.train_puzzle_summary().unwrap();
    assert!(complete, "playing final mate move should complete puzzle");

    // Step completed puzzle solution with Left / Right arrows!
    assert_eq!(
        app.press_key(gdk::Key::Left, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    pump(30);
    let after_left = app.train_puzzle_summary().unwrap().3;
    assert_eq!(
        app.press_key(gdk::Key::Right, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    pump(30);
    let after_right = app.train_puzzle_summary().unwrap().3;
    assert!(after_right > after_left);

    // Open in Study -> Back to Puzzles
    click_button(app.window(), "Open in Study");
    pump(60);
    assert_eq!(app.current_hub(), Hub::Study);
    assert_eq!(app.study_back_label().as_deref(), Some("Back to Puzzles"));
    click_button(app.window(), "← Back to Puzzles");
    pump(60);

    // Load second puzzle (clear theme filter + click Next puzzle -> TEST_P1 mate in 1) cleanly without hint -> rating & solved increase!
    let (_r0, solved0, _streak0) = app.train_puzzle_rating();
    app.trigger_train_action(TrainAction::PuzzleClearThemes);
    pump(40);
    click_button(app.window(), "Next puzzle →");
    wait_until(4000, "puzzle TEST_P1 loaded", || {
        app.train_puzzle_summary()
            .is_some_and(|(id, done, _, _)| id == "TEST_P1" && !done)
    });
    play_squares(|s| app.click_puzzle_square(s), "h5f7");
    pump(60);
    assert!(app.train_puzzle_summary().unwrap().1);
    let (_r1, solved1, streak1) = app.train_puzzle_rating();
    assert!(
        solved1 > solved0,
        "clean solve should increment solved count"
    );
    assert!(streak1 >= 1, "clean solve should increment streak");

    // Open Offline Pack dialog -> click Reset Rating -> confirm AlertDialog -> resets to 1500
    click_button(app.window(), "Offline Pack");
    pump(50);
    let pack_dlg = dialog_widget(&app);
    assert_eq!(pack_dlg.title(), "Offline Lichess Puzzle Pack");
    assert!(has_visible_label(&pack_dlg, "Stored offline: 2 puzzles"));
    click_button(&pack_dlg, "Reset Rating");
    pump(50);
    respond_alert_dialog(&app, "reset");
    pump(60);
    assert_eq!(app.train_puzzle_rating(), (1500, 0, 0));

    app.close();
}

// ===========================================================================
// 12. Train -> Guess the Move: Picker, Play/Undo/Note/Reveal, Restart Resume, History
// ===========================================================================

fn test_train_guess_the_move_restart_and_history(gtk_app: &adw::Application) {
    let env = TestEnv::new("guess_move");
    let mock_uci = env.write_mock_uci_engine();
    let cfg = AppConfig {
        engine_auto_detect: false,
        engine_path: Some(mock_uci),
        guess_think_seconds: 0,
        ..AppConfig::default()
    };
    env.write_config(&cfg);

    let g = parse_pgn_one(SAMPLE_RUY_PGN);
    let gid = store::import_single_game(&env.paths.database, "Master Games", &g).unwrap();

    let app = env.launch(gtk_app);
    app.press_key(gdk::Key::_4, gdk::ModifierType::CONTROL_MASK);
    pump(80);
    activate_toggle(app.window(), "Guess the Move", true);
    assert_eq!(app.train_tab(), TrainTab::GuessMove);

    // Exercise picker position mini-board filter, then reset it so we start from move 1
    activate_toggle(app.window(), "Filter by position", true);
    play_squares(|s| app.click_picker_square(s), "e2e4");
    pump(60);
    app.trigger_train_action(TrainAction::PickerPositionReset);
    pump(30);
    activate_toggle(app.window(), "Filter by position", false);

    // Start Guess the Move on the seeded game as White from move 1 with 0s timer
    app.trigger_train_action(TrainAction::PickerSetSide("white".into()));
    app.trigger_train_action(TrainAction::PickerSetStartMove(1));
    app.trigger_train_action(TrainAction::PickerSetSeconds(0));
    app.trigger_train_action(TrainAction::MasterStartGame {
        game_id: gid,
        node: 0,
    });
    pump(60);
    assert_eq!(app.train_master_phase(), Some(("choosing".into(), 0, 0)));

    // Play a candidate move on master_board -> Explaining phase -> Take back -> play expected move
    play_squares(|s| app.click_master_square(s), "d2d4");
    pump(40);
    assert_eq!(app.train_master_phase(), Some(("explaining".into(), 0, 0)));
    click_button(app.window(), "Change move");
    pump(40);
    assert_eq!(app.train_master_phase(), Some(("choosing".into(), 0, 0)));

    let expected = app
        .train_master_expected_uci()
        .expect("expected master UCI");
    assert_eq!(expected, "e2e4");
    play_squares(|s| app.click_master_square(s), &expected);
    pump(40);
    assert_eq!(app.train_master_phase(), Some(("explaining".into(), 0, 0)));

    // Type explanation note into real TextView
    let note_tv = find_text_view(app.window()).expect("Guess the Move explanation TextView");
    note_tv.buffer().set_text("Claims the center immediately");
    pump(40);

    // Reveal master move -> mock UCI evaluates -> Revealed phase with 1 entry persisted in SQLite!
    click_button(app.window(), "Reveal master move");
    wait_until(
        5000,
        "Guess the Move reveal completes into Revealed",
        || app.train_master_phase() == Some(("revealed".into(), 0, 1)),
    );

    // Close app completely and relaunch a brand-new window -> Resume saved session!
    app.close();
    pump(60);
    let app2 = env.launch(gtk_app);
    app2.press_key(gdk::Key::_4, gdk::ModifierType::CONTROL_MASK);
    pump(80);
    activate_toggle(app2.window(), "Guess the Move", true);
    pump(60);
    assert!(
        app2.train_has_resumable_master(),
        "SQLite persisted Guess the Move session must be resumable after app restart"
    );
    click_button(app2.window(), "Resume session");
    pump(60);
    assert_eq!(app2.train_master_phase(), Some(("revealed".into(), 0, 1)));

    // Advance Next move (skips opponent's 1... e5 to White's next prompt at cursor 2)
    // -> Save to History -> inspect in History tab -> Delete with AlertDialog
    click_button(app2.window(), "Next move →");
    pump(40);
    assert_eq!(app2.train_master_phase().unwrap().1, 2);
    click_button(app2.window(), "Save to History");
    pump(80);
    assert_eq!(app2.train_tab(), TrainTab::History);
    assert_eq!(app2.train_history_len(), 1);
    assert!(
        has_visible_label(app2.window(), "Claims the center immediately"),
        "History view should display the saved explanation note"
    );

    click_button_tooltip(app2.window(), "Delete session");
    pump(60);
    assert_eq!(app2.train_history_len(), 0);
    assert!(
        app2.recent_toasts()
            .iter()
            .any(|t| t.contains("Deleted training session")),
        "deleting history item should show toast"
    );

    app2.close();
}

// ===========================================================================
// 13. Repertoire: Create Chapter, Browse Arrows, Study Auto-Save, Drill & Mastery Persistence
// ===========================================================================

fn test_repertoire_chapters_study_autosave_and_drill(gtk_app: &adw::Application) {
    let env = TestEnv::new("repertoire");
    let app = env.launch(gtk_app);

    // Switch to Repertoire hub (Ctrl+5)
    app.press_key(gdk::Key::_5, gdk::ModifierType::CONTROL_MASK);
    pump(80);
    assert_eq!(app.current_hub(), Hub::Repertoire);
    assert_eq!(app.repertoire_chapters_len(), 0);

    // Click "New" -> fill real Chapter Editor dialog -> Save
    click_button(app.window(), "New");
    pump(50);
    let dlg = dialog_widget(&app);
    let title_entry = find_entry_by_placeholder(&dlg, "Chapter title").expect("chapter title");
    title_entry.set_text("Italian Game");
    let pgn_tv = find_text_view(&dlg).expect("chapter PGN TextView");
    pgn_tv.buffer().set_text("1. e4 e5 2. Nf3 Nc6 3. Bc4 Bc5 *");
    click_button(&dlg, "Create chapter");
    pump(80);
    assert!(app.window().visible_dialog().is_none());
    assert_eq!(app.repertoire_chapters_len(), 1);
    assert!(has_visible_label(app.window(), "Italian Game"));

    // Browse chapter using Right / Left / End / Home keyboard arrows!
    assert_eq!(app.repertoire_current_node(), 0);
    assert_eq!(
        app.press_key(gdk::Key::Right, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(app.repertoire_current_node(), 1);
    assert_eq!(
        app.press_key(gdk::Key::End, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(app.repertoire_current_node(), 6);
    assert_eq!(
        app.press_key(gdk::Key::Left, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(app.repertoire_current_node(), 5);
    assert_eq!(
        app.press_key(gdk::Key::Home, gdk::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(app.repertoire_current_node(), 0);

    // Click "Study" -> add comment -> auto-saves back to chapter in SQLite!
    click_button(app.window(), "Study");
    pump(60);
    assert_eq!(app.current_hub(), Hub::Study);
    assert_eq!(
        app.study_back_label().as_deref(),
        Some("Back to Repertoire")
    );
    app.press_key(gdk::Key::Right, gdk::ModifierType::empty());
    let comment_tv = find_text_view(app.window()).expect("Study comment view");
    comment_tv.buffer().set_text("Main Italian move order");
    pump(50);
    app.flush_pending_saves();
    let chapters_saved = store::chapters(&env.paths.database).unwrap();
    assert!(
        chapters_saved[0].pgn.contains("Main Italian move order"),
        "Study edit on a Repertoire chapter must auto-save back to chapter PGN"
    );

    // Return to Repertoire and complete a full Drill (wrong move + Hint + correct moves + auto-reply!)
    click_button(app.window(), "← Back to Repertoire");
    pump(60);
    assert_eq!(app.current_hub(), Hub::Repertoire);
    click_button(app.window(), "Practise all");
    pump(60);
    let (cursor0, total, done0, exp0) = app
        .repertoire_drill_state()
        .expect("active repertoire drill");
    assert_eq!((cursor0, total, done0), (0, 3, false));
    assert_eq!(exp0.as_deref(), Some("e2e4"));

    // Click Hint, then test wrong move feedback (does not advance cursor),
    // then solve all 3 White prompts (1. e4, 2. Nf3, 3. Bc4); opponent auto-replies!
    click_button(app.window(), "Hint");
    pump(30);
    play_squares(|s| app.click_repertoire_square(s), "d2d4");
    pump(40);
    assert_eq!(app.repertoire_drill_state().unwrap().0, 0);
    for expected in ["e2e4", "g1f3", "f1c4"] {
        wait_until(2000, &format!("drill prompt expects {expected}"), || {
            app.repertoire_drill_state().and_then(|d| d.3).as_deref() == Some(expected)
        });
        play_squares(|s| app.click_repertoire_square(s), expected);
        pump(350); // allow opponent auto-reply delay
    }
    wait_until(2000, "repertoire drill completes", || {
        app.repertoire_drill_state().is_some_and(|d| d.2)
    });
    click_button(app.window(), "Exit drill");
    pump(50);

    // Verify mastery progress persisted in SQLite across an app restart!
    let ch_id = store::chapters(&env.paths.database).unwrap()[0].id;
    let prog = store::chapter_progress(&env.paths.database, ch_id, None).unwrap();
    assert_eq!(
        prog.len(),
        3,
        "all 3 drilled positions must persist in repertoire_progress"
    );

    app.close();
    pump(40);
    let app2 = env.launch(gtk_app);
    app2.press_key(gdk::Key::_5, gdk::ModifierType::CONTROL_MASK);
    pump(80);
    assert_eq!(app2.repertoire_chapters_len(), 1);
    // Delete chapter via AlertDialog confirmation
    click_button_tooltip(app2.window(), "Delete chapter");
    pump(50);
    respond_alert_dialog(&app2, "delete");
    pump(60);
    assert_eq!(app2.repertoire_chapters_len(), 0);

    app2.close();
}

// ===========================================================================
// 14. Real Stockfish Smoke Flow (runs whenever Stockfish is installed locally)
// ===========================================================================

fn test_real_stockfish_eval_and_review_smoke(gtk_app: &adw::Application) {
    let Some(sf) = AppConfig::default().effective_engine_path() else {
        eprintln!("  (skipping real Stockfish smoke: no stockfish binary detected)");
        return;
    };
    let env = TestEnv::new("real_stockfish");
    let cfg = AppConfig {
        engine_auto_detect: false,
        engine_path: Some(sf),
        engine_multipv: 2,
        engine_nodes: 25_000,
        ..AppConfig::default()
    };
    env.write_config(&cfg);

    let g = parse_pgn_one(SAMPLE_SCHOLAR_PGN);
    let gid = store::import_single_game(&env.paths.database, "Smoke", &g).unwrap();

    let app = env.launch(gtk_app);
    // Live Stockfish eval in Study
    app.press_key(gdk::Key::e, gdk::ModifierType::empty());
    wait_until(10_000, "real Stockfish MultiPV=2 result", || {
        app.study_engine_best().is_some() && app.study_engine_lines_len() >= 2
    });
    app.press_key(gdk::Key::e, gdk::ModifierType::empty());

    // Real Stockfish single-game Review on 7-ply Scholar's Mate
    app.trigger_games_action(GamesAction::OpenGame {
        game_id: gid,
        node: 0,
        open_review: false,
    });
    pump(60);
    activate_tab(app.window(), "Review");
    click_button(app.window(), "Review this game");
    wait_until(20_000, "real Stockfish game review to finish", || {
        !app.job_is_active() && app.study_review_moments_len() >= 1
    });

    app.close();
}

// ---------------------------------------------------------------------------
// Single-threaded main-thread test harness (Cargo `--list` & filter compatible)
// ---------------------------------------------------------------------------

type TestFn = fn(&adw::Application);

const TESTS: &[(&str, TestFn)] = &[
    (
        "shell_hubs_palette_shortcuts_preferences_and_breakpoints",
        test_shell_hubs_palette_shortcuts_preferences_and_breakpoints,
    ),
    (
        "keyboard_left_arrow_never_stuck_and_respects_typing",
        test_keyboard_left_arrow_never_stuck_and_respects_typing,
    ),
    (
        "study_moves_promotion_fen_comments_nags_and_annotations",
        test_study_moves_promotion_fen_comments_nags_and_annotations,
    ),
    (
        "studies_hub_full_lifecycle",
        test_studies_hub_full_lifecycle,
    ),
    (
        "study_explorer_local_and_masters",
        test_study_explorer_local_and_masters,
    ),
    (
        "study_engine_live_multipv_and_play_vs_engine",
        test_study_engine_live_multipv_and_play_vs_engine,
    ),
    (
        "study_review_key_moments_and_live_review",
        test_study_review_key_moments_and_live_review,
    ),
    (
        "games_hub_import_paginate_filter_select_open_and_delete",
        test_games_hub_import_paginate_filter_select_open_and_delete,
    ),
    (
        "games_overview_openings_insights_scout_and_dialogs",
        test_games_overview_openings_insights_scout_and_dialogs,
    ),
    (
        "train_gym_blunder_avoidance_flow",
        test_train_gym_blunder_avoidance_flow,
    ),
    (
        "train_lichess_puzzles_offline_full_flow",
        test_train_lichess_puzzles_offline_full_flow,
    ),
    (
        "train_guess_the_move_restart_and_history",
        test_train_guess_the_move_restart_and_history,
    ),
    (
        "repertoire_chapters_study_autosave_and_drill",
        test_repertoire_chapters_study_autosave_and_drill,
    ),
    (
        "real_stockfish_eval_and_review_smoke",
        test_real_stockfish_eval_and_review_smoke,
    ),
];

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let list_only = args.iter().any(|a| a == "--list");
    let exact = args.iter().any(|a| a == "--exact");
    let filters: Vec<&str> = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .map(String::as_str)
        .collect();

    let selected: Vec<(&str, TestFn)> = TESTS
        .iter()
        .copied()
        .filter(|(name, _)| {
            if filters.is_empty() {
                true
            } else if exact {
                filters.iter().any(|f| name == f)
            } else {
                filters.iter().any(|f| name.contains(f))
            }
        })
        .collect();

    if list_only {
        for (name, _) in &selected {
            println!("{name}: test");
        }
        return;
    }

    let _display = HeadlessDisplay::start();
    adw::init().expect("initialize GTK 4 + Libadwaita on headless Broadway display");

    let gtk_app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    gtk_app
        .register(gio::Cancellable::NONE)
        .expect("register test AdwApplication");

    println!("\nrunning {} in-app user flow tests", selected.len());
    let mut passed = 0usize;
    let mut failed: Vec<&str> = Vec::new();
    let started = Instant::now();

    for (name, func) in selected {
        let res = panic::catch_unwind(AssertUnwindSafe(|| func(&gtk_app)));
        pump(30);
        match res {
            Ok(()) => {
                println!("test {name} ... ok");
                passed += 1;
            }
            Err(_) => {
                println!("test {name} ... FAILED");
                failed.push(name);
            }
        }
    }

    let elapsed = started.elapsed().as_secs_f64();
    if failed.is_empty() {
        println!("\ntest result: ok. {passed} passed; 0 failed; finished in {elapsed:.2}s\n");
    } else {
        eprintln!(
            "\nfailures:\n{}\n\ntest result: FAILED. {passed} passed; {} failed; finished in {elapsed:.2}s\n",
            failed
                .iter()
                .map(|f| format!("    {f}"))
                .collect::<Vec<_>>()
                .join("\n"),
            failed.len()
        );
        std::process::exit(1);
    }
}
