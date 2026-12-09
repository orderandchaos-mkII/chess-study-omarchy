//! Public, completed-game connection. This records a selected public profile;
//! it does not authenticate account ownership or request Chess.com credentials.
use crate::{chess, store};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("Sync cancelled. Completed months are saved; sync again to continue.".into())
    } else {
        Ok(())
    }
}
pub fn username(input: &str) -> Result<String> {
    let value = input.trim().to_ascii_lowercase();
    if value.is_empty()
        || value.len() > 50
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("Enter your Chess.com username, not an email address or password.".into());
    }
    Ok(value)
}
fn endpoint(user: &str, suffix: &str) -> String {
    format!("https://api.chess.com/pub/player/{user}{suffix}")
}
pub fn archive_month(user: &str, url: &str) -> Result<String> {
    let suffix = url
        .strip_prefix(&endpoint(user, "/games/"))
        .ok_or("Unexpected archive address from Chess.com")?;
    let b = suffix.as_bytes();
    if b.len() != 7
        || b[4] != b'/'
        || !b[..4].iter().all(u8::is_ascii_digit)
        || !b[5..].iter().all(u8::is_ascii_digit)
        || !(1..=12).contains(&suffix[5..].parse::<u32>().map_err(err)?)
    {
        return Err("Invalid monthly archive address".into());
    }
    Ok(suffix.into())
}
#[derive(Default, Debug)]
pub struct Response {
    pub status: u16,
    pub body: String,
    pub etag: Option<String>,
    pub modified: Option<String>,
    pub retry_after: Option<String>,
}
pub trait PublicApi {
    fn get(
        &mut self,
        url: &str,
        etag: Option<&str>,
        modified: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<Response>;
}
pub struct CurlApi;
// Shared by all linked profiles and retained across app restarts. Neither an
// automatic open nor the manual full-refresh action bypasses a server delay.
const RETRY_UNTIL: &str = "chesscom_retry_until";
fn retry_deadline(header: Option<&str>, at: i64) -> i64 {
    let value = header.unwrap_or("").trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        let seconds = value.parse::<i64>().unwrap_or(i64::MAX);
        return at.saturating_add(seconds.max(1));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value)
        .ok()
        .map(|d| d.timestamp())
        .or_else(|| {
            ["%A, %d-%b-%y %H:%M:%S GMT", "%a %b %e %H:%M:%S %Y"]
                .iter()
                .find_map(|format| {
                    chrono::NaiveDateTime::parse_from_str(value, format)
                        .ok()
                        .map(|d| d.and_utc().timestamp())
                })
        });
    date.unwrap_or_else(|| at.saturating_add(60))
        .max(at.saturating_add(1))
}
fn get_public(
    path: &Path,
    api: &mut impl PublicApi,
    url: &str,
    etag: Option<&str>,
    modified: Option<&str>,
    cancel: &AtomicBool,
) -> Result<Response> {
    cancelled(cancel)?;
    if let Some(until) = store::setting(path, RETRY_UNTIL)?
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|n| *n > now())
    {
        return Err(format!(
            "Chess.com requested a wait. Try syncing again in {} seconds. Downloaded games remain available.",
            until.saturating_sub(now()).max(1)
        ));
    }
    let response = api.get(url, etag, modified, cancel)?;
    if response.status == 429 || (response.status == 503 && response.retry_after.is_some()) {
        let until = retry_deadline(response.retry_after.as_deref(), now());
        store::set_setting(path, RETRY_UNTIL, &until.to_string())?;
    }
    Ok(response)
}
struct Download {
    dir: PathBuf,
    body: PathBuf,
    headers: PathBuf,
    stderr: PathBuf,
}
impl Download {
    fn create() -> Result<Self> {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir();
        for _ in 0..32 {
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u32(std::process::id());
            hasher.write_u64(NEXT.fetch_add(1, Ordering::Relaxed));
            hasher.write_u128(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos(),
            );
            let dir = base.join(format!("chess-study-http-{:016x}", hasher.finish()));
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&dir) {
                Ok(()) => {
                    return Ok(Self {
                        body: dir.join("body.json"),
                        headers: dir.join("headers.txt"),
                        stderr: dir.join("stderr.txt"),
                        dir,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(err(e)),
            }
        }
        Err("Unable to allocate temporary directory for HTTP download".into())
    }
}
impl Drop for Download {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
impl PublicApi for CurlApi {
    fn get(
        &mut self,
        url: &str,
        etag: Option<&str>,
        modified: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<Response> {
        cancelled(cancel)?;
        const PREFIX: &str = "https://api.chess.com/pub/player/";
        const MAX_BODY_BYTES: u64 = 64 * 1024 * 1024;
        let Some(suffix) = url.strip_prefix(PREFIX) else {
            return Err("Only public Chess.com player endpoints are allowed".into());
        };
        if suffix.is_empty()
            || !suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/'))
            || suffix
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return Err("Only public Chess.com player endpoints are allowed".into());
        }
        let files = Download::create()?;
        let stderr_file = std::fs::File::create(&files.stderr).map_err(err)?;
        let curl = if Path::new("/usr/bin/curl").is_file() {
            "/usr/bin/curl"
        } else {
            "curl"
        };
        let mut command = Command::new(curl);
        let user = suffix.split('/').next().unwrap_or("");
        command
            .args([
                "--disable",
                "--globoff",
                "--silent",
                "--show-error",
                "--compressed",
                "--proto",
                "=https",
                "--connect-timeout",
                "10",
                "--max-time",
                "45",
                "--max-filesize",
                "67108864",
                "--user-agent",
                &format!("ChessStudy/0.1 (local personal study; Chess.com username: {user})"),
                "--header",
                "Accept: application/json",
                "--output",
            ])
            .arg(&files.body)
            .arg("--dump-header")
            .arg(&files.headers)
            .args(["--write-out", "%{http_code}"]);
        for (name, value) in [("If-None-Match", etag), ("If-Modified-Since", modified)] {
            if let Some(value) =
                value.filter(|v| v.len() < 500 && !v.bytes().any(|b| b < 0x20 || b == 0x7f))
            {
                command.arg("--header").arg(format!("{name}: {value}"));
            }
        }
        let mut process = command
            .arg("--")
            .arg(url)
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr_file))
            .spawn()
            .map_err(err)?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = process.kill();
                let _ = process.wait();
                return cancelled(cancel).and(Err("Sync cancelled".into()));
            }
            match process.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => {
                    let _ = process.kill();
                    let _ = process.wait();
                    return Err(err(e));
                }
            }
        }
        let output = process.wait_with_output().map_err(err)?;
        if !output.status.success() {
            let stderr = std::fs::read_to_string(&files.stderr).unwrap_or_default();
            return Err(format!("Chess.com connection failed: {}", stderr.trim()));
        }
        let body_len = std::fs::metadata(&files.body).map(|m| m.len()).unwrap_or(0);
        if body_len > MAX_BODY_BYTES {
            return Err("Chess.com response exceeds 64 MiB limit".into());
        }
        let mut response = Response {
            status: String::from_utf8_lossy(&output.stdout)
                .trim()
                .parse()
                .map_err(err)?,
            body: std::fs::read_to_string(&files.body).unwrap_or_default(),
            ..Default::default()
        };
        for line in std::fs::read_to_string(&files.headers)
            .unwrap_or_default()
            .lines()
        {
            if let Some((key, value)) = line.split_once(':') {
                let value = Some(value.trim().to_string());
                match key.to_ascii_lowercase().as_str() {
                    "etag" => response.etag = value,
                    "last-modified" => response.modified = value,
                    "retry-after" => response.retry_after = value,
                    _ => (),
                }
            }
        }
        Ok(response)
    }
}
fn response_json(response: &Response) -> Result<Value> {
    match response.status {
        200 => serde_json::from_str(&response.body)
            .map_err(|_| "Chess.com returned an invalid JSON response. Try again later.".into()),
        404 => Err("Chess.com could not find this username or archive. Check the username.".into()),
        410 => Err("This Chess.com resource is no longer available.".into()),
        429 => Err(format!(
            "Chess.com is rate limiting requests. Retry after {}. Completed months are saved.",
            response.retry_after.as_deref().unwrap_or("a few minutes")
        )),
        301 | 302 => {
            Err("Chess.com redirected this profile. Reconnect using its current username.".into())
        }
        code => Err(format!(
            "Chess.com returned HTTP {code}. Completed months are saved; try syncing later."
        )),
    }
}
pub fn accounts(path: &Path) -> Result<Vec<Value>> {
    let db = store::pooled(path)?;
    accounts_conn(&db)
}
fn parse_aliases(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|a| username(&a).ok())
        .collect()
}

pub fn accounts_conn(db: &rusqlite::Connection) -> Result<Vec<Value>> {
    let mut stmt=db.prepare("SELECT a.id,a.username,a.collection,a.connected,a.last_sync,a.last_error,a.stats,(SELECT COUNT(*) FROM chesscom_games g WHERE g.account=a.id),a.aliases FROM chesscom_accounts a ORDER BY a.username").map_err(err)?;
    let rows=stmt.query_map([],|r|{let stats:Option<String>=r.get(6)?;let aliases_raw:String=r.get(8)?;Ok(json!({"id":r.get::<_,i64>(0)?,"username":r.get::<_,String>(1)?,"collection":r.get::<_,String>(2)?,"connected":r.get::<_,bool>(3)?,"last_sync":r.get::<_,Option<i64>>(4)?,"last_error":r.get::<_,Option<String>>(5)?,"stats":stats.and_then(|v|serde_json::from_str::<Value>(&v).ok()),"games":r.get::<_,u64>(7)?,"aliases":parse_aliases(&aliases_raw)}))}).map_err(err)?.collect::<std::result::Result<Vec<_>,_>>().map_err(err)?;
    Ok(rows)
}

/// Replaces the saved former-username aliases for a linked Chess.com account
/// so historical games archived under a previous username still attribute cleanly.
pub fn set_aliases(path: &Path, id: i64, aliases: &[String]) -> Result<Vec<String>> {
    let mut db = store::open(path)?;
    let tx = store::write_transaction(&mut db)?;
    let current: String = tx
        .query_row(
            "SELECT username FROM chesscom_accounts WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .map_err(|_| "Chess.com account does not exist")?;
    let mut clean = Vec::new();
    for raw in aliases {
        let normalized = username(raw)?;
        if normalized != current && !clean.contains(&normalized) {
            clean.push(normalized);
        }
    }
    let encoded = serde_json::to_string(&clean).map_err(err)?;
    tx.execute(
        "UPDATE chesscom_accounts SET aliases=?2 WHERE id=?1",
        params![id, encoded],
    )
    .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(clean)
}
pub fn connect(
    path: &Path,
    input: &str,
    api: &mut impl PublicApi,
    cancel: &AtomicBool,
) -> Result<Value> {
    let user = username(input)?;
    let profile = response_json(&get_public(
        path,
        api,
        &endpoint(&user, ""),
        None,
        None,
        cancel,
    )?)?;
    let id = profile["player_id"]
        .as_i64()
        .filter(|n| *n > 0)
        .ok_or("Profile has no stable player identity")?;
    let canonical = username(
        profile["username"]
            .as_str()
            .ok_or("Profile has no username")?,
    )?;
    cancelled(cancel)?;
    let mut db = store::open(path)?;
    let tx = store::write_transaction(&mut db)?;
    let existing: Option<(String, String)> = tx
        .query_row(
            "SELECT username,aliases FROM chesscom_accounts WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(err)?;
    let mut aliases = existing
        .as_ref()
        .map(|(_, raw)| parse_aliases(raw))
        .unwrap_or_default();
    if let Some((previous, _)) = existing
        && previous != canonical
        && !aliases.contains(&previous)
    {
        aliases.push(previous);
    }
    aliases.retain(|a| a != &canonical);
    let aliases_json = serde_json::to_string(&aliases).map_err(err)?;
    tx.execute("INSERT INTO chesscom_accounts(id,username,collection,profile,aliases) VALUES(?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET username=excluded.username,connected=1,profile=excluded.profile,aliases=excluded.aliases,last_error=NULL",params![id,canonical,format!("Chess.com · {canonical}"),profile.to_string(),aliases_json]).map_err(err)?;
    let collection: String = tx
        .query_row(
            "SELECT collection FROM chesscom_accounts WHERE id=?",
            [id],
            |r| r.get(0),
        )
        .map_err(err)?;
    tx.execute(
        "INSERT OR IGNORE INTO databases(name) VALUES(?)",
        [collection],
    )
    .map_err(err)?;
    tx.commit().map_err(err)?;
    accounts(path)?
        .into_iter()
        .find(|a| a["id"] == id)
        .ok_or("Connection was not saved".into())
}
pub fn disconnect(path: &Path, id: i64) -> Result<()> {
    store::open(path)?
        .execute("UPDATE chesscom_accounts SET connected=0 WHERE id=?", [id])
        .map_err(err)?;
    Ok(())
}

/// Finished games from the account holder's perspective at a single position.
#[derive(Serialize, Deserialize, Default)]
pub struct PositionRecord {
    pub username: String,
    pub side: String,
    pub wins: i64,
    pub draws: i64,
    pub losses: i64,
}
impl PositionRecord {
    pub fn total(&self) -> i64 {
        self.wins + self.draws + self.losses
    }
    pub fn percent(&self, count: i64) -> f64 {
        100.0 * count as f64 / self.total().max(1) as f64
    }
    pub fn win_end(&self) -> f64 {
        self.percent(self.wins)
    }
    pub fn draw_end(&self) -> f64 {
        self.percent(self.wins + self.draws)
    }
    pub fn headline(&self, own: bool) -> String {
        let colour = if self.side == "black" {
            "Black"
        } else {
            "White"
        };
        let who = if own { "you" } else { &self.username };
        let total = self.total();
        if total == 0 {
            return format!("No recorded games as {colour} reached this position.");
        }
        let games = if total == 1 { "game" } else { "games" };
        format!("As {colour}, {who} won {} of {total} {games}.", self.wins)
    }
}

pub fn position_record(path: &Path, game: i64, fen: &str) -> Result<Option<Value>> {
    let db = store::open(path)?;
    let source = db.query_row(
        "SELECT a.id,a.username,a.collection,g.side FROM chesscom_games g JOIN chesscom_accounts a ON a.id=g.account WHERE g.game_id=?1",
        [game], |r| Ok((r.get::<_,i64>(0)?, r.get::<_,String>(1)?, r.get::<_,String>(2)?, r.get::<_,String>(3)?))
    ).optional().map_err(err)?;
    let Some((account, username, collection, side)) = source else {
        return Ok(None);
    };
    let position = chess::position_key(fen)?;
    let record = db.query_row(
        "SELECT COUNT(CASE WHEN outcome='win' THEN 1 END),COUNT(CASE WHEN outcome='draw' THEN 1 END),COUNT(CASE WHEN outcome='loss' THEN 1 END)
         FROM chesscom_games g WHERE g.account=?1 AND g.side=?2 AND EXISTS
         (SELECT 1 FROM occurrences o WHERE o.position=?3 AND o.mainline=1 AND o.game_id=g.game_id)",
        params![account,side,position], |r| Ok(PositionRecord {username, side:side.clone(), wins:r.get(0)?, draws:r.get(1)?, losses:r.get(2)?})
    ).map_err(err)?;
    Ok(Some(
        json!({"account":account,"collection":collection,"headline":record.headline(true),"record":record}),
    ))
}
#[derive(Default, Clone, Serialize, Debug)]
pub struct SyncProgress {
    pub account: i64,
    pub months: usize,
    pub total_months: usize,
    pub month: String,
    pub imported: u64,
    pub existing: u64,
    pub skipped: u64,
    pub failed: u64,
    pub status: String,
}
pub fn sync(
    path: &Path,
    id: i64,
    full: bool,
    api: &mut impl PublicApi,
    cancel: &AtomicBool,
    mut progress: impl FnMut(&SyncProgress),
) -> Result<SyncProgress> {
    let result = sync_inner(path, id, full, api, cancel, &mut progress);
    if let Err(e) = &result
        && let Ok(db) = store::open(path)
    {
        let _ = db.execute(
            "UPDATE chesscom_accounts SET last_error=? WHERE id=?",
            params![e, id],
        );
    }
    result
}
fn sync_inner(
    path: &Path,
    id: i64,
    full: bool,
    api: &mut impl PublicApi,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(&SyncProgress),
) -> Result<SyncProgress> {
    let db = store::open(path)?;
    let (user, collection, aliases_raw): (String, String, String) = db
        .query_row(
            "SELECT username,collection,aliases FROM chesscom_accounts WHERE id=? AND connected=1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|_| "Connect this Chess.com account before syncing")?;
    let aliases = parse_aliases(&aliases_raw);
    let archives = response_json(&get_public(
        path,
        api,
        &endpoint(&user, "/games/archives"),
        None,
        None,
        cancel,
    )?)?;
    let mut months = archives["archives"]
        .as_array()
        .ok_or("Chess.com did not return an archive list")?
        .iter()
        .map(|url| archive_month(&user, url.as_str().ok_or("Invalid archive URL")?))
        .collect::<Result<Vec<_>>>()?;
    months.sort();
    months.dedup();
    let mut state = SyncProgress {
        account: id,
        total_months: months.len(),
        status: "Syncing".into(),
        ..Default::default()
    };
    let stats = response_json(&get_public(
        path,
        api,
        &endpoint(&user, "/stats"),
        None,
        None,
        cancel,
    )?)?;
    for (index, month) in months.iter().enumerate() {
        cancelled(cancel)?;
        state.month = month.clone();
        progress(&state);
        let checkpoint: Option<(Option<String>, Option<String>, bool)> = db
            .query_row(
                "SELECT etag,modified,complete FROM chesscom_archives WHERE account=? AND month=?",
                params![id, month],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(err)?;
        // Refresh two newest available archives (covers month boundaries); an
        // explicit full refresh also revisits old metadata/accuracy changes.
        if !full && index + 2 < months.len() && checkpoint.as_ref().is_some_and(|c| c.2) {
            state.months += 1;
            continue;
        }
        let valid = checkpoint.as_ref().filter(|c| c.2);
        let response = get_public(
            path,
            api,
            &endpoint(&user, &format!("/games/{month}")),
            valid.and_then(|c| c.0.as_deref()),
            valid.and_then(|c| c.1.as_deref()),
            cancel,
        )?;
        if response.status == 304 {
            if valid.is_none() {
                return Err("Archive cache is unavailable. Please sync again.".into());
            }
        } else {
            let body = response_json(&response)?;
            let imported = import_archive_with_aliases(
                path,
                id,
                &user,
                &aliases,
                &collection,
                month,
                &body,
                &response,
                cancel,
            )?;
            state.imported += imported.0;
            state.existing += imported.1;
            state.skipped += imported.2;
            state.failed += imported.3;
        }
        state.months += 1;
        progress(&state);
    }
    cancelled(cancel)?;
    let timestamp = now();
    db.execute(
        "INSERT OR REPLACE INTO chesscom_snapshots(account,recorded,stats) VALUES(?,?,?)",
        params![id, timestamp, stats.to_string()],
    )
    .map_err(err)?;
    db.execute(
        "UPDATE chesscom_accounts SET stats=?,last_sync=?,last_error=? WHERE id=?",
        params![
            stats.to_string(),
            timestamp,
            if state.failed > 0 {
                Some(format!(
                    "{} game records could not be imported; sync again to retry.",
                    state.failed
                ))
            } else {
                None
            },
            id
        ],
    )
    .map_err(err)?;
    state.status = if state.failed > 0 {
        "Finished with import errors"
    } else {
        "Up to date"
    }
    .into();
    progress(&state);
    Ok(state)
}
#[allow(clippy::too_many_arguments)]
pub fn import_archive(
    path: &Path,
    id: i64,
    user: &str,
    collection: &str,
    month: &str,
    body: &Value,
    response: &Response,
    cancel: &AtomicBool,
) -> Result<(u64, u64, u64, u64)> {
    import_archive_with_aliases(
        path,
        id,
        user,
        &[],
        collection,
        month,
        body,
        response,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn import_archive_with_aliases(
    path: &Path,
    id: i64,
    user: &str,
    aliases: &[String],
    collection: &str,
    month: &str,
    body: &Value,
    response: &Response,
    cancel: &AtomicBool,
) -> Result<(u64, u64, u64, u64)> {
    let games = body["games"].as_array().ok_or("Archive has no game list")?;
    let mut db = store::open_with_timeout(path, Duration::from_secs(30))?;
    db.execute_batch("BEGIN IMMEDIATE").map_err(err)?;
    let (mut imported, mut existing, mut skipped, mut failed) = (0, 0, 0, 0);
    let mut issues = vec![];
    for raw in games {
        cancelled(cancel)?;
        if raw["rules"].as_str() != Some("chess") {
            skipped += 1;
            issues.push(json!({"url":raw["url"],"reason":"Unsupported chess variant"}));
            continue;
        }
        match import_record(&mut db, id, user, aliases, collection, raw) {
            Ok(true) => imported += 1,
            Ok(false) => existing += 1,
            Err(message) => {
                failed += 1;
                issues.push(json!({"url":raw["url"],"reason":message}));
            }
        }
    }
    db.execute("INSERT INTO chesscom_archives(account,month,etag,modified,checked,complete,issues) VALUES(?,?,?,?,?,?,?) ON CONFLICT(account,month) DO UPDATE SET etag=excluded.etag,modified=excluded.modified,checked=excluded.checked,complete=excluded.complete,issues=excluded.issues",params![id,month,response.etag,response.modified,now(),failed==0,json!(issues).to_string()]).map_err(err)?;
    cancelled(cancel)?;
    db.execute_batch("COMMIT").map_err(err)?;
    Ok((imported, existing, skipped, failed))
}
fn matches_account(candidate: Option<&str>, user: &str, aliases: &[String]) -> bool {
    candidate.is_some_and(|u| {
        u.eq_ignore_ascii_case(user) || aliases.iter().any(|a| u.eq_ignore_ascii_case(a))
    })
}
fn import_record(
    db: &mut rusqlite::Connection,
    account: i64,
    user: &str,
    aliases: &[String],
    collection: &str,
    raw: &Value,
) -> Result<bool> {
    let url = raw["url"]
        .as_str()
        .filter(|u| u.starts_with("https://www.chess.com/game/") && u.len() < 200)
        .ok_or("Missing Chess.com game identity")?;
    let side = if matches_account(raw["white"]["username"].as_str(), user, aliases) {
        "white"
    } else if matches_account(raw["black"]["username"].as_str(), user, aliases) {
        "black"
    } else {
        return Err("Game does not belong to this username".into());
    };
    let me = &raw[side];
    let opponent = &raw[if side == "white" { "black" } else { "white" }];
    let ended = raw["end_time"]
        .as_i64()
        .filter(|n| *n > 0 && *n <= now() + 86400)
        .ok_or("Game has no completed timestamp")?;
    let pgn = raw["pgn"].as_str().ok_or("Game has no PGN")?;
    let mut parsed = chess::parse_games(pgn.as_bytes())?;
    if parsed.len() != 1 {
        return Err("Expected exactly one completed PGN".into());
    }
    let mut game = parsed.remove(0);
    let result = game.headers.get("Result").cloned().unwrap_or_default();
    if !matches!(result.as_str(), "1-0" | "0-1" | "1/2-1/2") {
        return Err("Game is not complete".into());
    }
    for (header, player) in [("White", &raw["white"]), ("Black", &raw["black"])] {
        if !game.headers.get(header).is_some_and(|h| {
            player["username"]
                .as_str()
                .is_some_and(|u| h.eq_ignore_ascii_case(u))
        }) {
            return Err("PGN players do not match archive metadata".into());
        }
    }
    if let Some(control) = raw["time_control"].as_str() {
        game.headers.insert("TimeControl".into(), control.into());
    }
    // Separate games can have identical movetext and headers. The provider's
    // immutable game URL is part of the stored PGN identity as well.
    game.headers.insert("SourceURL".into(), url.into());
    let outcome = if result == "1/2-1/2" {
        "draw"
    } else if (side == "white") == (result == "1-0") {
        "win"
    } else {
        "loss"
    };
    let reason = if outcome == "win" { opponent } else { me }["result"]
        .as_str()
        .unwrap_or("unknown");
    let old: Option<i64> = db
        .query_row(
            "SELECT game_id FROM chesscom_games WHERE account=? AND url=?",
            params![account, url],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?;
    // Each record has a savepoint: no orphan game is committed on metadata errors.
    db.execute_batch("SAVEPOINT online_record").map_err(err)?;
    let inserted = (|| {
        let game_id = if let Some(old) = old {
            old
        } else {
            store::insert_online_game(db, collection, &game)?
        };
        let opening = game
            .headers
            .get("Opening")
            .cloned()
            .or_else(|| {
                game.headers
                    .get("ECOUrl")
                    .and_then(|url| url.strip_prefix("https://www.chess.com/openings/"))
                    .map(|name| name.replace('-', " "))
            })
            .or_else(|| game.headers.get("ECO").cloned())
            .unwrap_or_else(|| "Unclassified".into());
        let accuracy = raw["accuracies"][side]
            .as_f64()
            .filter(|x| x.is_finite() && (0.0..=100.0).contains(x));
        db.execute("INSERT INTO chesscom_games(account,url,game_id,ended,time_class,rated,side,opponent,rating,opponent_rating,outcome,termination,opening,accuracy,raw) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(account,url) DO UPDATE SET ended=excluded.ended,time_class=excluded.time_class,rated=excluded.rated,side=excluded.side,opponent=excluded.opponent,rating=excluded.rating,opponent_rating=excluded.opponent_rating,outcome=excluded.outcome,termination=excluded.termination,opening=excluded.opening,accuracy=COALESCE(excluded.accuracy,chesscom_games.accuracy),raw=excluded.raw",params![account,url,game_id,ended,raw["time_class"].as_str().unwrap_or("unknown"),raw["rated"].as_bool().unwrap_or(false),side,opponent["username"].as_str().unwrap_or("Unknown"),me["rating"].as_i64(),opponent["rating"].as_i64(),outcome,reason,opening,accuracy,raw.to_string()]).map_err(err)?;
        Ok(old.is_none())
    })();
    if inserted.is_ok() {
        db.execute_batch("RELEASE online_record").map_err(err)?;
    } else {
        db.execute_batch("ROLLBACK TO online_record; RELEASE online_record")
            .map_err(err)?;
    }
    inserted
}

#[derive(Default, Deserialize, Serialize, Clone)]
pub struct StatsFilter {
    pub account: i64,
    pub time_class: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub time_classes: Vec<String>,
    pub side: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub rated: Option<bool>,
    #[serde(default)]
    pub offset: u64,
}

impl StatsFilter {
    /// Returns sorted, deduplicated time classes from `time_class` and `time_classes`.
    pub fn effective_time_classes(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(tc) = self
            .time_class
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            out.push(tc.to_string());
        }
        for tc in &self.time_classes {
            let t = tc.trim();
            if !t.is_empty() && !out.iter().any(|x| x == t) {
                out.push(t.to_string());
            }
        }
        out.sort();
        out
    }
}
#[derive(Default, Serialize)]
struct Group {
    games: u64,
    wins: u64,
    draws: u64,
    losses: u64,
    accuracy_sum: f64,
    accuracy_games: u64,
    rating: Option<i64>,
}
impl Group {
    fn add(&mut self, result: &str, accuracy: Option<f64>, rating: Option<i64>) {
        self.games += 1;
        match result {
            "win" => self.wins += 1,
            "draw" => self.draws += 1,
            _ => self.losses += 1,
        };
        if let Some(a) = accuracy {
            self.accuracy_sum += a;
            self.accuracy_games += 1;
        }
        if rating.is_some() {
            self.rating = rating;
        }
    }
}
pub fn statistics(path: &Path, f: &StatsFilter) -> Result<Value> {
    if f.from.zip(f.to).is_some_and(|(a, b)| a >= b) {
        return Err("Choose an end date after the start date".into());
    }
    let db = store::open(path)?;
    let mut clauses = vec!["c.account=?".to_string()];
    let mut args: Vec<rusqlite::types::Value> = vec![f.account.into()];
    let time_classes = f.effective_time_classes();
    if time_classes.len() == 1 {
        clauses.push("c.time_class=?".into());
        args.push(time_classes[0].clone().into());
    } else if time_classes.len() > 1 {
        let placeholders = vec!["?"; time_classes.len()].join(",");
        clauses.push(format!("c.time_class IN ({placeholders})"));
        for tc in time_classes {
            args.push(tc.into());
        }
    }
    if let Some(side) = f.side.as_ref().filter(|s| !s.is_empty()) {
        clauses.push("c.side=?".into());
        args.push(side.clone().into());
    }
    for (op, value) in [(">=", f.from), ("<", f.to)] {
        if let Some(value) = value {
            clauses.push(format!("c.ended{op}?"));
            args.push(value.into());
        }
    }
    if let Some(value) = f.rated {
        clauses.push("c.rated=?".into());
        args.push((value as i64).into());
    }
    let condition = clauses.join(" AND ");
    let mut statement=db.prepare(&format!("SELECT c.game_id,c.ended,c.time_class,c.rated,c.side,c.opponent,c.rating,c.opponent_rating,c.outcome,c.termination,c.opening,c.accuracy,g.plies,g.eco,strftime('%Y-%m',c.ended,'unixepoch'),strftime('%w',c.ended,'unixepoch'),a.summary FROM chesscom_games c JOIN games g INDEXED BY game_summary ON g.id=c.game_id LEFT JOIN game_analyses a INDEXED BY personal_analysis_summary ON a.game_id=c.game_id WHERE {condition} ORDER BY c.ended,c.game_id")).map_err(err)?;
    let rows=statement.query_map(rusqlite::params_from_iter(args),|r|Ok(json!({"id":r.get::<_,i64>(0)?,"ended":r.get::<_,i64>(1)?,"time_class":r.get::<_,String>(2)?,"rated":r.get::<_,bool>(3)?,"side":r.get::<_,String>(4)?,"opponent":r.get::<_,String>(5)?,"rating":r.get::<_,Option<i64>>(6)?,"opponent_rating":r.get::<_,Option<i64>>(7)?,"outcome":r.get::<_,String>(8)?,"termination":r.get::<_,String>(9)?,"opening":r.get::<_,String>(10)?,"accuracy":r.get::<_,Option<f64>>(11)?,"plies":r.get::<_,u64>(12)?,"eco":r.get::<_,String>(13)?,"month":r.get::<_,String>(14)?,"weekday":r.get::<_,String>(15)?,"analysis":r.get::<_,Option<String>>(16)?.and_then(|s|serde_json::from_str::<Value>(&s).ok())}))).map_err(err)?.collect::<std::result::Result<Vec<_>,_>>().map_err(err)?;
    let mut total = Group::default();
    let mut groups: BTreeMap<String, BTreeMap<String, Group>> = BTreeMap::new();
    let mut opening_sides: BTreeMap<String, BTreeMap<String, Group>> = BTreeMap::new();
    let mut opening_ecos: BTreeMap<String, BTreeMap<String, (String, String)>> = BTreeMap::new();
    let (mut streak, mut best_streak, mut opponent_sum, mut opponent_n, mut moves_sum) =
        (0, 0, 0i64, 0u64, 0u64);
    let mut detail = crate::analytics::empty();
    let mut detail_months: BTreeMap<String, Value> = BTreeMap::new();
    let mut analyzed = 0;
    let (mut cp_sum, mut cp_moves, mut blunders) = (0.0, 0u64, 0u64);
    for row in &rows {
        let outcome = row["outcome"].as_str().unwrap();
        let accuracy = row["accuracy"].as_f64();
        total.add(outcome, accuracy, None);
        if outcome == "win" {
            streak += 1;
            best_streak = best_streak.max(streak);
        } else {
            streak = 0;
        }
        if let Some(r) = row["opponent_rating"].as_i64() {
            opponent_sum += r;
            opponent_n += 1;
        }
        moves_sum += row["plies"].as_u64().unwrap().div_ceil(2);
        for field in ["side", "time_class", "opening", "termination", "weekday"] {
            groups
                .entry(field.into())
                .or_default()
                .entry(row[field].as_str().unwrap().into())
                .or_default()
                .add(outcome, accuracy, None);
        }
        opening_sides
            .entry(row["side"].as_str().unwrap().into())
            .or_default()
            .entry(row["opening"].as_str().unwrap().into())
            .or_default()
            .add(outcome, accuracy, None);
        let eco = row["eco"].as_str().unwrap_or("").trim();
        if eco.len() == 3 && eco.as_bytes()[0].is_ascii_uppercase() {
            let side_k = row["side"].as_str().unwrap().to_string();
            let open_k = row["opening"].as_str().unwrap().to_string();
            opening_ecos
                .entry(side_k)
                .or_default()
                .entry(open_k)
                .and_modify(|(lo, hi)| {
                    if eco < lo.as_str() {
                        *lo = eco.to_string();
                    }
                    if eco > hi.as_str() {
                        *hi = eco.to_string();
                    }
                })
                .or_insert_with(|| (eco.to_string(), eco.to_string()));
        }
        let period = format!(
            "{} · {}",
            row["month"].as_str().unwrap(),
            row["time_class"].as_str().unwrap()
        );
        groups
            .entry("months".into())
            .or_default()
            .entry(period.clone())
            .or_default()
            .add(
                outcome,
                accuracy,
                if row["rated"] == true {
                    row["rating"].as_i64()
                } else {
                    None
                },
            );
        let opponent_band = match row["opponent_rating"]
            .as_i64()
            .zip(row["rating"].as_i64())
            .map(|(o, p)| o - p)
        {
            Some(n) if n < -200 => "Over 200 lower",
            Some(n) if n < -50 => "51–200 lower",
            Some(n) if n <= 50 => "Within 50",
            Some(n) if n <= 200 => "51–200 higher",
            Some(_) => "Over 200 higher",
            None => "Unknown ratings",
        };
        let length = match row["plies"].as_u64().unwrap().div_ceil(2) {
            0..=20 => "1–20 moves",
            21..=40 => "21–40 moves",
            41..=60 => "41–60 moves",
            _ => "61+ moves",
        };
        let hour = format!(
            "{:02}",
            row["ended"]
                .as_i64()
                .unwrap()
                .div_euclid(3600)
                .rem_euclid(24)
        );
        for (key, label) in [
            ("opponent_strength", opponent_band),
            ("length", length),
            ("hour", hour.as_str()),
        ] {
            groups
                .entry(key.into())
                .or_default()
                .entry(label.into())
                .or_default()
                .add(outcome, accuracy, None);
        }
        let cached = &row["analysis"][row["side"].as_str().unwrap()]["analytics"];
        if cached["version"] == crate::analytics::VERSION {
            crate::analytics::merge(&mut detail, cached);
            crate::analytics::merge(
                detail_months
                    .entry(period)
                    .or_insert_with(crate::analytics::empty),
                cached,
            );
        }
        if !row["analysis"].is_null() {
            analyzed += 1;
            let summary = &row["analysis"][row["side"].as_str().unwrap()];
            cp_sum += summary["cp_loss_sum"].as_f64().unwrap_or(0.0);
            cp_moves += summary["compared_moves"].as_u64().unwrap_or(0);
            blunders += summary["large_losses"].as_u64().unwrap_or(0);
        }
    }
    let recent = rows
        .iter()
        .rev()
        .skip(f.offset.min(usize::MAX as u64) as usize)
        .take(50)
        .map(|r| {
            let mut r = r.clone();
            let analyzed = !r["analysis"].is_null();
            r["opening_exit"] = crate::game_phase::for_side(
                &r["analysis"]["opening_exit"],
                r["side"].as_str().unwrap_or(""),
            );
            r.as_object_mut().unwrap().remove("analysis");
            r["analyzed"] = json!(analyzed);
            r
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"training":crate::analytics::training_statistics(path)?,"detail":detail,"detail_months":detail_months,"total":total,"groups":groups,"opening_sides":opening_sides,"opening_ecos":opening_ecos,"games":recent,"offset":f.offset,"longest_win_streak":best_streak,"average_opponent":if opponent_n>0{Some(opponent_sum as f64/opponent_n as f64)}else{None},"average_moves":if !rows.is_empty(){Some(moves_sum as f64/rows.len() as f64)}else{None},"analyzed_games":analyzed,"mean_cp_loss":if cp_moves>0{Some(cp_sum/cp_moves as f64)}else{None},"compared_moves":cp_moves,"large_losses":blunders,"time_zone":"UTC"}),
    )
}

#[cfg(test)]
mod cooldown_tests {
    use super::*;
    #[test]
    fn retry_after_accepts_seconds_and_http_dates_with_safe_fallback() {
        let at = 784111770; // Sunday, 6 Nov 1994 08:49:30 GMT
        assert_eq!(retry_deadline(Some("120"), at), at + 120);
        for date in [
            "Sun, 06 Nov 1994 08:49:37 GMT",
            "Sunday, 06-Nov-94 08:49:37 GMT",
            "Sun Nov  6 08:49:37 1994",
        ] {
            assert_eq!(retry_deadline(Some(date), at), at + 7, "{date}");
        }
        assert_eq!(retry_deadline(Some("0"), at), at + 1);
        assert_eq!(
            retry_deadline(Some("Sun, 06 Nov 1994 08:49:37 GMT"), at + 100),
            at + 101
        );
        assert_eq!(retry_deadline(None, at), at + 60);
        assert_eq!(retry_deadline(Some("invalid"), at), at + 60);
        assert_eq!(retry_deadline(Some("999999999999999999999"), at), i64::MAX);
    }
}
