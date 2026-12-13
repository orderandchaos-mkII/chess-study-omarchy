//! Lichess Masters Opening Explorer client (`explorer.lichess.ovh/masters`) and
//! Lichess OTB Broadcast master game downloader (`database.lichess.org/broadcast/`).

use crate::{chess::Game, store};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const MASTERS_COLLECTION: &str = "Lichess Masters";
const EXPLORER_BASE: &str = "https://explorer.lichess.ovh/masters";
const BROADCAST_LIST_URL: &str = "https://database.lichess.org/broadcast/list.txt";
const BROADCAST_PREFIX: &str = "https://database.lichess.org/broadcast/lichess_db_broadcast_";
pub(crate) const USER_AGENT: &str =
    "ChessStudy/0.1 (local desktop study; Lichess Masters Explorer)";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MasterMove {
    pub uci: String,
    pub san: String,
    pub average_rating: Option<u32>,
    pub white: u64,
    pub draws: u64,
    pub black: u64,
}

impl MasterMove {
    pub fn total(&self) -> u64 {
        self.white
            .saturating_add(self.draws)
            .saturating_add(self.black)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MasterGameRef {
    pub id: String,
    pub uci: String,
    pub winner: Option<String>,
    pub white_name: String,
    pub white_rating: Option<u32>,
    pub black_name: String,
    pub black_rating: Option<u32>,
    pub year: Option<u32>,
    pub month: Option<String>,
}

impl MasterGameRef {
    pub fn result_label(&self) -> &'static str {
        match self.winner.as_deref() {
            Some("white") => "1-0",
            Some("black") => "0-1",
            _ => "½-½",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MasterExplorerResult {
    pub white: u64,
    pub draws: u64,
    pub black: u64,
    pub opening_eco: Option<String>,
    pub opening_name: Option<String>,
    pub moves: Vec<MasterMove>,
    pub top_games: Vec<MasterGameRef>,
}

impl MasterExplorerResult {
    pub fn total(&self) -> u64 {
        self.white
            .saturating_add(self.draws)
            .saturating_add(self.black)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MastersSyncProgress {
    pub month_label: String,
    pub months_done: usize,
    pub months_total: usize,
    pub skipped_archives: usize,
    pub scanned: u64,
    pub imported: u64,
    pub duplicates: u64,
    pub indexing: bool,
    pub cancelled: bool,
}

/// Queries the live Lichess Masters Opening Explorer (`explorer.lichess.ovh/masters`)
/// for a given FEN position.
pub fn explorer_masters(
    fen: &str,
    token: Option<&str>,
    cancel: &AtomicBool,
) -> Result<MasterExplorerResult, String> {
    let encoded_fen = percent_encode_query(fen.trim());
    let url = format!("{EXPLORER_BASE}?fen={encoded_fen}&moves=12&topGames=15");
    let (status, body) = curl_get_text(
        &url,
        "application/json",
        token,
        Duration::from_secs(20),
        4 * 1024 * 1024,
        cancel,
    )?;
    check_http_status(status, &body, "Lichess Masters Explorer")?;
    parse_explorer_response(&body)
}

/// Fetches a single master game PGN by its Lichess Masters ID.
pub fn fetch_master_game_pgn(
    id: &str,
    token: Option<&str>,
    cancel: &AtomicBool,
) -> Result<String, String> {
    if !is_valid_master_game_id(id) {
        return Err("Invalid Lichess master game ID.".into());
    }
    let url = format!("{EXPLORER_BASE}/pgn/{id}");
    let (status, body) = curl_get_text(
        &url,
        "application/x-chess-pgn, text/plain",
        token,
        Duration::from_secs(20),
        2 * 1024 * 1024,
        cancel,
    )?;
    check_http_status(status, &body, "Lichess master game")?;
    if body.trim().is_empty() {
        return Err("Lichess returned an empty PGN for this game.".into());
    }
    Ok(body)
}

/// Returns validated Lichess OTB broadcast `.pgn.zst` archive URLs (newest first).
pub fn list_broadcast_archives(cancel: &AtomicBool) -> Result<Vec<String>, String> {
    let (status, body) = curl_get_text(
        BROADCAST_LIST_URL,
        "text/plain",
        None,
        Duration::from_secs(20),
        2 * 1024 * 1024,
        cancel,
    )?;
    check_http_status(status, &body, "Lichess broadcast archive list")?;
    Ok(parse_broadcast_list(&body))
}

/// Walks Lichess OTB broadcast archives newest-first, skipping already-completed
/// months without re-downloading them, until `max_new_games` new FIDE master games
/// (both players `>= min_elo`, matching `allowed_speeds` if non-empty) have been
/// imported into `"Lichess Masters"`.
/// Pre-warms SQLite's searchable index and opening summaries immediately afterward.
pub fn sync_broadcast_masters(
    db_path: &Path,
    min_elo: i64,
    allowed_speeds: &[String],
    max_new_games: usize,
    cancel: &AtomicBool,
    mut progress: impl FnMut(&MastersSyncProgress),
) -> Result<MastersSyncProgress, String> {
    let zstd_bin = find_zstd().ok_or_else(|| {
        "zstd is required to unpack Lichess broadcast archives (install `zstd`).".to_string()
    })?;
    let target_new = max_new_games.clamp(1, 50_000);
    let norm_speeds = normalize_speed_list(allowed_speeds);
    // Ensure any legacy Lichess Masters rows have deterministic SourceRecord hashes
    // so re-pulling never creates duplicates.
    let _ =
        store::backfill_source_records(db_path, MASTERS_COLLECTION, master_source_record, cancel);
    if cancel.load(Ordering::Relaxed) {
        return Ok(MastersSyncProgress {
            cancelled: true,
            ..Default::default()
        });
    }

    let archives = list_broadcast_archives(cancel)?;
    if archives.is_empty() {
        return Err("No Lichess broadcast archives were found.".into());
    }

    let mut state = MastersSyncProgress {
        months_total: archives.len(),
        ..Default::default()
    };

    for (idx, url) in archives.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            state.cancelled = true;
            break;
        }
        if state.imported as usize >= target_new {
            break;
        }
        let month_label = archive_month_label(url).unwrap_or_else(|| format!("#{}", idx + 1));
        state.month_label = month_label.clone();
        state.months_done = idx;

        let prev = store::lichess_broadcast_archive(db_path, url)
            .ok()
            .flatten();
        let prev_covers_request = prev.as_ref().is_some_and(|p| {
            p.complete && p.min_elo <= min_elo && archive_speeds_cover(&p.speeds, &norm_speeds)
        });
        // Skip historical months that were already fully scanned at an equal or broader filter.
        if idx > 0 && prev_covers_request {
            state.skipped_archives += 1;
            state.months_done = idx + 1;
            continue;
        }

        // For the newest archive (idx == 0), use conditional HTTP headers when previously complete
        // so unchanged archives return 304 Not Modified with zero body downloaded.
        let if_none_match = prev_covers_request
            .then(|| prev.as_ref().and_then(|p| p.etag.as_deref()))
            .flatten();
        let if_modified_since = prev_covers_request
            .then(|| prev.as_ref().and_then(|p| p.last_modified.as_deref()))
            .flatten();

        progress(&state);

        let tmp = TempFile::create("lichess-broadcast", "pgn.zst")?;
        let (status, resp_etag, resp_last_mod) = curl_download_file(
            url,
            &tmp.path,
            if_none_match,
            if_modified_since,
            Duration::from_secs(180),
            256 * 1024 * 1024,
            cancel,
        )?;
        if status == 304 {
            state.skipped_archives += 1;
            state.months_done = idx + 1;
            continue;
        }
        if status != 200 {
            return Err(format!(
                "Lichess broadcast archive ({month_label}) returned HTTP {status}."
            ));
        }
        if cancel.load(Ordering::Relaxed) {
            state.cancelled = true;
            break;
        }

        let mut child = Command::new(zstd_bin)
            .args(["-d", "-c", "--"])
            .arg(&tmp.path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to start zstd: {e}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "zstd stdout pipe unavailable".to_string())?;
        let remaining = target_new.saturating_sub(state.imported as usize);
        let base_scanned = state.scanned;
        let base_imported = state.imported;
        let base_dups = state.duplicates;
        let skipped_now = state.skipped_archives;
        let months_total = state.months_total;

        let import_res = store::import_filtered_reader(
            db_path,
            BufReader::with_capacity(64 * 1024, stdout),
            MASTERS_COLLECTION,
            Some(remaining),
            cancel,
            |game| filter_and_clean_broadcast_game(game, min_elo, &norm_speeds),
            |p| {
                let snap = MastersSyncProgress {
                    month_label: month_label.clone(),
                    months_done: idx,
                    months_total,
                    skipped_archives: skipped_now,
                    scanned: base_scanned + p.read,
                    imported: base_imported + p.imported,
                    duplicates: base_dups + p.duplicate,
                    indexing: false,
                    cancelled: p.cancelled,
                };
                progress(&snap);
            },
        );
        // If we stopped early (cap or cancel), terminate zstd cleanly so wait() never hangs.
        let _ = child.kill();
        let _ = child.wait();

        let stats = import_res?;
        state.scanned = base_scanned + stats.read;
        state.imported = base_imported + stats.imported;
        state.duplicates = base_dups + stats.duplicate;
        state.months_done = idx + 1;
        state.cancelled = stats.cancelled || cancel.load(Ordering::Relaxed);

        if !state.cancelled {
            let hit_cap = remaining > 0 && stats.imported as usize >= remaining;
            let now_ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let complete = !hit_cap;
            let recorded_elo = if complete {
                prev.as_ref()
                    .filter(|p| p.complete)
                    .map(|p| p.min_elo.min(min_elo))
                    .unwrap_or(min_elo)
            } else {
                prev.as_ref().map(|p| p.min_elo).unwrap_or(min_elo)
            };
            let recorded_speeds = if complete {
                merge_archive_speeds(
                    prev.as_ref()
                        .filter(|p| p.complete)
                        .map(|p| p.speeds.as_str()),
                    &norm_speeds,
                )
            } else {
                prev.as_ref().map(|p| p.speeds.clone()).unwrap_or_default()
            };
            let prev_imported = prev.as_ref().map(|p| p.imported).unwrap_or(0);
            let _ = store::save_lichess_broadcast_archive(
                db_path,
                &store::LichessBroadcastArchive {
                    url: url.clone(),
                    month: month_label.clone(),
                    etag: resp_etag.or_else(|| prev.as_ref().and_then(|p| p.etag.clone())),
                    last_modified: resp_last_mod
                        .or_else(|| prev.as_ref().and_then(|p| p.last_modified.clone())),
                    min_elo: recorded_elo,
                    speeds: recorded_speeds,
                    complete,
                    imported: prev_imported.saturating_add(stats.imported),
                    synced_at: now_ts,
                },
            );
        }

        progress(&state);
        if state.cancelled {
            break;
        }
    }

    // Build / warm SQLite searchable index & Explorer opening summaries right away.
    if !state.cancelled && state.imported > 0 {
        state.indexing = true;
        progress(&state);
        let _ = store::prewarm_collection(db_path, MASTERS_COLLECTION, cancel);
        state.indexing = false;
        progress(&state);
    }

    Ok(state)
}

pub fn parse_explorer_response(raw: &str) -> Result<MasterExplorerResult, String> {
    let json: Json =
        serde_json::from_str(raw).map_err(|e| format!("Invalid Lichess explorer JSON: {e}"))?;
    let white = json["white"].as_u64().unwrap_or(0);
    let draws = json["draws"].as_u64().unwrap_or(0);
    let black = json["black"].as_u64().unwrap_or(0);
    let opening_eco = json["opening"]["eco"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let opening_name = json["opening"]["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let mut moves = Vec::new();
    if let Some(arr) = json["moves"].as_array() {
        for item in arr {
            let uci = item["uci"].as_str().unwrap_or("").trim().to_string();
            let san = item["san"].as_str().unwrap_or("").trim().to_string();
            if uci.is_empty() || san.is_empty() {
                continue;
            }
            moves.push(MasterMove {
                uci,
                san,
                average_rating: item["averageRating"].as_u64().map(|n| n as u32),
                white: item["white"].as_u64().unwrap_or(0),
                draws: item["draws"].as_u64().unwrap_or(0),
                black: item["black"].as_u64().unwrap_or(0),
            });
        }
    }

    let mut top_games = Vec::new();
    if let Some(arr) = json["topGames"].as_array() {
        for item in arr {
            let id = item["id"].as_str().unwrap_or("").trim().to_string();
            if !is_valid_master_game_id(&id) {
                continue;
            }
            top_games.push(MasterGameRef {
                id,
                uci: item["uci"].as_str().unwrap_or("").trim().to_string(),
                winner: item["winner"].as_str().map(String::from),
                white_name: item["white"]["name"]
                    .as_str()
                    .unwrap_or("White")
                    .trim()
                    .to_string(),
                white_rating: item["white"]["rating"].as_u64().map(|n| n as u32),
                black_name: item["black"]["name"]
                    .as_str()
                    .unwrap_or("Black")
                    .trim()
                    .to_string(),
                black_rating: item["black"]["rating"].as_u64().map(|n| n as u32),
                year: item["year"].as_u64().map(|n| n as u32),
                month: item["month"].as_str().map(String::from),
            });
        }
    }

    Ok(MasterExplorerResult {
        white,
        draws,
        black,
        opening_eco,
        opening_name,
        moves,
        top_games,
    })
}

pub fn is_valid_master_game_id(id: &str) -> bool {
    (6..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub fn parse_broadcast_list(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|line| {
            line.starts_with(BROADCAST_PREFIX)
                && line.ends_with(".pgn.zst")
                && archive_month_label(line).is_some()
        })
        .map(String::from)
        .collect()
}

pub fn archive_month_label(url: &str) -> Option<String> {
    let rest = url.strip_prefix(BROADCAST_PREFIX)?;
    let ym = rest.strip_suffix(".pgn.zst")?;
    let bytes = ym.as_bytes();
    if bytes.len() == 7
        && bytes[4] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..].iter().all(u8::is_ascii_digit)
    {
        Some(ym.to_string())
    } else {
        None
    }
}

/// Computes a stable 63-bit deduplication key from player names, year-month,
/// result, and exact mainline UCI moves so re-broadcasts or mirrored PGNs with
/// different headers never produce duplicate rows in `Lichess Masters`.
pub fn master_source_record(game: &Game) -> i64 {
    let mut hasher = Sha256::new();
    let norm = |k: &str| {
        game.headers
            .get(k)
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default()
    };
    let date_ym: String = game
        .headers
        .get("Date")
        .map(|s| s.trim().chars().take(7).collect())
        .unwrap_or_default();
    hasher.update(norm("White").as_bytes());
    hasher.update(b"\0");
    hasher.update(norm("Black").as_bytes());
    hasher.update(b"\0");
    hasher.update(date_ym.as_bytes());
    hasher.update(b"\0");
    hasher.update(norm("Result").as_bytes());
    hasher.update(b"\0");
    for &nid in game.mainline().iter().skip(1) {
        if let Some(node) = game.nodes.get(nid) {
            hasher.update(node.uci.as_bytes());
            hasher.update(b" ");
        }
    }
    let digest = hasher.finalize();
    let raw = i64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]) & i64::MAX;
    if raw == 0 { 1 } else { raw }
}

/// Stamps a deterministic `SourceRecord` on a fetched master game before storage.
pub fn prepare_master_game_for_storage(game: &mut Game) {
    let sr = master_source_record(game);
    game.headers.insert("SourceRecord".into(), sr.to_string());
}

/// Keeps standard master-level broadcast games (both players `>= min_elo`,
/// matching `allowed_speeds` if non-empty, decided or drawn, >= 4 full moves)
/// and strips verbose auto-generated eval comments and volatile mirror headers
/// while preserving `[%clk ...]`.
pub fn filter_and_clean_broadcast_game(
    game: &mut Game,
    min_elo: i64,
    allowed_speeds: &[String],
) -> bool {
    if let Some(variant) = game.headers.get("Variant") {
        let v = variant.trim();
        if !v.is_empty() && !v.eq_ignore_ascii_case("Standard") {
            return false;
        }
    }
    let result = game
        .headers
        .get("Result")
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    if !matches!(result, "1-0" | "0-1" | "1/2-1/2") {
        return false;
    }
    let w_elo = game
        .headers
        .get("WhiteElo")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0);
    let b_elo = game
        .headers
        .get("BlackElo")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0);
    if w_elo < min_elo || b_elo < min_elo {
        return false;
    }
    if !allowed_speeds.is_empty() {
        let control = game.headers.get("TimeControl").map(String::as_str);
        let event = game.headers.get("Event").map(String::as_str).unwrap_or("");
        let cat = crate::time_control::classify_with_tournament(control, event, None).category;
        if !allowed_speeds.iter().any(|s| s.eq_ignore_ascii_case(cat)) {
            return false;
        }
    }
    if game.mainline().len() < 9 {
        return false;
    }
    for key in [
        "BroadcastURL",
        "BroadcastName",
        "GameURL",
        "UTCDate",
        "UTCTime",
        "Board",
    ] {
        game.headers.remove(key);
    }
    // Strip Lichess broadcast auto-eval / auto-engine commentary so master games stay
    // crisp and compact, while keeping [%clk ...] tags for time charts.
    for node in &mut game.nodes {
        node.starting_comment.clear();
        node.comment = keep_only_clock_tags(&node.comment);
        node.nags.clear();
    }
    prepare_master_game_for_storage(game);
    true
}

fn normalize_speed_list(speeds: &[String]) -> Vec<String> {
    let mut out: Vec<String> = speeds
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "classical" | "rapid" | "blitz" | "bullet"))
        .collect();
    out.sort();
    out.dedup();
    // Selecting all 4 standard speeds is equivalent to no time-control restriction.
    if out.len() == 4 {
        out.clear();
    }
    out
}

fn archive_speeds_cover(prev_csv: &str, requested: &[String]) -> bool {
    let prev = prev_csv.trim();
    if prev.is_empty() {
        return true; // Previously completed with all speeds.
    }
    if requested.is_empty() {
        return false; // Now requesting all speeds, previously only a subset.
    }
    let prev_set: Vec<&str> = prev.split(',').map(str::trim).collect();
    requested
        .iter()
        .all(|r| prev_set.iter().any(|p| p.eq_ignore_ascii_case(r)))
}

fn merge_archive_speeds(prev_csv: Option<&str>, current: &[String]) -> String {
    if current.is_empty() {
        return String::new();
    }
    let mut all: Vec<String> = current.to_vec();
    if let Some(prev) = prev_csv {
        if prev.trim().is_empty() {
            return String::new();
        }
        for s in prev.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            all.push(s.to_ascii_lowercase());
        }
    }
    normalize_speed_list(&all).join(",")
}

fn keep_only_clock_tags(comment: &str) -> String {
    let mut kept = Vec::new();
    let mut rest = comment;
    while let Some(start) = rest.find("[%clk ") {
        let after = &rest[start..];
        let Some(end) = after.find(']') else {
            break;
        };
        kept.push(after[..=end].to_string());
        rest = &after[end + 1..];
    }
    kept.join(" ")
}

fn percent_encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut out, "%{b:02X}");
            }
        }
    }
    out
}

pub(crate) fn check_http_status(status: u16, body: &str, context: &str) -> Result<(), String> {
    match status {
        200 => Ok(()),
        401 | 403 => Err(
            "Lichess requires an API token — add a free personal token in Preferences (Ctrl+,)."
                .into(),
        ),
        429 => Err(format!(
            "{context}: Lichess rate limit reached — wait a moment and try again."
        )),
        code => {
            let snippet = body.trim().chars().take(120).collect::<String>();
            if snippet.is_empty() {
                Err(format!("{context} returned HTTP {code}."))
            } else {
                Err(format!("{context} returned HTTP {code}: {snippet}"))
            }
        }
    }
}

pub(crate) fn find_curl() -> &'static str {
    if Path::new("/usr/bin/curl").is_file() {
        "/usr/bin/curl"
    } else {
        "curl"
    }
}

pub(crate) fn find_zstd() -> Option<&'static str> {
    if Path::new("/usr/bin/zstd").is_file() {
        return Some("/usr/bin/zstd");
    }
    let ok = Command::new("zstd")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    ok.then_some("zstd")
}

pub(crate) fn curl_get_text(
    url: &str,
    accept: &str,
    token: Option<&str>,
    max_time: Duration,
    max_bytes: u64,
    cancel: &AtomicBool,
) -> Result<(u16, String), String> {
    let tmp = TempFile::create("lichess-get", "body")?;
    let stderr_tmp = TempFile::create("lichess-get", "err")?;
    let status = run_curl(
        url,
        &tmp.path,
        None,
        &stderr_tmp.path,
        Some(accept),
        token,
        None,
        None,
        max_time,
        max_bytes,
        cancel,
    )?;
    let body = std::fs::read_to_string(&tmp.path).unwrap_or_default();
    Ok((status, body))
}

fn curl_download_file(
    url: &str,
    dest: &Path,
    if_none_match: Option<&str>,
    if_modified_since: Option<&str>,
    max_time: Duration,
    max_bytes: u64,
    cancel: &AtomicBool,
) -> Result<(u16, Option<String>, Option<String>), String> {
    let hdr_tmp = TempFile::create("lichess-dl", "hdr")?;
    let stderr_tmp = TempFile::create("lichess-dl", "err")?;
    let status = run_curl(
        url,
        dest,
        Some(&hdr_tmp.path),
        &stderr_tmp.path,
        None,
        None,
        if_none_match,
        if_modified_since,
        max_time,
        max_bytes,
        cancel,
    )?;
    let raw_hdrs = std::fs::read_to_string(&hdr_tmp.path).unwrap_or_default();
    let (etag, last_mod) = parse_cache_headers(&raw_hdrs);
    Ok((status, etag, last_mod))
}

fn parse_cache_headers(raw: &str) -> (Option<String>, Option<String>) {
    let mut etag = None;
    let mut last_mod = None;
    for line in raw.lines() {
        let Some((name, val)) = line.split_once(':') else {
            continue;
        };
        let v = val.trim();
        if v.is_empty() {
            continue;
        }
        if name.eq_ignore_ascii_case("etag") {
            etag = Some(v.to_string());
        } else if name.eq_ignore_ascii_case("last-modified") {
            last_mod = Some(v.to_string());
        }
    }
    (etag, last_mod)
}

#[allow(clippy::too_many_arguments)]
fn run_curl(
    url: &str,
    dest: &Path,
    dump_headers: Option<&Path>,
    stderr_path: &Path,
    accept: Option<&str>,
    token: Option<&str>,
    if_none_match: Option<&str>,
    if_modified_since: Option<&str>,
    max_time: Duration,
    max_bytes: u64,
    cancel: &AtomicBool,
) -> Result<u16, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Request cancelled".into());
    }
    let stderr_file = File::create(stderr_path).map_err(|e| format!("temp file error: {e}"))?;
    let mut cmd = Command::new(find_curl());
    cmd.args([
        "--disable",
        "--globoff",
        "--silent",
        "--show-error",
        "--compressed",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "8",
        "--max-time",
        &max_time.as_secs().max(1).to_string(),
        "--max-filesize",
        &max_bytes.to_string(),
        "--user-agent",
        USER_AGENT,
    ]);
    if let Some(acc) = accept {
        cmd.args(["--header", &format!("Accept: {acc}")]);
    }
    if let Some(tok) = token
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.len() < 256 && !t.bytes().any(|b| b < 0x20 || b == 0x7f))
    {
        cmd.args(["--header", &format!("Authorization: Bearer {tok}")]);
    }
    for (name, val) in [
        ("If-None-Match", if_none_match),
        ("If-Modified-Since", if_modified_since),
    ] {
        if let Some(v) = val.filter(|s| s.len() < 500 && !s.bytes().any(|b| b < 0x20 || b == 0x7f))
        {
            cmd.args(["--header", &format!("{name}: {v}")]);
        }
    }
    if let Some(hdr) = dump_headers {
        cmd.arg("--dump-header").arg(hdr);
    }
    cmd.arg("--output")
        .arg(dest)
        .args(["--write-out", "%{http_code}", "--"])
        .arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::from(stderr_file));

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start curl: {e}"))?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Request cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(35)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Network wait error: {e}"));
            }
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("Network error: {e}"))?;
    let code_text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let code = code_text.parse::<u16>().unwrap_or(0);
    if !output.status.success() && code == 0 {
        let stderr_msg = std::fs::read_to_string(stderr_path).unwrap_or_default();
        let clean = stderr_msg.trim();
        return Err(if clean.is_empty() {
            "Network request failed — check your internet connection.".into()
        } else {
            format!("Network error: {clean}")
        });
    }
    Ok(code)
}

struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn create(prefix: &str, ext: &str) -> Result<Self, String> {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let pid = std::process::id();
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("chess-study-{prefix}-{pid}-{ts}-{n}.{ext}"));
        File::create(&path).map_err(|e| format!("temp file error: {e}"))?;
        Ok(Self { path })
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chess;

    #[test]
    fn parses_masters_explorer_json_cleanly() {
        let sample = r#"{
            "white": 431551,
            "draws": 610338,
            "black": 326236,
            "moves": [
                {
                    "uci": "c7c5",
                    "san": "c5",
                    "averageRating": 2396,
                    "white": 194269,
                    "draws": 273851,
                    "black": 159166
                }
            ],
            "topGames": [
                {
                    "uci": "c7c5",
                    "id": "dfYKaW8J",
                    "winner": null,
                    "white": {"name": "Carlsen, M.", "rating": 2839},
                    "black": {"name": "Nakamura, Hi", "rating": 2816},
                    "year": 2025,
                    "month": "2025-10"
                }
            ],
            "opening": {"eco": "B00", "name": "King's Pawn Game"}
        }"#;
        let res = parse_explorer_response(sample).unwrap();
        assert_eq!(res.total(), 431551 + 610338 + 326236);
        assert_eq!(res.opening_eco.as_deref(), Some("B00"));
        assert_eq!(res.moves.len(), 1);
        assert_eq!(res.moves[0].san, "c5");
        assert_eq!(res.moves[0].average_rating, Some(2396));
        assert_eq!(res.top_games.len(), 1);
        assert_eq!(res.top_games[0].id, "dfYKaW8J");
        assert_eq!(res.top_games[0].result_label(), "½-½");
    }

    #[test]
    fn validates_ids_and_broadcast_archive_urls() {
        assert!(is_valid_master_game_id("dfYKaW8J"));
        assert!(!is_valid_master_game_id("../etc"));
        assert!(!is_valid_master_game_id("abc"));

        let list = "\
https://database.lichess.org/broadcast/lichess_db_broadcast_2026-11.pgn.zst
https://evil.example/lichess_db_broadcast_2026-10.pgn.zst
https://database.lichess.org/broadcast/lichess_db_broadcast_2026-10.pgn.zst
";
        let urls = parse_broadcast_list(list);
        assert_eq!(urls.len(), 2);
        assert_eq!(archive_month_label(&urls[0]).as_deref(), Some("2026-11"));
    }

    #[test]
    fn filters_and_cleans_broadcast_master_games() {
        let raw = r#"[Event "Tata Steel"]
[White "Carlsen, Magnus"]
[Black "Gukesh, D"]
[Result "1-0"]
[WhiteElo "2832"]
[BlackElo "2783"]
[TimeControl "5400+30"]
[Variant "Standard"]

1. e4 { [%eval 0.18] [%clk 1:39:58] } 1... e5 { [%eval 0.22] [%clk 1:39:55] } 2. Nf3 { [%eval 0.20] [%clk 1:39:40] } 2... Nc6?! { [%eval 0.50] } { Inaccuracy. Nf6 was best. } { [%clk 1:39:20] } 3. Bb5 a6 4. Ba4 Nf6 5. O-O 1-0"#;
        let classical_rapid = vec!["classical".to_string(), "rapid".to_string()];
        let blitz_only = vec!["blitz".to_string()];
        let mut g = chess::parse_games(raw.as_bytes()).unwrap().remove(0);
        assert!(filter_and_clean_broadcast_game(
            &mut g,
            2200,
            &classical_rapid
        ));
        assert_eq!(g.nodes[1].comment, "[%clk 1:39:58]");
        assert_eq!(g.nodes[4].comment, "[%clk 1:39:20]");
        assert!(g.nodes[4].nags.is_empty());

        // Time control filter rejects classical game when blitz-only is requested
        let mut tc_rej = chess::parse_games(raw.as_bytes()).unwrap().remove(0);
        assert!(!filter_and_clean_broadcast_game(
            &mut tc_rej,
            2200,
            &blitz_only
        ));

        // Below threshold is rejected
        let mut low = chess::parse_games(raw.as_bytes()).unwrap().remove(0);
        low.headers.insert("BlackElo".into(), "2150".into());
        assert!(!filter_and_clean_broadcast_game(&mut low, 2200, &[]));

        // Same game mirrored under a different broadcast header yields the same SourceRecord
        let mut mirror = chess::parse_games(raw.as_bytes()).unwrap().remove(0);
        mirror
            .headers
            .insert("Event".into(), "Tata Steel Mirror".into());
        mirror
            .headers
            .insert("Site".into(), "https://lichess.org/other".into());
        assert!(filter_and_clean_broadcast_game(&mut mirror, 2200, &[]));
        assert_eq!(
            g.headers.get("SourceRecord"),
            mirror.headers.get("SourceRecord")
        );

        // Archive speed coverage check
        assert!(archive_speeds_cover("classical,rapid", &classical_rapid));
        assert!(!archive_speeds_cover("classical,rapid", &blitz_only));
        assert!(archive_speeds_cover("", &blitz_only));
        assert_eq!(
            merge_archive_speeds(Some("classical,rapid"), &blitz_only),
            "blitz,classical,rapid"
        );
    }

    #[test]
    fn parses_http_cache_headers() {
        let raw =
            "HTTP/2 200\r\netag: \"abc123\"\r\nLast-Modified: Wed, 01 Oct 2026 00:00:00 GMT\r\n";
        let (etag, lm) = parse_cache_headers(raw);
        assert_eq!(etag.as_deref(), Some("\"abc123\""));
        assert_eq!(lm.as_deref(), Some("Wed, 01 Oct 2026 00:00:00 GMT"));
    }
}
