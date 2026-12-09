//! Lichess Puzzles client, offline CC0 puzzle pack streamer
//! (`database.lichess.org/lichess_db_puzzle.csv.zst`), local SQLite storage,
//! adaptive rating progression, and Study export helper.

use crate::{
    chess::{self, Game},
    lichess::{USER_AGENT, check_http_status, curl_get_text, find_curl, find_zstd},
    store,
};
use chrono::DateTime;
use rusqlite::{OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::{
    collections::HashSet,
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const DAILY_URL: &str = "https://lichess.org/api/puzzle/daily";
const NEXT_URL: &str = "https://lichess.org/api/puzzle/next";
const BATCH_URL: &str = "https://lichess.org/api/puzzle/batch";
const PUZZLE_DB_URL: &str = "https://database.lichess.org/lichess_db_puzzle.csv.zst";
const PROFILE_SETTING_KEY: &str = "lichess_puzzle_profile";

/// Curated Lichess puzzle themes grouped by category `(key, label, group)`.
pub const PUZZLE_THEMES: &[(&str, &str, &str)] = &[
    // Tactical motifs
    ("fork", "Fork", "Tactics"),
    ("pin", "Pin", "Tactics"),
    ("skewer", "Skewer", "Tactics"),
    ("discoveredAttack", "Discovered attack", "Tactics"),
    ("doubleCheck", "Double check", "Tactics"),
    ("deflection", "Deflection", "Tactics"),
    ("attraction", "Attraction", "Tactics"),
    ("clearance", "Clearance", "Tactics"),
    ("interference", "Interference", "Tactics"),
    ("xRayAttack", "X-ray attack", "Tactics"),
    ("hangingPiece", "Hanging piece", "Tactics"),
    ("trappedPiece", "Trapped piece", "Tactics"),
    ("sacrifice", "Sacrifice", "Tactics"),
    ("quietMove", "Quiet move", "Tactics"),
    ("zugzwang", "Zugzwang", "Tactics"),
    ("promotion", "Promotion", "Tactics"),
    ("defensiveMove", "Defensive move", "Tactics"),
    // Checkmates
    ("mateIn1", "Mate in 1", "Checkmate"),
    ("mateIn2", "Mate in 2", "Checkmate"),
    ("mateIn3", "Mate in 3", "Checkmate"),
    ("backRankMate", "Back rank mate", "Checkmate"),
    ("smotheredMate", "Smothered mate", "Checkmate"),
    // Phases
    ("opening", "Opening", "Phase"),
    ("middlegame", "Middlegame", "Phase"),
    ("endgame", "Endgame", "Phase"),
];

/// Formats a Lichess theme identifier (`discoveredAttack`, `mateIn2`, etc.) for display.
pub fn theme_label(key: &str) -> String {
    if let Some((_, label, _)) = PUZZLE_THEMES.iter().find(|(k, _, _)| *k == key) {
        return (*label).to_string();
    }
    let mut out = String::new();
    for (i, ch) in key.chars().enumerate() {
        if i == 0 {
            out.extend(ch.to_uppercase());
        } else if ch.is_uppercase() || (ch.is_ascii_digit() && !out.ends_with(' ')) {
            out.push(' ');
            out.extend(ch.to_lowercase());
        } else if ch == '_' || ch == '-' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Puzzle {
    pub id: String,
    /// Position AFTER the opponent's setup blunder move (solver to move).
    pub fen: String,
    /// Opponent's setup move in UCI (highlighted on the board).
    pub last_move: String,
    /// UCI solution sequence: even indices = solver moves, odd indices = opponent replies.
    pub solution: Vec<String>,
    pub rating: i64,
    pub popularity: i64,
    pub plays: i64,
    pub themes: Vec<String>,
    pub opening_tags: Vec<String>,
    pub game_url: String,
    /// Optional PGN up to the starting position (present for live API puzzles).
    pub pgn: String,
    /// `YYYY-MM-DD` UTC if fetched as Lichess Daily Puzzle.
    pub daily_date: Option<String>,
}

impl Puzzle {
    /// Returns `"white"` or `"black"` for the side to move at the puzzle start.
    pub fn solver_side(&self) -> &'static str {
        if self.fen.split_whitespace().nth(1) == Some("b") {
            "black"
        } else {
            "white"
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PuzzleProfile {
    pub rating: f64,
    pub rd: f64,
    pub solved: u64,
    pub failed: u64,
    pub streak: u64,
    pub best_streak: u64,
    pub daily_solved_date: Option<String>,
}

impl Default for PuzzleProfile {
    fn default() -> Self {
        Self {
            rating: 1500.0,
            rd: 200.0,
            solved: 0,
            failed: 0,
            streak: 0,
            best_streak: 0,
            daily_solved_date: None,
        }
    }
}

impl PuzzleProfile {
    pub fn rounded_rating(&self) -> i64 {
        self.rating.round() as i64
    }

    pub fn total_attempts(&self) -> u64 {
        self.solved.saturating_add(self.failed)
    }

    pub fn is_daily_solved_today(&self) -> bool {
        self.daily_solved_date.as_deref() == Some(today_utc().as_str())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PuzzlePackStats {
    pub total: u64,
    pub min_rating: Option<i64>,
    pub max_rating: Option<i64>,
    pub attempted: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PuzzleQuery {
    pub adaptive: bool,
    pub min_rating: Option<i64>,
    pub max_rating: Option<i64>,
    pub themes: Vec<String>,
    pub exclude_ids: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PuzzleImportProgress {
    pub scanned: u64,
    pub imported: u64,
    pub duplicates: u64,
    pub target: usize,
    pub cancelled: bool,
}

pub fn today_utc() -> String {
    DateTime::from_timestamp(now_unix(), 0)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "1970-01-01".into())
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Applies an Elo/Glicko-lite update to `profile` for a puzzle attempt.
/// Returns the integer rating delta (`0` when `rated == false`).
pub fn apply_rating_update(
    profile: &mut PuzzleProfile,
    puzzle_rating: i64,
    solved: bool,
    rated: bool,
    daily_date: Option<&str>,
) -> i64 {
    if solved {
        profile.solved = profile.solved.saturating_add(1);
        profile.streak = profile.streak.saturating_add(1);
        profile.best_streak = profile.best_streak.max(profile.streak);
        if let Some(d) = daily_date {
            profile.daily_solved_date = Some(d.to_string());
        }
    } else {
        profile.failed = profile.failed.saturating_add(1);
        profile.streak = 0;
    }

    if !rated {
        return 0;
    }

    let before = profile.rounded_rating();
    let expected = 1.0 / (1.0 + 10_f64.powf((puzzle_rating as f64 - profile.rating) / 400.0));
    let k = (profile.rd * 0.25).clamp(16.0, 64.0);
    let actual = if solved { 1.0 } else { 0.0 };
    profile.rating = (profile.rating + k * (actual - expected)).clamp(400.0, 3200.0);
    profile.rd = (profile.rd * 0.94).max(45.0);
    let after = profile.rounded_rating();
    after - before
}

/// Fetches today's official Lichess Daily Puzzle (zero auth required).
pub fn fetch_daily_puzzle(token: Option<&str>, cancel: &AtomicBool) -> Result<Puzzle, String> {
    let (status, body) = curl_get_text(
        DAILY_URL,
        "application/json",
        token,
        Duration::from_secs(20),
        2 * 1024 * 1024,
        cancel,
    )?;
    check_http_status(status, &body, "Lichess Daily Puzzle")?;
    let today = today_utc();
    parse_api_puzzle(&body, Some(&today))
}

/// Fetches a live puzzle from Lichess API matching optional themes and target rating.
pub fn fetch_live_puzzle(
    themes: &[String],
    target_rating: i64,
    base_rating: i64,
    seed: usize,
    token: Option<&str>,
    cancel: &AtomicBool,
) -> Result<Puzzle, String> {
    let angle = if themes.is_empty() {
        "mix"
    } else {
        themes[seed % themes.len()].as_str()
    };
    let difficulty = difficulty_for_target(target_rating, base_rating);
    let url = format!("{NEXT_URL}?angle={angle}&difficulty={difficulty}");
    let (status, body) = curl_get_text(
        &url,
        "application/json",
        token,
        Duration::from_secs(20),
        2 * 1024 * 1024,
        cancel,
    )?;
    if status == 200
        && let Ok(puzzle) = parse_api_puzzle(&body, None)
    {
        return Ok(puzzle);
    }

    // Fallback to batch endpoint if `/next` fails or returns an unsupported angle/difficulty combo.
    let batch_url = format!("{BATCH_URL}/{angle}?nb=1&difficulty={difficulty}");
    let (b_status, b_body) = curl_get_text(
        &batch_url,
        "application/json",
        token,
        Duration::from_secs(20),
        2 * 1024 * 1024,
        cancel,
    )?;
    check_http_status(b_status, &b_body, "Lichess Puzzles API")?;
    parse_api_batch_first(&b_body)
}

fn difficulty_for_target(target: i64, base: i64) -> &'static str {
    let diff = target - base;
    if diff <= -450 {
        "easiest"
    } else if diff <= -175 {
        "easier"
    } else if diff >= 450 {
        "hardest"
    } else if diff >= 175 {
        "harder"
    } else {
        "normal"
    }
}

/// Parses a single Lichess `/api/puzzle/daily` or `/api/puzzle/next` JSON payload.
pub fn parse_api_puzzle(raw: &str, daily_date: Option<&str>) -> Result<Puzzle, String> {
    let v: Json = serde_json::from_str(raw).map_err(|e| format!("Invalid puzzle JSON: {e}"))?;
    parse_api_puzzle_value(&v, daily_date)
}

fn parse_api_batch_first(raw: &str) -> Result<Puzzle, String> {
    let v: Json = serde_json::from_str(raw).map_err(|e| format!("Invalid puzzle batch JSON: {e}"))?;
    let first = v["puzzles"]
        .as_array()
        .and_then(|a| a.first())
        .ok_or_else(|| "Lichess returned no puzzles for this filter.".to_string())?;
    parse_api_puzzle_value(first, None)
}

fn parse_api_puzzle_value(v: &Json, daily_date: Option<&str>) -> Result<Puzzle, String> {
    let p = &v["puzzle"];
    let g = &v["game"];
    let id = p["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Puzzle payload missing id.".to_string())?
        .to_string();
    let solution: Vec<String> = p["solution"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    if solution.is_empty() {
        return Err("Puzzle payload has an empty solution.".into());
    }
    let rating = p["rating"].as_i64().unwrap_or(1500);
    let plays = p["plays"].as_i64().unwrap_or(0);
    let themes: Vec<String> = p["themes"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let initial_ply = p["initialPly"].as_u64().map(|n| n as usize);
    let raw_pgn = g["pgn"].as_str().unwrap_or("").trim();
    let game_id = g["id"].as_str().unwrap_or("").trim();
    let game_url = if !game_id.is_empty() {
        if let Some(ply) = initial_ply {
            format!("https://lichess.org/{game_id}#{}", ply + 1)
        } else {
            format!("https://lichess.org/{game_id}")
        }
    } else {
        String::new()
    };

    // Build an annotated PGN header block if `game.pgn` is present so `Open in Study`
    // opens the complete game with player names and ratings.
    let mut header_pgn = String::new();
    let mut derived_fen: Option<String> = None;
    let mut derived_last_move: Option<String> = None;
    if !raw_pgn.is_empty() {
        let mut white_name = "White".to_string();
        let mut black_name = "Black".to_string();
        let mut white_elo: Option<i64> = None;
        let mut black_elo: Option<i64> = None;
        if let Some(players) = g["players"].as_array() {
            for pl in players {
                let name = pl["name"].as_str().unwrap_or("").trim();
                let elo = pl["rating"].as_i64();
                match pl["color"].as_str() {
                    Some("white") => {
                        if !name.is_empty() {
                            white_name = name.to_string();
                        }
                        white_elo = elo;
                    }
                    Some("black") => {
                        if !name.is_empty() {
                            black_name = name.to_string();
                        }
                        black_elo = elo;
                    }
                    _ => {}
                }
            }
        }
        let perf = g["perf"]["name"].as_str().unwrap_or("Lichess Puzzle");
        header_pgn.push_str(&format!("[Event \"Lichess {perf}\"]\n"));
        header_pgn.push_str(&format!("[White \"{}\"]\n", sanitize_pgn_tag(&white_name)));
        header_pgn.push_str(&format!("[Black \"{}\"]\n", sanitize_pgn_tag(&black_name)));
        if let Some(we) = white_elo {
            header_pgn.push_str(&format!("[WhiteElo \"{we}\"]\n"));
        }
        if let Some(be) = black_elo {
            header_pgn.push_str(&format!("[BlackElo \"{be}\"]\n"));
        }
        if !game_url.is_empty() {
            header_pgn.push_str(&format!("[Site \"{}\"]\n", sanitize_pgn_tag(&game_url)));
        }
        header_pgn.push_str("[Result \"*\"]\n\n");
        header_pgn.push_str(raw_pgn);
        header_pgn.push_str(" *\n");

        if p["fen"].as_str().is_none()
            && let Ok(mut parsed) = chess::parse_games(header_pgn.as_bytes())
            && let Some(game) = parsed.drain(..).next()
        {
            let mainline = game.mainline();
            // `initialPly` is 0-indexed into moves; `mainline[0]` is start position,
            // so `mainline[initialPly + 1]` is the position right after the opponent's blunder.
            let target_idx = initial_ply
                .map(|ply| (ply + 1).min(mainline.len().saturating_sub(1)))
                .unwrap_or_else(|| mainline.len().saturating_sub(1));
            if let Some(&node_id) = mainline.get(target_idx)
                && let Some(node) = game.nodes.get(node_id)
            {
                derived_fen = Some(node.fen.clone());
                if !node.uci.is_empty() {
                    derived_last_move = Some(node.uci.clone());
                }
            }
        }
    }

    let fen = p["fen"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or(derived_fen)
        .ok_or_else(|| "Puzzle payload missing starting position.".to_string())?;
    let last_move = p["lastMove"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or(derived_last_move)
        .unwrap_or_default();

    // Validate FEN and first solution move.
    let board = chess::board_state(&fen)?;
    if !board
        .legal_moves
        .iter()
        .any(|m| m.uci.eq_ignore_ascii_case(&solution[0]))
    {
        return Err(format!(
            "Puzzle {id}: first solution move {} is not legal in FEN.",
            solution[0]
        ));
    }

    Ok(Puzzle {
        id,
        fen: board.fen,
        last_move,
        solution,
        rating,
        popularity: 95,
        plays,
        themes,
        opening_tags: Vec::new(),
        game_url,
        pgn: header_pgn,
        daily_date: daily_date.map(String::from),
    })
}

fn sanitize_pgn_tag(val: &str) -> String {
    val.replace(['"', '\\', '\n', '\r'], " ").trim().to_string()
}

/// Parses one data row of Lichess's `lichess_db_puzzle.csv.zst` database:
/// `PuzzleId,FEN,Moves,Rating,RatingDeviation,Popularity,NbPlays,Themes,GameUrl,OpeningTags[,DailyDate]`
///
/// Applies `Moves[0]` (opponent's setup move) to `FEN` so the returned `Puzzle`
/// starts right on the solver's turn with `last_move = Moves[0]` and `solution = Moves[1..]`.
pub fn parse_csv_puzzle_line(
    line: &str,
    min_rating: i64,
    max_rating: i64,
    min_popularity: i64,
) -> Option<Puzzle> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with("PuzzleId,") {
        return None;
    }
    let mut parts = trimmed.splitn(11, ',');
    let id = parts.next()?.trim();
    let raw_fen = parts.next()?.trim();
    let moves_str = parts.next()?.trim();
    let rating: i64 = parts.next()?.trim().parse().ok()?;
    let _rd = parts.next()?;
    let popularity: i64 = parts.next()?.trim().parse().ok()?;
    let plays: i64 = parts.next()?.trim().parse().unwrap_or(0);
    let themes_str = parts.next()?.trim();
    let game_url = parts.next().unwrap_or("").trim();
    let opening_str = parts.next().unwrap_or("").trim();
    let daily_str = parts.next().unwrap_or("").trim();

    if id.is_empty() || rating < min_rating || rating > max_rating || popularity < min_popularity {
        return None;
    }

    let mut moves_iter = moves_str.split_whitespace();
    let setup_move = moves_iter.next()?;
    let solution: Vec<String> = moves_iter.map(String::from).collect();
    if solution.is_empty() {
        return None;
    }

    let start_board = chess::play(raw_fen, setup_move).ok()?;
    if !start_board
        .legal_moves
        .iter()
        .any(|m| m.uci.eq_ignore_ascii_case(&solution[0]))
    {
        return None;
    }

    let themes: Vec<String> = themes_str.split_whitespace().map(String::from).collect();
    let opening_tags: Vec<String> = opening_str.split_whitespace().map(String::from).collect();
    let daily_date = (!daily_str.is_empty()).then(|| daily_str.to_string());

    Some(Puzzle {
        id: id.to_string(),
        fen: start_board.fen,
        last_move: setup_move.to_string(),
        solution,
        rating,
        popularity,
        plays,
        themes,
        opening_tags,
        game_url: game_url.to_string(),
        pgn: String::new(),
        daily_date,
    })
}

/// Streams Lichess's open CC0 puzzle database (`lichess_db_puzzle.csv.zst`)
/// directly through `curl | zstd -dc`, skipping puzzles already stored in SQLite
/// and stopping as soon as `max_new` new matching puzzles have been saved.
pub fn import_puzzle_pack(
    db_path: &Path,
    min_rating: i64,
    max_rating: i64,
    min_popularity: i64,
    max_new: usize,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(&PuzzleImportProgress),
) -> Result<PuzzleImportProgress, String> {
    let target = max_new.max(1);
    let Some(zstd_bin) = find_zstd() else {
        return Err(
            "zstd is required to decompress Lichess puzzle packs (install the `zstd` package)."
                .into(),
        );
    };

    // Load existing puzzle IDs once so re-runs skip already-stored puzzles in O(1)
    // without even running chess legality validation on them.
    let existing: HashSet<String> = {
        let db = store::pooled(db_path)?;
        let mut stmt = db
            .prepare("SELECT id FROM lichess_puzzles")
            .map_err(|e| e.to_string())?;
        let iter = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        iter.filter_map(|r| r.ok()).collect()
    };

    let mut curl_child = Command::new(find_curl())
        .args([
            "--disable",
            "--globoff",
            "--silent",
            "--show-error",
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--user-agent",
            USER_AGENT,
            PUZZLE_DB_URL,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to start curl: {e}"))?;

    let curl_stdout = curl_child
        .stdout
        .take()
        .ok_or_else(|| "Failed to pipe curl stdout".to_string())?;

    let mut zstd_child = Command::new(zstd_bin)
        .args(["-dc"])
        .stdin(Stdio::from(curl_stdout))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            let _ = curl_child.kill();
            let _ = curl_child.wait();
            format!("Failed to start zstd: {e}")
        })?;

    let zstd_stdout = zstd_child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture zstd stdout".to_string())?;

    let mut reader = BufReader::with_capacity(128 * 1024, zstd_stdout);
    let mut progress = PuzzleImportProgress {
        target,
        ..Default::default()
    };
    on_progress(&progress);

    let mut batch: Vec<Puzzle> = Vec::with_capacity(500);
    let mut line = String::new();
    let mut last_emit = Instant::now();
    let mut read_err: Option<String> = None;

    loop {
        if cancel.load(Ordering::Relaxed) {
            progress.cancelled = true;
            break;
        }
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                read_err = Some(format!("Stream read error: {e}"));
                break;
            }
        }
        progress.scanned += 1;
        // Fast skip header or already-imported IDs before full CSV/chess parsing.
        if let Some((id, _)) = line.split_once(',') {
            let id = id.trim();
            if id == "PuzzleId" || id.is_empty() {
                continue;
            }
            if existing.contains(id) {
                progress.duplicates += 1;
                continue;
            }
        }
        if let Some(p) = parse_csv_puzzle_line(&line, min_rating, max_rating, min_popularity) {
            batch.push(p);
            if batch.len() >= 500 || (progress.imported as usize + batch.len()) >= target {
                let remaining = target.saturating_sub(progress.imported as usize);
                if batch.len() > remaining {
                    batch.truncate(remaining);
                }
                let inserted = insert_puzzle_batch(db_path, &batch)?;
                progress.imported += inserted;
                batch.clear();
                on_progress(&progress);
                last_emit = Instant::now();
                if progress.imported as usize >= target {
                    break;
                }
            }
        }
        if last_emit.elapsed() >= Duration::from_millis(250) {
            on_progress(&progress);
            last_emit = Instant::now();
        }
    }

    if !batch.is_empty() && !progress.cancelled {
        let remaining = target.saturating_sub(progress.imported as usize);
        if batch.len() > remaining {
            batch.truncate(remaining);
        }
        let inserted = insert_puzzle_batch(db_path, &batch)?;
        progress.imported += inserted;
    }

    drop(reader);
    let _ = zstd_child.kill();
    let _ = curl_child.kill();
    let _ = zstd_child.wait();
    let _ = curl_child.wait();

    if let Some(err) = read_err
        && progress.imported == 0
        && !progress.cancelled
    {
        return Err(err);
    }

    if progress.scanned == 0 && !progress.cancelled {
        return Err(
            "Could not reach database.lichess.org — check your network connection and try again."
                .into(),
        );
    }

    on_progress(&progress);
    Ok(progress)
}

fn insert_puzzle_batch(db_path: &Path, puzzles: &[Puzzle]) -> Result<u64, String> {
    if puzzles.is_empty() {
        return Ok(0);
    }
    let mut db = store::pooled(db_path)?;
    let tx = store::write_transaction(&mut db)?;
    let mut inserted = 0u64;
    {
        let mut stmt = tx
            .prepare(
                "INSERT OR IGNORE INTO lichess_puzzles
                 (id, fen, last_move, solution, rating, popularity, plays, themes, opening_tags, game_url, pgn, daily_date)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .map_err(|e| e.to_string())?;
        for p in puzzles {
            let sol = p.solution.join(" ");
            let themes = p.themes.join(" ");
            let openings = p.opening_tags.join(" ");
            let changed = stmt
                .execute(params![
                    p.id,
                    p.fen,
                    p.last_move,
                    sol,
                    p.rating,
                    p.popularity,
                    p.plays,
                    themes,
                    openings,
                    p.game_url,
                    p.pgn,
                    p.daily_date,
                ])
                .map_err(|e| e.to_string())?;
            inserted += changed as u64;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(inserted)
}

/// Inserts or updates a single puzzle (used for caching Daily & live puzzles).
pub fn save_puzzle(db_path: &Path, p: &Puzzle) -> Result<(), String> {
    let mut db = store::pooled(db_path)?;
    let tx = store::write_transaction(&mut db)?;
    let sol = p.solution.join(" ");
    let themes = p.themes.join(" ");
    let openings = p.opening_tags.join(" ");
    tx.execute(
        "INSERT INTO lichess_puzzles
         (id, fen, last_move, solution, rating, popularity, plays, themes, opening_tags, game_url, pgn, daily_date)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
           pgn = CASE WHEN excluded.pgn <> '' THEN excluded.pgn ELSE lichess_puzzles.pgn END,
           daily_date = COALESCE(excluded.daily_date, lichess_puzzles.daily_date),
           plays = MAX(lichess_puzzles.plays, excluded.plays)",
        params![
            p.id,
            p.fen,
            p.last_move,
            sol,
            p.rating,
            p.popularity,
            p.plays,
            themes,
            openings,
            p.game_url,
            p.pgn,
            p.daily_date,
        ],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

/// Returns summary stats for the locally stored Lichess puzzle pack.
pub fn pack_stats(db_path: &Path) -> Result<PuzzlePackStats, String> {
    let db = store::pooled(db_path)?;
    let (total, min_rating, max_rating): (u64, Option<i64>, Option<i64>) = db
        .query_row(
            "SELECT COUNT(*), MIN(rating), MAX(rating) FROM lichess_puzzles",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| e.to_string())?;
    let attempted: u64 = db
        .query_row(
            "SELECT COUNT(DISTINCT puzzle_id) FROM lichess_puzzle_attempts",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    Ok(PuzzlePackStats {
        total,
        min_rating,
        max_rating,
        attempted,
    })
}

/// Returns a cached Daily Puzzle for `date` (`YYYY-MM-DD`), if already fetched today.
pub fn cached_daily_puzzle(db_path: &Path, date: &str) -> Result<Option<Puzzle>, String> {
    let db = store::pooled(db_path)?;
    db.query_row(
        "SELECT id, fen, last_move, solution, rating, popularity, plays, themes, opening_tags, game_url, pgn, daily_date
         FROM lichess_puzzles WHERE daily_date = ?1 LIMIT 1",
        [date],
        row_to_puzzle,
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// Picks the next local puzzle matching `query`, preferring unattempted puzzles first
/// and smoothly widening the adaptive rating window if the narrow band has none left.
pub fn next_local_puzzle(
    db_path: &Path,
    query: &PuzzleQuery,
    profile: &PuzzleProfile,
) -> Result<Option<Puzzle>, String> {
    let db = store::pooled(db_path)?;
    let target = profile.rounded_rating();
    let windows: Vec<(Option<i64>, Option<i64>)> = if query.adaptive {
        vec![
            (Some(target - 125), Some(target + 125)),
            (Some(target - 275), Some(target + 275)),
            (Some(target - 600), Some(target + 600)),
            (None, None),
        ]
    } else {
        vec![(query.min_rating, query.max_rating)]
    };

    // Pass 1: unattempted puzzles; Pass 2: previously attempted (least recently attempted).
    for unattempted_only in [true, false] {
        for &(lo, hi) in &windows {
            if let Some(p) = query_one_puzzle(
                &db,
                lo,
                hi,
                &query.themes,
                &query.exclude_ids,
                unattempted_only,
            )? {
                return Ok(Some(p));
            }
        }
    }
    Ok(None)
}

fn query_one_puzzle(
    db: &rusqlite::Connection,
    min_rating: Option<i64>,
    max_rating: Option<i64>,
    themes: &[String],
    exclude_ids: &[String],
    unattempted_only: bool,
) -> Result<Option<Puzzle>, String> {
    let mut clauses: Vec<String> = Vec::new();
    let mut values: Vec<SqlValue> = Vec::new();

    if let Some(lo) = min_rating {
        clauses.push("p.rating >= ?".into());
        values.push(lo.into());
    }
    if let Some(hi) = max_rating {
        clauses.push("p.rating <= ?".into());
        values.push(hi.into());
    }
    if !themes.is_empty() {
        let mut or_parts = Vec::with_capacity(themes.len());
        for t in themes {
            or_parts.push("instr(' ' || p.themes || ' ', ?) > 0");
            values.push(SqlValue::Text(format!(" {t} ")));
        }
        clauses.push(format!("({})", or_parts.join(" OR ")));
    }
    if !exclude_ids.is_empty() {
        let placeholders = vec!["?"; exclude_ids.len()].join(",");
        clauses.push(format!("p.id NOT IN ({placeholders})"));
        for id in exclude_ids {
            values.push(SqlValue::Text(id.clone()));
        }
    }
    if unattempted_only {
        clauses.push(
            "NOT EXISTS (SELECT 1 FROM lichess_puzzle_attempts a WHERE a.puzzle_id = p.id)".into(),
        );
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let order_sql = if unattempted_only {
        "ORDER BY RANDOM() LIMIT 1"
    } else {
        "ORDER BY (SELECT COALESCE(MAX(a.attempted_at), 0) FROM lichess_puzzle_attempts a WHERE a.puzzle_id = p.id) ASC, RANDOM() LIMIT 1"
    };
    let sql = format!(
        "SELECT p.id, p.fen, p.last_move, p.solution, p.rating, p.popularity, p.plays, p.themes, p.opening_tags, p.game_url, p.pgn, p.daily_date
         FROM lichess_puzzles p
         {where_sql}
         {order_sql}"
    );
    db.query_row(&sql, params_from_iter(values.iter()), row_to_puzzle)
        .optional()
        .map_err(|e| e.to_string())
}

fn row_to_puzzle(r: &rusqlite::Row<'_>) -> rusqlite::Result<Puzzle> {
    let sol_str: String = r.get(3)?;
    let themes_str: String = r.get(7)?;
    let openings_str: String = r.get(8)?;
    Ok(Puzzle {
        id: r.get(0)?,
        fen: r.get(1)?,
        last_move: r.get(2)?,
        solution: sol_str.split_whitespace().map(String::from).collect(),
        rating: r.get(4)?,
        popularity: r.get(5)?,
        plays: r.get(6)?,
        themes: themes_str.split_whitespace().map(String::from).collect(),
        opening_tags: openings_str.split_whitespace().map(String::from).collect(),
        game_url: r.get(9)?,
        pgn: r.get(10)?,
        daily_date: r.get(11)?,
    })
}

pub fn load_profile(db_path: &Path) -> Result<PuzzleProfile, String> {
    let raw = store::setting(db_path, PROFILE_SETTING_KEY)?;
    Ok(raw
        .as_deref()
        .and_then(|s| serde_json::from_str::<PuzzleProfile>(s).ok())
        .unwrap_or_default())
}

pub fn save_profile(db_path: &Path, profile: &PuzzleProfile) -> Result<(), String> {
    let json = serde_json::to_string(profile).map_err(|e| e.to_string())?;
    store::set_setting(db_path, PROFILE_SETTING_KEY, &json)
}

/// Records a completed/failed puzzle attempt and atomically updates the user's
/// local puzzle rating & streak profile. Returns `(updated_profile, rating_delta)`.
pub fn record_attempt(
    db_path: &Path,
    puzzle: &Puzzle,
    solved: bool,
    rated: bool,
) -> Result<(PuzzleProfile, i64), String> {
    let mut profile = load_profile(db_path)?;
    let before = profile.rounded_rating();
    let delta = apply_rating_update(
        &mut profile,
        puzzle.rating,
        solved,
        rated,
        puzzle.daily_date.as_deref(),
    );
    let after = profile.rounded_rating();
    let now = now_unix();
    let themes = puzzle.themes.join(" ");
    let profile_json = serde_json::to_string(&profile).map_err(|e| e.to_string())?;

    let mut db = store::pooled(db_path)?;
    let tx = store::write_transaction(&mut db)?;
    tx.execute(
        "INSERT INTO lichess_puzzle_attempts
         (puzzle_id, rating, solved, rated, rating_before, rating_after, themes, attempted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            puzzle.id,
            puzzle.rating,
            i64::from(solved),
            i64::from(rated),
            before,
            after,
            themes,
            now,
        ],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO settings(name, value) VALUES(?1, ?2)
         ON CONFLICT(name) DO UPDATE SET value=excluded.value",
        params![PROFILE_SETTING_KEY, profile_json],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok((profile, delta))
}

/// Deletes all downloaded Lichess puzzles from `lichess_puzzles`, returning the
/// count removed. Keeps the user's rating & streak profile intact.
pub fn clear_puzzle_pack(db_path: &Path) -> Result<u64, String> {
    let mut db = store::pooled(db_path)?;
    let tx = store::write_transaction(&mut db)?;
    let count: u64 = tx
        .query_row("SELECT COUNT(*) FROM lichess_puzzles", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM lichess_puzzles", [])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(count)
}

/// Resets local puzzle rating, streak, and attempt history back to 1500.
pub fn reset_profile(db_path: &Path) -> Result<PuzzleProfile, String> {
    let profile = PuzzleProfile::default();
    let profile_json = serde_json::to_string(&profile).map_err(|e| e.to_string())?;
    let mut db = store::pooled(db_path)?;
    let tx = store::write_transaction(&mut db)?;
    tx.execute("DELETE FROM lichess_puzzle_attempts", [])
        .map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO settings(name, value) VALUES(?1, ?2)
         ON CONFLICT(name) DO UPDATE SET value=excluded.value",
        params![PROFILE_SETTING_KEY, profile_json],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(profile)
}

/// Builds a `Game` + starting node index suitable for `Open in Study`.
/// If `include_solution` is `false`, hides solution moves so the answer never leaks.
pub fn puzzle_to_study_game(
    puzzle: &Puzzle,
    include_solution: bool,
) -> Result<(Game, usize), String> {
    let mut game = if !puzzle.pgn.trim().is_empty()
        && let Ok(mut parsed) = chess::parse_games(puzzle.pgn.as_bytes())
        && let Some(g) = parsed.drain(..).next()
    {
        g
    } else {
        let mut g = Game::new(&puzzle.fen)?;
        g.headers
            .insert("Event".into(), format!("Lichess Puzzle #{}", puzzle.id));
        g.headers.insert("White".into(), "White".into());
        g.headers.insert("Black".into(), "Black".into());
        if !puzzle.game_url.is_empty() {
            g.headers.insert("Site".into(), puzzle.game_url.clone());
        }
        g
    };

    let start_node = game.mainline().last().copied().unwrap_or(0);
    if include_solution {
        let mut cur = start_node;
        for uci in &puzzle.solution {
            match game.add_move(cur, uci) {
                Ok(next) => cur = next,
                Err(_) => break,
            }
        }
    }
    Ok((game, start_node))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_db(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "chess-study-puzzles-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("study.sqlite");
        store::initialize(&path).unwrap();
        path
    }

    #[test]
    fn parses_csv_row_and_applies_setup_move() {
        let line = "00008,r6k/pp2r2p/4Rp1Q/3p4/8/1N1P2R1/PqP2bPP/7K b - - 0 24,f2g3 e6e7 b2b1 b3c1 b1c1 h6c1,1866,76,95,10675,crushing hangingPiece long middlegame,https://lichess.org/game/787zsVup/black#48,,";
        let p = parse_csv_puzzle_line(line, 1000, 2200, 80).expect("valid CSV puzzle");
        assert_eq!(p.id, "00008");
        assert_eq!(p.last_move, "f2g3");
        assert_eq!(p.solver_side(), "white");
        assert_eq!(p.solution, vec!["e6e7", "b2b1", "b3c1", "b1c1", "h6c1"]);
        assert_eq!(p.rating, 1866);
        assert_eq!(p.popularity, 95);
        assert!(p.themes.contains(&"hangingPiece".to_string()));

        // Filtered out by rating or popularity
        assert!(parse_csv_puzzle_line(line, 2000, 2500, 80).is_none());
        assert!(parse_csv_puzzle_line(line, 1000, 2200, 99).is_none());
    }

    #[test]
    fn parses_live_api_payload_with_fen_and_batch_payload_without_fen() {
        let daily_json = r#"{
          "game": {
            "id": "x3kDcimL",
            "perf": { "key": "blitz", "name": "Blitz" },
            "players": [
              { "name": "Alice", "color": "white", "rating": 1923 },
              { "name": "Bob", "color": "black", "rating": 1912 }
            ],
            "pgn": "e4 e5 Nf3 Nc6 Bb5 a6"
          },
          "puzzle": {
            "id": "qSvFg",
            "rating": 1309,
            "plays": 1198,
            "solution": ["f4f2", "g2h1"],
            "themes": ["endgame", "fork"],
            "fen": "5q1k/2pP2p1/6Qp/2P1p3/1P2Pr1b/1B5P/5PK1/6R1 b - - 1 1",
            "lastMove": "c6g6",
            "initialPly": 58
          }
        }"#;
        let p = parse_api_puzzle(daily_json, Some("2026-12-09")).unwrap();
        assert_eq!(p.id, "qSvFg");
        assert_eq!(p.solver_side(), "black");
        assert_eq!(p.last_move, "c6g6");
        assert_eq!(p.daily_date.as_deref(), Some("2026-12-09"));
        assert!(p.pgn.contains("[White \"Alice\"]"));

        // Batch response omits `fen` and `lastMove`, deriving them from `game.pgn` + `initialPly`.
        let batch_json = r#"{
          "puzzles": [{
            "game": {
              "id": "abc12345",
              "perf": { "key": "rapid", "name": "Rapid" },
              "players": [
                { "name": "W", "color": "white", "rating": 1600 },
                { "name": "B", "color": "black", "rating": 1600 }
              ],
              "pgn": "f3 e5 g4"
            },
            "puzzle": {
              "id": "fool1",
              "rating": 800,
              "plays": 50,
              "solution": ["d8h4"],
              "themes": ["mateIn1"],
              "initialPly": 2
            }
          }]
        }"#;
        let bp = parse_api_batch_first(batch_json).unwrap();
        assert_eq!(bp.id, "fool1");
        assert_eq!(bp.solver_side(), "black");
        assert_eq!(bp.last_move, "g2g4");
        assert_eq!(bp.solution, vec!["d8h4"]);
    }

    #[test]
    fn rating_progression_pack_queries_and_study_export() {
        let db = temp_db("pack-queries");
        let rows = [
            "p1,r6k/pp2r2p/4Rp1Q/3p4/8/1N1P2R1/PqP2bPP/7K b - - 0 24,f2g3 e6e7 b2b1 b3c1 b1c1 h6c1,1866,76,95,1000,crushing hangingPiece middlegame,https://lichess.org/g1,,",
            "p2,5rk1/1p3ppp/pq3b2/8/8/1P1Q1N2/P4PPP/3R2K1 w - - 2 27,d3d6 f8d8 d6d8 f6d8,1460,75,96,2000,advantage endgame short,https://lichess.org/g2,,",
            "p3,r4rk1/pp3ppp/8/2bqp2b/3N4/P2Bn2P/1PPN1P2/R1BQ1RK1 w - - 1 15,d1h5 d5g2,916,78,100,500,mate mateIn1 oneMove,https://lichess.org/g3,,",
        ];
        let parsed: Vec<Puzzle> = rows
            .iter()
            .filter_map(|l| parse_csv_puzzle_line(l, 400, 3000, 50))
            .collect();
        assert_eq!(insert_puzzle_batch(&db, &parsed).unwrap(), 3);
        let stats = pack_stats(&db).unwrap();
        assert_eq!(stats.total, 3);
        assert_eq!(stats.min_rating, Some(916));
        assert_eq!(stats.max_rating, Some(1866));

        let profile = load_profile(&db).unwrap();
        assert_eq!(profile.rounded_rating(), 1500);

        // Adaptive query around 1500 picks `p2` (1460) first.
        let picked = next_local_puzzle(
            &db,
            &PuzzleQuery {
                adaptive: true,
                ..Default::default()
            },
            &profile,
        )
        .unwrap()
        .expect("picked puzzle");
        assert_eq!(picked.id, "p2");

        // Multi-select theme query picks `p3` when filtering to `mateIn1` or `fork`.
        let themed = next_local_puzzle(
            &db,
            &PuzzleQuery {
                adaptive: false,
                min_rating: Some(600),
                max_rating: Some(2500),
                themes: vec!["mateIn1".into(), "fork".into()],
                exclude_ids: vec![],
            },
            &profile,
        )
        .unwrap()
        .expect("themed puzzle");
        assert_eq!(themed.id, "p3");

        // Record solved rated attempt -> rating increases & streak increments.
        let (p_after, delta) = record_attempt(&db, &picked, true, true).unwrap();
        assert!(delta > 0);
        assert_eq!(p_after.solved, 1);
        assert_eq!(p_after.streak, 1);
        assert_eq!(p_after.best_streak, 1);

        // Unrated failure does not move rating, resets streak.
        let (p_after2, delta2) = record_attempt(&db, &themed, false, false).unwrap();
        assert_eq!(delta2, 0);
        assert_eq!(p_after2.rounded_rating(), p_after.rounded_rating());
        assert_eq!(p_after2.streak, 0);
        assert_eq!(p_after2.best_streak, 1);

        // Open in Study strips solution when unrevealed, includes it when revealed.
        let (hidden_game, start) = puzzle_to_study_game(&picked, false).unwrap();
        assert_eq!(hidden_game.mainline().len(), start + 1);
        let (shown_game, start2) = puzzle_to_study_game(&picked, true).unwrap();
        assert_eq!(start, start2);
        assert!(shown_game.mainline().len() > start2 + 1);

        assert_eq!(clear_puzzle_pack(&db).unwrap(), 3);
        assert_eq!(pack_stats(&db).unwrap().total, 0);
        let _ = std::fs::remove_dir_all(db.parent().unwrap());
    }

    #[test]
    fn theme_label_formats_known_and_camel_case_themes() {
        assert_eq!(theme_label("backRankMate"), "Back rank mate");
        assert_eq!(theme_label("operaMate"), "Opera mate");
        assert_eq!(theme_label("mateIn3"), "Mate in 3");
    }
}
