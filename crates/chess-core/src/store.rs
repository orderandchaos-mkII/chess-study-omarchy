use crate::chess::{self, Game, GameReader};
use crate::time_control;
use pgn_reader::Reader;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[cfg(unix)]
type FileIdentity = (u64, u64);
#[cfg(not(unix))]
type FileIdentity = (u64, u64);

fn file_identity(path: &Path) -> Option<FileIdentity> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

struct IdleConn {
    conn: Connection,
    identity: Option<FileIdentity>,
    tuned_for_search: bool,
}

struct PoolBucket {
    conns: Vec<IdleConn>,
    last_used: Instant,
}

const MAX_POOLED_PATHS: usize = 4;
const MAX_IDLE_PER_PATH: usize = 2;

fn pool() -> &'static Mutex<HashMap<PathBuf, PoolBucket>> {
    static POOL: OnceLock<Mutex<HashMap<PathBuf, PoolBucket>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

pub struct PooledConnection {
    path: PathBuf,
    identity: Option<FileIdentity>,
    tuned_for_search: bool,
    conn: Option<Connection>,
}

impl Deref for PooledConnection {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("pooled connection active")
    }
}

impl DerefMut for PooledConnection {
    fn deref_mut(&mut self) -> &mut Connection {
        self.conn.as_mut().expect("pooled connection active")
    }
}

impl Drop for PooledConnection {
    fn drop(&mut self) {
        let Some(conn) = self.conn.take() else {
            return;
        };
        conn.progress_handler(0, None::<fn() -> bool>);
        if !conn.is_autocommit() && conn.execute_batch("ROLLBACK;").is_err() {
            return;
        }
        if !conn.is_autocommit() || conn.busy_timeout(Duration::from_secs(5)).is_err() {
            return;
        }
        if file_identity(&self.path) != self.identity || self.identity.is_none() {
            return;
        }
        if let Ok(mut guard) = pool().lock() {
            if !guard.contains_key(&self.path)
                && guard.len() >= MAX_POOLED_PATHS
                && let Some(oldest) = guard
                    .iter()
                    .min_by_key(|(_, b)| b.last_used)
                    .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest);
            }
            let bucket = guard
                .entry(self.path.clone())
                .or_insert_with(|| PoolBucket {
                    conns: Vec::new(),
                    last_used: Instant::now(),
                });
            bucket.last_used = Instant::now();
            if bucket.conns.len() < MAX_IDLE_PER_PATH {
                bucket.conns.push(IdleConn {
                    conn,
                    identity: self.identity,
                    tuned_for_search: self.tuned_for_search,
                });
            }
        }
    }
}

/// Checks out a warm SQLite connection from the bounded per-path pool,
/// opening a fresh connection if none is idle or if the underlying file changed.
pub fn pooled(path: &Path) -> Result<PooledConnection> {
    let identity = file_identity(path);
    let reused = identity.and_then(|id| {
        let mut guard = pool().lock().ok()?;
        let bucket = guard.get_mut(path)?;
        bucket.last_used = Instant::now();
        while let Some(idle) = bucket.conns.pop() {
            if idle.identity == Some(id) {
                return Some(idle);
            }
        }
        None
    });
    if let Some(idle) = reused {
        return Ok(PooledConnection {
            path: path.to_path_buf(),
            identity,
            tuned_for_search: idle.tuned_for_search,
            conn: Some(idle.conn),
        });
    }
    let conn = open(path)?;
    Ok(PooledConnection {
        path: path.to_path_buf(),
        identity: file_identity(path),
        tuned_for_search: false,
        conn: Some(conn),
    })
}

fn pooled_for_search(path: &Path) -> Result<PooledConnection> {
    let mut conn = pooled(path)?;
    if !conn.tuned_for_search {
        conn.execute_batch(
            "PRAGMA cache_size=-65536; PRAGMA mmap_size=2147418112; PRAGMA temp_store=MEMORY;",
        )
        .map_err(err)?;
        conn.tuned_for_search = true;
    }
    Ok(conn)
}

pub fn open_with_timeout(path: &Path, timeout: Duration) -> Result<Connection> {
    let conn = Connection::open(path).map_err(err)?;
    conn.busy_timeout(timeout).map_err(err)?;
    conn.execute_batch("PRAGMA foreign_keys=ON;").map_err(err)?;
    let mode: String = conn
        .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
        .unwrap_or_default();
    if !mode.eq_ignore_ascii_case("wal") {
        conn.execute_batch("PRAGMA journal_mode=WAL;")
            .map_err(err)?;
    }
    Ok(conn)
}

pub fn open(path: &Path) -> Result<Connection> {
    open_with_timeout(path, Duration::from_secs(5))
}

pub fn write_transaction(conn: &mut Connection) -> Result<rusqlite::Transaction<'_>> {
    conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)
}

pub const CURRENT_SCHEMA_VERSION: u32 = 20;

pub fn initialize(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(err)?;
    }
    let mut db = open_with_timeout(path, Duration::from_secs(60))?;
    let initial: u32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(err)?;
    if initial > CURRENT_SCHEMA_VERSION {
        return Err(format!(
            "Database schema version {initial} is newer than this version of Chess Study ({CURRENT_SCHEMA_VERSION})."
        ));
    }
    if initial < CURRENT_SCHEMA_VERSION {
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(err)?;
        let version: u32 = tx
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(err)?;
        if version > CURRENT_SCHEMA_VERSION {
            return Err(format!(
                "Database schema version {version} is newer than this version of Chess Study ({CURRENT_SCHEMA_VERSION})."
            ));
        }
        if version < 10 {
            tx.execute_batch(include_str!("schema.sql")).map_err(err)?;
            let has_source = tx
                .prepare("PRAGMA table_info(games)")
                .map_err(err)?
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(err)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(err)?
                .iter()
                .any(|n| n == "source_record");
            if !has_source {
                tx.execute_batch("ALTER TABLE games ADD COLUMN source_record INTEGER;")
                    .map_err(err)?;
            }
            if version < 3 {
                tx.execute_batch("UPDATE games SET source_record=CAST(substr(pgn,instr(pgn,'[SourceRecord \"')+length('[SourceRecord \"')) AS INTEGER) WHERE source_record IS NULL AND instr(pgn,'[SourceRecord \"')>0;").map_err(err)?;
            }
            tx.execute_batch(
                "CREATE INDEX IF NOT EXISTS game_source_record ON games(collection,source_record);",
            )
            .map_err(err)?;
            let has_time_scope = tx
                .prepare("PRAGMA table_info(game_time_controls)")
                .map_err(err)?
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(err)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(err)?
                .iter()
                .any(|n| n == "collection");
            if !has_time_scope {
                tx.execute_batch("ALTER TABLE game_time_controls ADD COLUMN collection TEXT NOT NULL DEFAULT ''; ALTER TABLE game_time_controls ADD COLUMN date TEXT NOT NULL DEFAULT ''; ALTER TABLE game_time_controls ADD COLUMN result TEXT NOT NULL DEFAULT '*';").map_err(err)?;
                tx.execute_batch("UPDATE game_time_controls SET (collection,date,result)=(SELECT collection,date,result FROM games INDEXED BY game_summary WHERE id=game_id);").map_err(err)?;
            }
            let has_event_time = tx
                .prepare("PRAGMA table_info(game_time_controls)")
                .map_err(err)?
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(err)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(err)?
                .iter()
                .any(|n| n == "event_time_control");
            if !has_event_time {
                tx.execute_batch(
                    "ALTER TABLE game_time_controls ADD COLUMN event_time_control TEXT;",
                )
                .map_err(err)?;
            }
            tx.execute_batch("CREATE INDEX IF NOT EXISTS time_category_date ON game_time_controls(collection,category,date DESC,game_id DESC,result);
                CREATE INDEX IF NOT EXISTS time_category_result_date ON game_time_controls(collection,category,result,date DESC,game_id DESC);
                CREATE TRIGGER IF NOT EXISTS time_game_updated AFTER UPDATE OF collection,date,result ON games BEGIN UPDATE game_time_controls SET collection=NEW.collection,date=NEW.date,result=NEW.result WHERE game_id=NEW.id; DELETE FROM filtered_summaries WHERE collection IN (NEW.collection,OLD.collection); DELETE FROM explorer_summaries WHERE collection IN (NEW.collection,OLD.collection); END;").map_err(err)?;
            if version < 2 {
                tx.execute_batch("INSERT INTO databases(name,game_count) SELECT collection,COUNT(*) FROM games GROUP BY collection ON CONFLICT(name) DO UPDATE SET game_count=excluded.game_count;").map_err(err)?;
            }
        }
        if version < 11 {
            tx.execute_batch(crate::gym::SCHEMA).map_err(err)?;
            tx.execute_batch("CREATE TRIGGER IF NOT EXISTS gym_game_deleted AFTER DELETE ON games BEGIN DELETE FROM gym_cards WHERE source_key='game:'||OLD.id; DELETE FROM gym_sources WHERE source_key='game:'||OLD.id; END;").map_err(err)?;
        }
        if version < 12 {
            tx.execute_batch(crate::gym::discovery::SCHEMA)
                .map_err(err)?;
            tx.execute_batch("CREATE TRIGGER IF NOT EXISTS gym_tactic_game_deleted AFTER DELETE ON games BEGIN DELETE FROM gym_cards WHERE source_key='tactic:game:'||OLD.id; DELETE FROM gym_tactic_sources WHERE source_key='game:'||OLD.id; DELETE FROM gym_scans WHERE EXISTS(SELECT 1 FROM json_each(sources) WHERE json_extract(value,'$.key')='game:'||OLD.id); END;").map_err(err)?;
        }
        if version < 13 {
            let has_replay:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('gym_attempts') WHERE name='replay_of')",[],|r|r.get(0)).map_err(err)?;
            if !has_replay {
                tx.execute_batch(crate::gym::REPLAY_SCHEMA).map_err(err)?;
            }
        }
        if version < 14 {
            tx.execute_batch(
                "CREATE INDEX IF NOT EXISTS chesscom_game_source ON chesscom_games(game_id);",
            )
            .map_err(err)?;
        }
        if version < 15 {
            let has_engine:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('gym_tactic_sources') WHERE name='engine')",[],|r|r.get(0)).map_err(err)?;
            if !has_engine {
                tx.execute_batch(
                    "ALTER TABLE gym_tactic_sources ADD COLUMN engine TEXT NOT NULL DEFAULT '';",
                )
                .map_err(err)?;
            }
            let scan_sql: Option<String> = tx
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type='table' AND name='gym_scans'",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .map_err(err)?;
            if scan_sql
                .as_deref()
                .is_some_and(|sql| !sql.contains("CHECK"))
            {
                tx.execute_batch(
                    "DROP TRIGGER IF EXISTS gym_tactic_game_deleted;
                     CREATE TABLE gym_scans_new (
                       owner INTEGER PRIMARY KEY, generation TEXT NOT NULL,
                       state TEXT NOT NULL CHECK(state IN ('searching','complete','failed')),
                       sources TEXT NOT NULL, done INTEGER NOT NULL DEFAULT 0,
                       saved INTEGER NOT NULL DEFAULT 0, error TEXT NOT NULL DEFAULT ''
                     );
                     INSERT INTO gym_scans_new(owner,generation,state,sources,done,saved,error)
                     SELECT owner,generation,CASE WHEN state IN ('searching','complete','failed') THEN state ELSE 'failed' END,sources,done,saved,error FROM gym_scans;
                     DROP TABLE gym_scans;
                     ALTER TABLE gym_scans_new RENAME TO gym_scans;
                     CREATE TRIGGER gym_tactic_game_deleted AFTER DELETE ON games BEGIN
                       DELETE FROM gym_cards WHERE source_key='tactic:game:'||OLD.id;
                       DELETE FROM gym_tactic_sources WHERE source_key='game:'||OLD.id;
                       DELETE FROM gym_scans WHERE EXISTS(SELECT 1 FROM json_each(sources) WHERE json_extract(value,'$.key')='game:'||OLD.id);
                     END;"
                ).map_err(err)?;
            }
        }
        if version < 16 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS master_sessions (
                   id TEXT PRIMARY KEY,
                   game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
                   side TEXT NOT NULL CHECK(side IN ('white','black')),
                   start_ply INTEGER NOT NULL DEFAULT 0,
                   seconds INTEGER NOT NULL CHECK(seconds >= 0),
                   cursor INTEGER NOT NULL DEFAULT 0,
                   guessed_move TEXT,
                   audio_json TEXT,
                   revealed INTEGER NOT NULL DEFAULT 0,
                   started_at INTEGER NOT NULL,
                   review_json TEXT NOT NULL DEFAULT '[]',
                   updated INTEGER NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS master_sessions_updated
                   ON master_sessions(updated DESC, id DESC);
                 CREATE TABLE IF NOT EXISTS repertoire_progress (
                   chapter_id INTEGER NOT NULL REFERENCES chapters(id) ON DELETE CASCADE,
                   line_id TEXT NOT NULL,
                   revision INTEGER NOT NULL,
                   node INTEGER NOT NULL,
                   attempts INTEGER NOT NULL DEFAULT 0,
                   correct INTEGER NOT NULL DEFAULT 0,
                   consecutive_correct INTEGER NOT NULL DEFAULT 0,
                   last_practiced INTEGER NOT NULL,
                   PRIMARY KEY(chapter_id, line_id, revision, node)
                 ) WITHOUT ROWID;",
            )
            .map_err(err)?;
            let has_aliases: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('chesscom_accounts') WHERE name='aliases')",
                    [],
                    |r| r.get(0),
                )
                .map_err(err)?;
            if !has_aliases {
                tx.execute_batch(
                    "ALTER TABLE chesscom_accounts ADD COLUMN aliases TEXT NOT NULL DEFAULT '[]';",
                )
                .map_err(err)?;
            }
        }
        if version < 17 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS studies (
                   id INTEGER PRIMARY KEY,
                   title TEXT NOT NULL,
                   source_game_id INTEGER REFERENCES games(id) ON DELETE SET NULL,
                   is_draft INTEGER NOT NULL DEFAULT 0,
                   pgn TEXT NOT NULL,
                   updated INTEGER NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS studies_updated
                   ON studies(updated DESC, id DESC);
                 CREATE INDEX IF NOT EXISTS studies_source_game
                   ON studies(source_game_id, updated DESC);",
            )
            .map_err(err)?;
        }
        if version < 18 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS lichess_broadcast_archives (
                   url TEXT PRIMARY KEY,
                   month TEXT NOT NULL,
                   etag TEXT,
                   last_modified TEXT,
                   min_elo INTEGER NOT NULL,
                   speeds TEXT NOT NULL DEFAULT '',
                   complete INTEGER NOT NULL DEFAULT 0,
                   imported INTEGER NOT NULL DEFAULT 0,
                   synced_at INTEGER NOT NULL
                 );",
            )
            .map_err(err)?;
        }
        if version < 19 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS lichess_puzzles (
                   id TEXT PRIMARY KEY,
                   fen TEXT NOT NULL,
                   last_move TEXT NOT NULL,
                   solution TEXT NOT NULL,
                   rating INTEGER NOT NULL,
                   popularity INTEGER NOT NULL DEFAULT 0,
                   plays INTEGER NOT NULL DEFAULT 0,
                   themes TEXT NOT NULL DEFAULT '',
                   opening_tags TEXT NOT NULL DEFAULT '',
                   game_url TEXT NOT NULL DEFAULT '',
                   pgn TEXT NOT NULL DEFAULT '',
                   daily_date TEXT
                 );
                 CREATE INDEX IF NOT EXISTS lichess_puzzles_rating
                   ON lichess_puzzles(rating, popularity DESC);
                 CREATE INDEX IF NOT EXISTS lichess_puzzles_daily
                   ON lichess_puzzles(daily_date);
                 CREATE TABLE IF NOT EXISTS lichess_puzzle_attempts (
                   id INTEGER PRIMARY KEY,
                   puzzle_id TEXT NOT NULL,
                   rating INTEGER NOT NULL,
                   solved INTEGER NOT NULL,
                   rated INTEGER NOT NULL DEFAULT 1,
                   rating_before INTEGER NOT NULL,
                   rating_after INTEGER NOT NULL,
                   themes TEXT NOT NULL DEFAULT '',
                   attempted_at INTEGER NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS lichess_puzzle_attempts_puzzle
                   ON lichess_puzzle_attempts(puzzle_id, attempted_at DESC);
                 CREATE INDEX IF NOT EXISTS lichess_puzzle_attempts_time
                   ON lichess_puzzle_attempts(attempted_at DESC, id DESC);",
            )
            .map_err(err)?;
        }
        if version < 20 {
            tx.execute_batch(
                "CREATE TABLE master_sessions_new (
                   id TEXT PRIMARY KEY,
                   game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
                   side TEXT NOT NULL CHECK(side IN ('white','black')),
                   start_ply INTEGER NOT NULL DEFAULT 0,
                   seconds INTEGER NOT NULL CHECK(seconds >= 0),
                   cursor INTEGER NOT NULL DEFAULT 0,
                   guessed_move TEXT,
                   audio_json TEXT,
                   revealed INTEGER NOT NULL DEFAULT 0,
                   started_at INTEGER NOT NULL,
                   review_json TEXT NOT NULL DEFAULT '[]',
                   updated INTEGER NOT NULL
                 );
                 INSERT INTO master_sessions_new(
                   id,game_id,side,start_ply,seconds,cursor,guessed_move,audio_json,revealed,started_at,review_json,updated
                 )
                 SELECT id,game_id,side,start_ply,seconds,cursor,guessed_move,audio_json,revealed,started_at,review_json,updated
                 FROM master_sessions;
                 DROP TABLE master_sessions;
                 ALTER TABLE master_sessions_new RENAME TO master_sessions;
                 CREATE INDEX IF NOT EXISTS master_sessions_updated
                   ON master_sessions(updated DESC, id DESC);",
            )
            .map_err(err)?;
        }
        tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)
            .map_err(err)?;
        tx.commit().map_err(err)?;
        let _ = db.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
    }
    let clocks_ready:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE name='time_controls_v1' AND value='complete')",[],|r|r.get(0)).map_err(err)?;
    if !clocks_ready {
        backfill_time_controls(&mut db)?;
    }
    crate::personal_analysis::backfill_phases(path)?;
    Ok(())
}

fn backfill_time_controls(db: &mut Connection) -> Result<()> {
    let mut last = 0i64;
    loop {
        // Only headers are examined; the existing position index is untouched.
        let rows=db.prepare("SELECT g.id,g.event,g.pgn FROM games g LEFT JOIN game_time_controls t ON t.game_id=g.id WHERE g.id>? AND t.game_id IS NULL ORDER BY g.id LIMIT 10000").map_err(err)?
            .query_map([last],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).map_err(err)?
            .collect::<std::result::Result<Vec<_>,_>>().map_err(err)?;
        if rows.is_empty() {
            break;
        }
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(err)?;
        {
            let mut insert=tx.prepare("INSERT OR IGNORE INTO game_time_controls(game_id,category,source,time_control,event_time_control,collection,date,result) SELECT ?,?,?,?,?,collection,date,result FROM games INDEXED BY game_summary WHERE id=?").map_err(err)?;
            for (id, event, pgn) in &rows {
                let control = pgn
                    .lines()
                    .take_while(|line| !line.trim().is_empty())
                    .find_map(|line| {
                        line.strip_prefix("[TimeControl \"")
                            .and_then(|value| value.strip_suffix("\"]"))
                    });
                let tournament = pgn
                    .lines()
                    .take_while(|line| !line.trim().is_empty())
                    .find_map(|line| {
                        line.strip_prefix("[EventTimeControl \"")
                            .and_then(|value| value.strip_suffix("\"]"))
                    });
                let classification =
                    time_control::classify_with_tournament(control, event, tournament);
                insert
                    .execute(params![
                        id,
                        classification.category,
                        classification.source,
                        control,
                        tournament,
                        id
                    ])
                    .map_err(err)?;
                last = *id;
            }
        }
        tx.commit().map_err(err)?;
        db.execute_batch("PRAGMA wal_checkpoint(PASSIVE);")
            .map_err(err)?;
    }
    db.execute("INSERT INTO settings(name,value) VALUES('time_controls_v1','complete') ON CONFLICT(name) DO UPDATE SET value=excluded.value",[]).map_err(err)?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Filters {
    pub collection: String,
    pub fen: Option<String>,
    #[serde(default)]
    pub variations: bool,
    #[serde(default)]
    pub games_only: bool,
    pub player: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chesscom_account: Option<i64>,
    pub color: Option<String>,
    pub eco_from: Option<String>,
    pub eco_to: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub event: Option<String>,
    pub result: Option<String>,
    pub time_category: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub time_categories: Vec<String>,
    pub min_elo: Option<i64>,
    pub max_elo: Option<i64>,
    pub min_plies: Option<i64>,
    pub max_plies: Option<i64>,
    pub annotation: Option<String>,
    #[serde(default)]
    pub offset: i64,
}

impl Filters {
    /// Returns validated, sorted, deduplicated time-control categories from
    /// `time_category` and `time_categories`.
    pub fn effective_time_categories(&self) -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |raw: &str| -> Result<()> {
            let cat = raw.trim();
            if cat.is_empty() {
                return Ok(());
            }
            if !time_control::CATEGORIES.contains(&cat) {
                return Err("Unknown time-control category".into());
            }
            if !out.iter().any(|c| c == cat) {
                out.push(cat.to_string());
            }
            Ok(())
        };
        if let Some(cat) = self.time_category.as_deref() {
            push(cat)?;
        }
        for cat in &self.time_categories {
            push(cat)?;
        }
        out.sort();
        Ok(out)
    }
}

fn conditions(f: &Filters, need_position: bool) -> Result<(String, Vec<Value>)> {
    let mut clauses = vec!["g.collection=?".to_owned()];
    let mut values = vec![Value::Text(f.collection.clone())];
    if need_position {
        clauses.push("o.position=?".into());
        values.push(Value::Blob(chess::position_key(
            f.fen.as_deref().ok_or("Position required")?,
        )?));
        if !f.variations {
            clauses.push("o.mainline=1".into());
        }
    }
    if let Some(account) = f.chesscom_account {
        values.push(account.into());
        if let Some(side) = f
            .color
            .as_deref()
            .filter(|s| matches!(*s, "white" | "black"))
        {
            clauses.push(
                "g.id IN (SELECT game_id FROM chesscom_games WHERE account=? AND side=?)".into(),
            );
            values.push(side.to_owned().into());
        } else {
            clauses.push("g.id IN (SELECT game_id FROM chesscom_games WHERE account=?)".into());
        }
    } else if let Some(player) = f.player.as_ref().filter(|s| !s.is_empty()) {
        let player = player.to_lowercase();
        match f.color.as_deref() {
            Some("white") => {
                clauses.push("g.white_key=?".into());
                values.push(player.into());
            }
            Some("black") => {
                clauses.push("g.black_key=?".into());
                values.push(player.into());
            }
            _ => {
                clauses.push("(g.white_key=? OR g.black_key=?)".into());
                values.push(player.clone().into());
                values.push(player.into());
            }
        }
    }
    if let Some(q) = f.query.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let needle = q.to_lowercase();
        let needle_opening = needle.replace(['-', '_'], " ");
        let mut or_parts = vec![
            "instr(g.white_key,?)>0".to_string(),
            "instr(g.black_key,?)>0".to_string(),
            "instr(lower(g.eco),?)>0".to_string(),
            "instr(lower(g.event),?)>0".to_string(),
            "EXISTS(SELECT 1 FROM chesscom_games cg WHERE cg.game_id=g.id AND (instr(replace(replace(lower(cg.opening),'-',' '),'_',' '),?)>0 OR instr(lower(cg.opponent),?)>0))".to_string(),
        ];
        values.push(needle.clone().into());
        values.push(needle.clone().into());
        values.push(needle.clone().into());
        values.push(needle.clone().into());
        values.push(needle_opening.into());
        values.push(needle.into());
        for (lo, hi) in crate::openings::eco_ranges_matching_query(q) {
            or_parts.push("(g.eco>=? AND g.eco<=?)".into());
            values.push(lo.to_string().into());
            values.push(hi.to_string().into());
        }
        let ecos = crate::openings::ecos_matching_query(q);
        if !ecos.is_empty() {
            let ph = vec!["?"; ecos.len()].join(",");
            or_parts.push(format!("g.eco IN ({ph})"));
            for eco in ecos {
                values.push(eco.to_string().into());
            }
        }
        clauses.push(format!("({})", or_parts.join(" OR ")));
    }
    for (field, op, value) in [
        ("eco", ">=", &f.eco_from),
        ("eco", "<=", &f.eco_to),
        ("date", ">=", &f.date_from),
        ("date", "<=", &f.date_to),
        ("result", "=", &f.result),
    ] {
        if let Some(value) = value.as_ref().filter(|s| !s.is_empty()) {
            clauses.push(format!("g.{field}{op}?"));
            values.push(value.clone().into());
        }
    }
    if let Some(value) = f.event.as_ref().filter(|s| !s.is_empty()) {
        clauses.push("instr(lower(g.event),?)>0".into());
        values.push(value.to_lowercase().into());
    }
    if let Some(value) = f.annotation.as_ref().filter(|s| !s.is_empty()) {
        clauses.push("instr(lower(g.annotations),?)>0".into());
        values.push(value.to_lowercase().into());
    }
    let categories = f.effective_time_categories()?;
    if categories.len() == 1 {
        clauses.push(
            if need_position {
                "EXISTS(SELECT 1 FROM game_time_controls t WHERE t.game_id=g.id AND t.category=?)"
            } else {
                "g.id IN (SELECT game_id FROM game_time_controls WHERE category=?)"
            }
            .into(),
        );
        values.push(categories[0].clone().into());
    } else if categories.len() > 1 {
        let placeholders = vec!["?"; categories.len()].join(",");
        if need_position {
            clauses.push(format!(
                "EXISTS(SELECT 1 FROM game_time_controls t WHERE t.game_id=g.id AND t.category IN ({placeholders}))"
            ));
        } else {
            clauses.push(format!(
                "g.id IN (SELECT game_id FROM game_time_controls WHERE collection=? AND category IN ({placeholders}))"
            ));
            values.push(Value::Text(f.collection.clone()));
        }
        for category in categories {
            values.push(category.into());
        }
    }
    for (field, op, value) in [
        ("white_elo", ">=", f.min_elo),
        ("black_elo", ">=", f.min_elo),
        ("white_elo", "<=", f.max_elo),
        ("black_elo", "<=", f.max_elo),
        ("plies", ">=", f.min_plies),
        ("plies", "<=", f.max_plies),
    ] {
        if let Some(value) = value {
            clauses.push(format!("g.{field}{op}?"));
            values.push(value.into());
        }
    }
    Ok((clauses.join(" AND "), values))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GameSummary {
    pub id: i64,
    pub node: usize,
    pub white: String,
    pub black: String,
    pub event: String,
    pub date: String,
    pub result: String,
    pub eco: String,
    #[serde(default)]
    pub opening: String,
    #[serde(default)]
    pub plies: u64,
    #[serde(default)]
    pub time_category: String,
    #[serde(default)]
    pub time_source: String,
    #[serde(default)]
    pub time_control: Option<String>,
    #[serde(default)]
    pub reviewed: bool,
    #[serde(default)]
    pub event_time_control: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Continuation {
    pub uci: String,
    pub san: String,
    pub games: u64,
    pub white: u64,
    pub draws: u64,
    pub black: u64,
    pub unfinished: u64,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcomes {
    pub white: u64,
    pub draws: u64,
    pub black: u64,
    pub unfinished: u64,
}
impl Outcomes {
    pub fn total(&self) -> u64 {
        self.white + self.draws + self.black + self.unfinished
    }
    fn subtract(&self, known: &Self) -> Result<Self> {
        let subtract = |all: u64, part: u64| {
            all.checked_sub(part)
                .ok_or_else(|| "Inconsistent cached outcome counts".to_string())
        };
        Ok(Self {
            white: subtract(self.white, known.white)?,
            draws: subtract(self.draws, known.draws)?,
            black: subtract(self.black, known.black)?,
            unfinished: subtract(self.unfinished, known.unfinished)?,
        })
    }
}
fn count_outcomes(db: &Connection, rows: &str, values: &[Value]) -> Result<Outcomes> {
    let sql = format!(
        "SELECT COALESCE(SUM(result='1-0'),0),COALESCE(SUM(result='1/2-1/2'),0),COALESCE(SUM(result='0-1'),0),COALESCE(SUM(result NOT IN ('1-0','1/2-1/2','0-1')),0) FROM ({rows})"
    );
    db.query_row(&sql, params_from_iter(values.iter()), |r| {
        Ok(Outcomes {
            white: r.get(0)?,
            draws: r.get(1)?,
            black: r.get(2)?,
            unfinished: r.get(3)?,
        })
    })
    .map_err(err)
}
fn legacy_continuations_ready() -> bool {
    true
}
#[derive(Serialize, Deserialize)]
struct ExplorerSummary {
    total: u64,
    continuations: Vec<Continuation>,
    #[serde(default)]
    first_page: Option<Vec<GameSummary>>,
    #[serde(default)]
    outcomes: Option<Outcomes>,
    #[serde(default = "legacy_continuations_ready")]
    continuations_ready: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct SearchResult {
    pub games: Vec<GameSummary>,
    pub total: u64,
    pub outcomes: Outcomes,
    pub continuations: Vec<Continuation>,
    pub elapsed_ms: f64,
    pub query_ms: [f64; 3],
    pub cache_hit: bool,
}

pub fn search(
    path: &Path,
    filters: &Filters,
    cancel: std::sync::Arc<AtomicBool>,
) -> Result<SearchResult> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Search cancelled".into());
    }
    let start = Instant::now();
    let db = pooled_for_search(path)?;
    db.progress_handler(2000, Some(move || cancel.load(Ordering::Relaxed)));
    db.execute_batch("BEGIN;").map_err(err)?;
    let positional = filters.fen.as_ref().is_some_and(|s| !s.is_empty());
    let (condition, values) = conditions(filters, positional)?;
    let cacheable = positional && values.len() == 2;
    let time_categories = filters.effective_time_categories()?;
    let time_filtered = !time_categories.is_empty();
    let single_time_category = (time_categories.len() == 1).then(|| time_categories[0].as_str());
    let collection_games = db
        .query_row(
            "SELECT game_count FROM databases WHERE name=?",
            [&filters.collection],
            |r| r.get::<_, u64>(0),
        )
        .optional()
        .map_err(err)?
        .unwrap_or(0);
    let filtered_key = if !cacheable {
        let mut normalized = filters.clone();
        normalized.offset = 0;
        normalized.games_only = false;
        if time_categories.len() == 1 {
            normalized.time_category = Some(time_categories[0].clone());
            normalized.time_categories.clear();
        } else {
            normalized.time_category = None;
            normalized.time_categories = time_categories.clone();
        }
        if positional {
            normalized.fen = Some(
                chess::position_key(filters.fen.as_deref().unwrap())?
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect(),
            );
        }
        Some(serde_json::to_string(&normalized).map_err(err)?)
    } else {
        None
    };
    let cached: Option<ExplorerSummary> = if let Some(key) = &filtered_key {
        let data:Option<String>=db.query_row("SELECT data FROM filtered_summaries WHERE collection=? AND filter=? AND game_count=?",params![filters.collection,key,collection_games],|r|r.get(0)).optional().map_err(err)?;
        data.and_then(|text| serde_json::from_str(&text).ok())
    } else if cacheable {
        let data:Option<String>=db.query_row("SELECT data FROM explorer_summaries WHERE collection=? AND position=? AND variations=? AND game_count=?",params![filters.collection,&values[1],filters.variations,collection_games],|r|r.get(0)).optional().map_err(err)?;
        data.and_then(|text| serde_json::from_str(&text).ok())
    } else {
        None
    };
    let length_filtered = filters.min_plies.is_some() || filters.max_plies.is_some();
    let from = if !positional && (time_filtered || length_filtered) {
        "games g INDEXED BY game_summary"
    } else if !positional {
        "games g"
    } else if filters.player.as_ref().is_some_and(|p| !p.is_empty()) {
        "games g CROSS JOIN occurrences o ON g.id=o.game_id"
    } else {
        "occurrences o JOIN games g INDEXED BY game_summary ON g.id=o.game_id"
    };
    let node = if positional { "MIN(o.node)" } else { "0" };
    let group = if positional { "GROUP BY o.game_id" } else { "" };
    let page_started = Instant::now();
    let chronological = cacheable
        && cached.as_ref().is_some_and(|c| {
            c.total > 0
                && (filters.offset.max(0) as u64 + 50).saturating_mul(collection_games) / c.total
                    < 5000
        });
    let simple_time = single_time_category.is_some()
        && filters.chesscom_account.is_none()
        && [
            &filters.player,
            &filters.query,
            &filters.eco_from,
            &filters.eco_to,
            &filters.date_from,
            &filters.date_to,
            &filters.event,
            &filters.annotation,
        ]
        .iter()
        .all(|s| s.as_ref().is_none_or(|s| s.is_empty()))
        && [
            filters.min_elo,
            filters.max_elo,
            filters.min_plies,
            filters.max_plies,
        ]
        .iter()
        .all(Option::is_none);
    // The time/date index can serve ordered pages directly. For rare positions,
    // keep starting from the position index instead of walking unrelated games.
    let unfiltered: Option<ExplorerSummary> = if positional && simple_time {
        let data:Option<String>=db.query_row("SELECT data FROM explorer_summaries WHERE collection=? AND position=? AND variations=? AND game_count=?",params![filters.collection,&values[1],filters.variations,collection_games],|r|r.get(0)).optional().map_err(err)?;
        data.and_then(|text| serde_json::from_str(&text).ok())
    } else {
        None
    };
    let broad_position = unfiltered
        .as_ref()
        .is_some_and(|summary| summary.total > 10000);
    let ordered_time = simple_time && (!positional || broad_position);
    let mut time_values = vec![
        Value::Text(filters.collection.clone()),
        Value::Text(single_time_category.unwrap_or_default().to_string()),
    ];
    let mut time_condition = "t.collection=?1 AND t.category=?2".to_string();
    let outcome = filters.result.as_ref().filter(|s| !s.is_empty());
    if let Some(result) = outcome {
        time_values.push(result.clone().into());
        time_condition.push_str(" AND t.result=?3");
    }
    let time_index = if outcome.is_some() {
        "time_category_result_date"
    } else {
        "time_category_date"
    };
    let time_count_condition = time_condition.clone();
    let time_count_values = time_values.clone();
    let mut time_node = "0".to_string();
    if positional {
        time_values.push(values[1].clone());
        let slot = time_values.len();
        // Both explicit scope values keep game_id usable in the position index.
        // Leaving mainline unconstrained can scan a common position per game.
        let scope = if filters.variations {
            " AND p.mainline IN (0,1)"
        } else {
            " AND p.mainline=1"
        };
        let matching = format!("p.game_id=t.game_id AND p.position=?{slot}{scope}");
        time_node = format!("(SELECT MIN(p.node) FROM occurrences p WHERE {matching})");
        time_condition.push_str(&format!(
            " AND EXISTS(SELECT 1 FROM occurrences p WHERE {matching})"
        ));
    }
    // Unknown is most of the legacy corpus. With complete category coverage and
    // current all-game statistics, subtract the small known set instead of
    // visiting hundreds of thousands of continuations again.
    let cached_outcomes = cached
        .as_ref()
        .and_then(|c| c.outcomes.as_ref())
        .filter(|o| cached.as_ref().is_some_and(|c| o.total() == c.total));
    let moves_ready = cached.as_ref().is_some_and(|c| c.continuations_ready);
    let unknown_complement = ordered_time
        && positional
        && (cached_outcomes.is_none() || (!filters.games_only && !moves_ready))
        && outcome.is_none()
        && single_time_category == Some("unknown")
        && unfiltered.as_ref().is_some_and(|c| {
            c.outcomes.as_ref().is_some_and(|o| o.total() == c.total)
                && (filters.games_only || c.continuations_ready)
        })
        && db
            .query_row(
                "SELECT COUNT(*) FROM game_time_controls WHERE collection=? AND category='unknown'",
                [&filters.collection],
                |r| r.get::<_, u64>(0),
            )
            .map_err(err)?
            > collection_games / 2
        && db
            .query_row(
                "SELECT COUNT(*) FROM game_time_controls WHERE collection=?",
                [&filters.collection],
                |r| r.get::<_, u64>(0),
            )
            .map_err(err)?
            == collection_games;
    let sql = if ordered_time {
        // Materialize the 50 IDs before loading display fields, so a deep page
        // never reads all the skipped games from the large PGN table.
        format!(
            "WITH page AS MATERIALIZED (SELECT t.game_id,t.date,{time_node} AS matched_node FROM game_time_controls t INDEXED BY {time_index} WHERE {time_condition} ORDER BY t.date DESC,t.game_id DESC LIMIT 50 OFFSET {}) SELECT g.id,page.matched_node,g.white,g.black,g.event,g.date,g.result,g.eco FROM page CROSS JOIN games g ON g.id=page.game_id ORDER BY page.date DESC,page.game_id DESC",
            filters.offset.max(0)
        )
    } else if chronological {
        let scope = if filters.variations {
            " AND o.mainline IN (0,1)"
        } else {
            " AND o.mainline=1"
        };
        format!(
            "SELECT g.id,(SELECT MIN(o.node) FROM occurrences o WHERE o.game_id=g.id AND o.position=?2{scope}),g.white,g.black,g.event,g.date,g.result,g.eco FROM games g INDEXED BY game_date WHERE g.collection=?1 AND EXISTS(SELECT 1 FROM occurrences o WHERE o.game_id=g.id AND o.position=?2{scope}) ORDER BY g.date DESC,g.id DESC LIMIT 50 OFFSET {}",
            filters.offset.max(0)
        )
    } else {
        format!(
            "SELECT g.id,{node},g.white,g.black,g.event,g.date,g.result,g.eco FROM {from} WHERE {condition} {group} ORDER BY g.date DESC,g.id DESC LIMIT 50 OFFSET {}",
            filters.offset.max(0)
        )
    };
    let first_page = filters.offset <= 0;
    let cached_page = cached
        .as_ref()
        .filter(|_| first_page)
        .and_then(|c| c.first_page.as_ref());
    let run_page_query = |db: &Connection| -> Result<Vec<GameSummary>> {
        let mut statement = db.prepare(&sql).map_err(err)?;
        let rows = statement
            .query_map(
                params_from_iter(if ordered_time {
                    time_values.iter()
                } else {
                    values.iter()
                }),
                |row| {
                    Ok(GameSummary {
                        id: row.get(0)?,
                        node: row.get(1)?,
                        white: row.get(2)?,
                        black: row.get(3)?,
                        event: row.get(4)?,
                        date: row.get(5)?,
                        result: row.get(6)?,
                        eco: row.get(7)?,
                        opening: String::new(),
                        plies: 0,
                        reviewed: false,
                        time_category: String::new(),
                        time_source: String::new(),
                        time_control: None,
                        event_time_control: None,
                    })
                },
            )
            .map_err(err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(err)?;
        Ok(rows)
    };
    let mut from_cache = cached_page.is_some();
    let mut games = if let Some(page) = cached_page {
        page.clone()
    } else {
        run_page_query(&db)?
    };
    // Refresh even legacy cached pages from the small covering metadata index;
    // fall back to a live page query if a cached game ID was deleted/replaced.
    let mut metadata=db.prepare("SELECT COALESCE(t.category,'unknown'),COALESCE(t.source,'unknown'),t.time_control,t.event_time_control,g.plies,EXISTS(SELECT 1 FROM game_analyses a WHERE a.game_id=g.id),(SELECT cg.opening FROM chesscom_games cg WHERE cg.game_id=g.id LIMIT 1) FROM games g INDEXED BY game_summary LEFT JOIN game_time_controls t ON t.game_id=g.id WHERE g.id=?").map_err(err)?;
    loop {
        let mut missing = false;
        for game in &mut games {
            let row = metadata
                .query_row([game.id], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get::<_, Option<String>>(6)?,
                    ))
                })
                .optional()
                .map_err(err)?;
            let Some((category, source, control, tournament, plies, reviewed, cg_opening)) = row
            else {
                missing = true;
                break;
            };
            game.time_category = category;
            game.time_source = source;
            game.time_control = control;
            game.event_time_control = tournament;
            game.plies = plies;
            game.reviewed = reviewed;
            let raw_open = cg_opening.unwrap_or_default();
            let trimmed = raw_open.trim();
            game.opening = if !trimmed.is_empty() {
                trimmed.to_string()
            } else {
                crate::openings::name_for_eco(&game.eco)
                    .unwrap_or("")
                    .to_string()
            };
        }
        if missing && from_cache {
            from_cache = false;
            games = run_page_query(&db)?;
            continue;
        }
        break;
    }
    let page_ms = page_started.elapsed().as_secs_f64() * 1000.0;
    let count_started = Instant::now();
    let outcomes = if let Some(counts) = cached_outcomes {
        counts.clone()
    } else if simple_time && !positional {
        count_outcomes(
            &db,
            &format!("SELECT t.result FROM game_time_controls t WHERE {time_count_condition}"),
            &time_count_values,
        )?
    } else if ordered_time {
        let condition = if unknown_complement {
            time_condition.replace("t.category=?2", "t.category<>?2")
        } else {
            time_condition.clone()
        };
        let counts = count_outcomes(
            &db,
            &format!("SELECT t.result FROM game_time_controls t WHERE {condition}"),
            &time_values,
        )?;
        if unknown_complement {
            unfiltered
                .as_ref()
                .unwrap()
                .outcomes
                .as_ref()
                .unwrap()
                .subtract(&counts)?
        } else {
            counts
        }
    } else {
        let count_from = if !positional && values.len() == 1 {
            "games g INDEXED BY game_summary"
        } else {
            from
        };
        count_outcomes(
            &db,
            &format!("SELECT g.result FROM {count_from} WHERE {condition} {group}"),
            &values,
        )?
    };
    let total = outcomes.total();
    let count_ms = count_started.elapsed().as_secs_f64() * 1000.0;
    let moves_started = Instant::now();
    let mut continuations = if filters.games_only {
        vec![]
    } else {
        cached
            .as_ref()
            .map(|c| c.continuations.clone())
            .unwrap_or_default()
    };
    if positional && !moves_ready && !filters.games_only {
        let scope = if filters.variations {
            ""
        } else {
            " AND e.mainline=1"
        };
        let inner = if ordered_time {
            let mainline = if filters.variations {
                " AND o.mainline IN (0,1)"
            } else {
                " AND o.mainline=1"
            };
            let position_index = "INDEXED BY occurrence_position";
            let condition = if unknown_complement {
                time_count_condition.replace("t.category=?2", "t.category<>?2")
            } else {
                time_count_condition.clone()
            };
            format!(
                "SELECT DISTINCT t.game_id,e.uci,t.result FROM game_time_controls t INDEXED BY {time_index} CROSS JOIN occurrences o {position_index} ON o.game_id=t.game_id AND o.position=?{}{mainline} CROSS JOIN continuations e ON e.game_id=o.game_id AND e.node=o.node WHERE {condition} AND e.uci<>'0000'{scope}",
                time_values.len()
            )
        } else {
            format!(
                "SELECT DISTINCT g.id,e.uci,g.result FROM {from} JOIN continuations e ON e.game_id=o.game_id AND e.node=o.node WHERE {condition} AND e.uci<>'0000'{scope}"
            )
        };
        let sql = format!(
            "SELECT uci,COUNT(*),SUM(result='1-0'),SUM(result='1/2-1/2'),SUM(result='0-1'),SUM(result NOT IN ('1-0','1/2-1/2','0-1')) FROM ({inner}) GROUP BY uci ORDER BY COUNT(*) DESC,uci"
        );
        let mut statement = db.prepare(&sql).map_err(err)?;
        let rows = statement
            .query_map(
                params_from_iter(if ordered_time {
                    time_values.iter()
                } else {
                    values.iter()
                }),
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, u64>(2)?,
                        r.get::<_, u64>(3)?,
                        r.get::<_, u64>(4)?,
                        r.get::<_, u64>(5)?,
                    ))
                },
            )
            .map_err(err)?;
        let board = chess::board_state(filters.fen.as_ref().unwrap())?;
        for row in rows {
            let (uci, games, white, draws, black, unfinished) = row.map_err(err)?;
            let san = board
                .legal_moves
                .iter()
                .find(|m| m.uci == uci)
                .map(|m| m.san.clone())
                .unwrap_or_else(|| uci.clone());
            continuations.push(Continuation {
                uci,
                san,
                games,
                white,
                draws,
                black,
                unfinished,
            });
        }
        if unknown_complement {
            continuations =
                unknown_continuations(&unfiltered.as_ref().unwrap().continuations, &continuations)?;
        }
    }
    let moves_ms = moves_started.elapsed().as_secs_f64() * 1000.0;
    db.execute_batch("COMMIT;").map_err(err)?;
    let cache_hit = cached_outcomes.is_some() && (filters.games_only || !positional || moves_ready);
    if !cache_hit || (first_page && cached_page.is_none()) {
        // A picker can cache outcomes without pretending it computed move statistics.
        let saved_moves = if filters.games_only {
            cached
                .as_ref()
                .map(|c| c.continuations.clone())
                .unwrap_or_default()
        } else {
            continuations.clone()
        };
        let first_page = if first_page {
            Some(games.clone())
        } else {
            cached.as_ref().and_then(|c| c.first_page.clone())
        };
        let data = serde_json::to_string(&ExplorerSummary {
            total,
            continuations: saved_moves,
            first_page,
            outcomes: Some(outcomes.clone()),
            continuations_ready: moves_ready || (!filters.games_only && positional),
        })
        .map_err(err)?;
        // A concurrent import may own the writer. Return the correct snapshot
        // immediately instead of delaying the user just to write a cache.
        db.busy_timeout(std::time::Duration::ZERO).map_err(err)?;
        if let Some(key) = &filtered_key {
            let _=db.execute("INSERT INTO filtered_summaries(collection,filter,game_count,data) VALUES(?,?,?,?) ON CONFLICT(collection,filter) DO UPDATE SET game_count=excluded.game_count,data=excluded.data",params![filters.collection,key,collection_games,data]);
            let _=db.execute("DELETE FROM filtered_summaries WHERE rowid IN (SELECT rowid FROM filtered_summaries ORDER BY rowid DESC LIMIT -1 OFFSET 2000)",[]);
        } else {
            let _=db.execute("INSERT INTO explorer_summaries(collection,position,variations,game_count,data) VALUES(?,?,?,?,?) ON CONFLICT(collection,position,variations) DO UPDATE SET game_count=excluded.game_count,data=excluded.data",params![filters.collection,&values[1],filters.variations,collection_games,data]);
        }
    }
    Ok(SearchResult {
        games,
        total,
        outcomes,
        continuations,
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
        query_ms: [page_ms, count_ms, moves_ms],
        cache_hit,
    })
}

fn unknown_continuations(
    all: &[Continuation],
    known: &[Continuation],
) -> Result<Vec<Continuation>> {
    let mut remainder = all.to_vec();
    for subset in known {
        let total = remainder
            .iter_mut()
            .find(|entry| entry.uci == subset.uci)
            .ok_or("Inconsistent cached continuation")?;
        for (value, subtract) in [
            (&mut total.games, subset.games),
            (&mut total.white, subset.white),
            (&mut total.draws, subset.draws),
            (&mut total.black, subset.black),
            (&mut total.unfinished, subset.unfinished),
        ] {
            *value = value
                .checked_sub(subtract)
                .ok_or("Inconsistent cached continuation counts")?;
        }
    }
    remainder.retain(|entry| entry.games > 0);
    remainder.sort_by(|a, b| b.games.cmp(&a.games).then(a.uci.cmp(&b.uci)));
    Ok(remainder)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LineMove {
    pub uci: String,
    pub san: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PopularLine {
    pub moves: Vec<LineMove>,
    pub games: u64,
    pub outcomes: Outcomes,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PopularLines {
    pub lines: Vec<PopularLine>,
    pub elapsed_ms: f64,
    pub cache_hit: bool,
}

/// Rank complete short sequences, not a chain of independently popular moves.
/// Each game counts once per sequence, even if it repeats the starting position.
pub fn popular_lines(
    path: &Path,
    filters: &Filters,
    cancel: std::sync::Arc<AtomicBool>,
) -> Result<PopularLines> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Search cancelled".into());
    }
    let started = Instant::now();
    let mut filters = filters.clone();
    filters.variations = false;
    filters.games_only = true;
    filters.offset = 0;
    let (condition, values) = conditions(&filters, true)?;
    let fen = filters.fen.as_deref().ok_or("Position required")?;
    let mut normalized = filters.clone();
    normalized.fen = Some(
        chess::position_key(fen)?
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    );
    let key = format!(
        "popular_lines:v1:{}",
        serde_json::to_string(&normalized).map_err(err)?
    );
    let db = pooled_for_search(path)?;
    db.execute_batch("BEGIN;").map_err(err)?;
    db.progress_handler(2000, Some(move || cancel.load(Ordering::Relaxed)));
    let count = db
        .query_row(
            "SELECT game_count FROM databases WHERE name=?",
            [&filters.collection],
            |r| r.get::<_, u64>(0),
        )
        .optional()
        .map_err(err)?
        .unwrap_or(0);
    let cached: Option<String> = db
        .query_row(
            "SELECT data FROM filtered_summaries WHERE collection=? AND filter=? AND game_count=?",
            params![filters.collection, key, count],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?;
    if let Some(lines) =
        cached.and_then(|data| serde_json::from_str::<Vec<PopularLine>>(&data).ok())
    {
        db.execute_batch("COMMIT;").map_err(err)?;
        return Ok(PopularLines {
            lines,
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
            cache_hit: true,
        });
    }
    let from = if filters.player.as_ref().is_some_and(|p| !p.is_empty()) {
        "games g CROSS JOIN occurrences o ON g.id=o.game_id"
    } else {
        "occurrences o JOIN games g INDEXED BY game_summary ON g.id=o.game_id"
    };
    let sql=format!("SELECT m1,m2,m3,COUNT(*),SUM(result='1-0'),SUM(result='1/2-1/2'),SUM(result='0-1'),SUM(result NOT IN ('1-0','1/2-1/2','0-1')) FROM (
        SELECT DISTINCT g.id,g.result,a.uci AS m1,COALESCE(b.uci,'') AS m2,COALESCE(c.uci,'') AS m3 FROM {from}
        JOIN continuations a ON a.game_id=o.game_id AND a.node=o.node AND a.mainline=1 AND a.uci<>'0000'
        LEFT JOIN continuations b ON b.game_id=a.game_id AND b.node=a.child AND b.mainline=1 AND b.uci<>'0000'
        LEFT JOIN continuations c ON c.game_id=b.game_id AND c.node=b.child AND c.mainline=1 AND c.uci<>'0000'
        WHERE {condition}) GROUP BY m1,m2,m3 ORDER BY COUNT(*) DESC,m1,m2,m3 LIMIT 3");
    let mut statement = db.prepare(&sql).map_err(err)?;
    let rows = statement
        .query_map(params_from_iter(values.iter()), |r| {
            Ok((
                vec![r.get::<_, String>(0)?, r.get(1)?, r.get(2)?],
                r.get::<_, u64>(3)?,
                Outcomes {
                    white: r.get(4)?,
                    draws: r.get(5)?,
                    black: r.get(6)?,
                    unfinished: r.get(7)?,
                },
            ))
        })
        .map_err(err)?;
    let mut lines = vec![];
    for row in rows {
        let (sequence, games, outcomes) = row.map_err(err)?;
        let mut board = chess::board_state(fen)?;
        let mut moves = vec![];
        for uci in sequence.into_iter().filter(|uci| !uci.is_empty()) {
            let san = board
                .legal_moves
                .iter()
                .find(|m| m.uci == uci)
                .ok_or("Invalid indexed continuation")?
                .san
                .clone();
            board = chess::play(&board.fen, &uci)?;
            moves.push(LineMove { uci, san });
        }
        lines.push(PopularLine {
            moves,
            games,
            outcomes,
        });
    }
    db.execute_batch("COMMIT;").map_err(err)?;
    db.busy_timeout(std::time::Duration::ZERO).map_err(err)?;
    let data = serde_json::to_string(&lines).map_err(err)?;
    let _=db.execute("INSERT INTO filtered_summaries(collection,filter,game_count,data) VALUES(?,?,?,?) ON CONFLICT(collection,filter) DO UPDATE SET game_count=excluded.game_count,data=excluded.data",params![filters.collection,key,count,data]);
    let _=db.execute("DELETE FROM filtered_summaries WHERE rowid IN (SELECT rowid FROM filtered_summaries ORDER BY rowid DESC LIMIT -1 OFFSET 2000)",[]);
    Ok(PopularLines {
        lines,
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        cache_hit: false,
    })
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ImportProgress {
    pub read: u64,
    pub imported: u64,
    pub duplicate: u64,
    pub failed: u64,
    pub nodes: u64,
    pub cancelled: bool,
    pub errors: Vec<String>,
    pub elapsed_seconds: f64,
    pub parse_seconds: f64,
    pub store_seconds: f64,
    pub index_seconds: f64,
    pub commit_seconds: f64,
}

struct PendingOccurrence {
    game: i64,
    node: i64,
    parent: Option<i64>,
    key: Vec<u8>,
    mainline: bool,
}
fn flush_occurrences(db: &Connection, pending: &mut Vec<PendingOccurrence>) -> Result<()> {
    // The primary key is a small new range of game IDs. Sort the larger,
    // position-led index so bulk imports touch its pages in key order.
    pending.sort_unstable_by(|a, b| {
        (&a.key, a.mainline, a.game, a.node).cmp(&(&b.key, b.mainline, b.game, b.node))
    });
    let mut statement = db
        .prepare("INSERT INTO occurrences(game_id,node,parent,position,mainline) VALUES(?,?,?,?,?)")
        .map_err(err)?;
    for row in pending.iter() {
        statement
            .execute(params![
                row.game,
                row.node,
                row.parent,
                row.key,
                row.mainline
            ])
            .map_err(err)?;
    }
    pending.clear();
    Ok(())
}

pub fn import(
    path: &Path,
    source: &Path,
    collection: &str,
    cancel: &AtomicBool,
    mut progress: impl FnMut(&ImportProgress),
) -> Result<ImportProgress> {
    import_impl(path, source, collection, cancel, &mut progress, false)
}

/// Streams PGN games from any reader into `collection`, applying a caller-supplied
/// predicate/normalizer (`accept`) before insertion and stopping once `max_imported`
/// new games have been stored.
pub fn import_filtered_reader<R: std::io::Read>(
    path: &Path,
    source: R,
    collection: &str,
    max_imported: Option<usize>,
    cancel: &AtomicBool,
    mut accept: impl FnMut(&mut Game) -> bool,
    mut progress: impl FnMut(&ImportProgress),
) -> Result<ImportProgress> {
    let start = Instant::now();
    let mut db = open_with_timeout(path, Duration::from_secs(60))?;
    let mut reader = Reader::new(source);
    let mut state = ImportProgress::default();
    let mut pending = Vec::new();
    let mut since_commit = 0usize;
    db.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA cache_size=-65536; BEGIN IMMEDIATE;")
        .map_err(err)?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            state.cancelled = true;
            break;
        }
        if max_imported.is_some_and(|cap| state.imported as usize >= cap) {
            break;
        }
        let reading = Instant::now();
        let item = reader.read_game(&mut GameReader).map_err(err)?;
        state.parse_seconds += reading.elapsed().as_secs_f64();
        let Some(item) = item else {
            break;
        };
        state.read += 1;
        let storing = Instant::now();
        match item {
            Ok(mut game) => {
                if accept(&mut game) {
                    match insert_game_with_options(
                        &mut db,
                        collection,
                        &game,
                        false,
                        true,
                        &mut pending,
                    ) {
                        Ok(Some(nodes)) => {
                            state.imported += 1;
                            state.nodes += nodes as u64;
                            since_commit += 1;
                        }
                        Ok(None) => state.duplicate += 1,
                        Err(e) => {
                            state.failed += 1;
                            if state.errors.len() < 30 {
                                state.errors.push(format!("Game {}: {e}", state.read));
                            }
                        }
                    }
                }
            }
            Err(e) => {
                state.failed += 1;
                if state.errors.len() < 30 {
                    state.errors.push(format!("Game {}: {e}", state.read));
                }
            }
        }
        state.store_seconds += storing.elapsed().as_secs_f64();
        if since_commit >= 250 || state.read % 1000 == 0 {
            let indexing = Instant::now();
            flush_occurrences(&db, &mut pending)?;
            state.index_seconds += indexing.elapsed().as_secs_f64();
            let committing = Instant::now();
            db.execute_batch("COMMIT;").map_err(err)?;
            state.commit_seconds += committing.elapsed().as_secs_f64();
            state.elapsed_seconds = start.elapsed().as_secs_f64();
            since_commit = 0;
            progress(&state);
            db.execute_batch("BEGIN IMMEDIATE;").map_err(err)?;
        }
    }
    let indexing = Instant::now();
    flush_occurrences(&db, &mut pending)?;
    state.index_seconds += indexing.elapsed().as_secs_f64();
    let committing = Instant::now();
    db.execute_batch("COMMIT;").map_err(err)?;
    db.execute_batch("PRAGMA wal_checkpoint(PASSIVE);")
        .map_err(err)?;
    state.commit_seconds += committing.elapsed().as_secs_f64();
    state.elapsed_seconds = start.elapsed().as_secs_f64();
    progress(&state);
    Ok(state)
}

/// Atomically inserts a single game into `collection` (or returns the existing
/// game ID if an identical game is already stored in that collection).
pub fn import_single_game(path: &Path, collection: &str, game: &Game) -> Result<i64> {
    let mut db = open_with_timeout(path, Duration::from_secs(15))?;
    db.execute_batch("BEGIN IMMEDIATE;").map_err(err)?;
    let source_record = game
        .headers
        .get("SourceRecord")
        .and_then(|s| s.parse::<i64>().ok());
    let existing = if let Some(sr) = source_record {
        db.query_row(
            "SELECT id FROM games WHERE collection=?1 AND source_record=?2 ORDER BY id LIMIT 1",
            params![collection, sr],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(err)?
    } else {
        None
    };
    if let Some(id) = existing {
        let _ = db.execute_batch("ROLLBACK;");
        return Ok(id);
    }
    let res = insert_online_game(&mut db, collection, game);
    match res {
        Ok(id) => {
            db.execute_batch("COMMIT;").map_err(err)?;
            Ok(id)
        }
        Err(e) => {
            let _ = db.execute_batch("ROLLBACK;");
            Err(e)
        }
    }
}

/// Runs `PRAGMA optimize` and pre-populates the default `filtered_summaries` and
/// top opening `explorer_summaries` cache entries for `collection` so switching to
/// a newly imported library is instant.
pub fn prewarm_collection(path: &Path, collection: &str, cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    if let Ok(db) = open_with_timeout(path, Duration::from_secs(15)) {
        let _ = db.execute_batch("PRAGMA optimize;");
    }
    let cancel_arc = std::sync::Arc::new(AtomicBool::new(false));
    let sync_cancel = || {
        if cancel.load(Ordering::Relaxed) {
            cancel_arc.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    };
    if sync_cancel() {
        return Ok(());
    }
    // 1. Warm default Games list view (populates filtered_summaries).
    let _ = search(
        path,
        &Filters {
            collection: collection.to_string(),
            ..Default::default()
        },
        std::sync::Arc::clone(&cancel_arc),
    );
    if sync_cancel() {
        return Ok(());
    }
    // 2. Warm starting position Explorer summary and top 1st- & 2nd-ply opening positions.
    let start_res = search(
        path,
        &Filters {
            collection: collection.to_string(),
            fen: Some(chess::START_FEN.to_string()),
            ..Default::default()
        },
        std::sync::Arc::clone(&cancel_arc),
    );
    let Ok(start_res) = start_res else {
        return Ok(());
    };
    let mut ply1_fens = Vec::new();
    for cont in start_res.continuations.iter().take(6) {
        if sync_cancel() {
            return Ok(());
        }
        if let Ok(board) = chess::play(chess::START_FEN, &cont.uci) {
            let fen = board.fen;
            let res1 = search(
                path,
                &Filters {
                    collection: collection.to_string(),
                    fen: Some(fen.clone()),
                    ..Default::default()
                },
                std::sync::Arc::clone(&cancel_arc),
            );
            if let Ok(r1) = res1 {
                ply1_fens.push((fen, r1));
            }
        }
    }
    for (fen1, r1) in ply1_fens.into_iter().take(3) {
        for cont2 in r1.continuations.iter().take(4) {
            if sync_cancel() {
                return Ok(());
            }
            if let Ok(board) = chess::play(&fen1, &cont2.uci) {
                let _ = search(
                    path,
                    &Filters {
                        collection: collection.to_string(),
                        fen: Some(board.fen),
                        ..Default::default()
                    },
                    std::sync::Arc::clone(&cancel_arc),
                );
            }
        }
    }
    Ok(())
}

/// Assigns deterministic `source_record` hashes to legacy rows in `collection`
/// that have `source_record IS NULL`, removing exact mirror duplicates while
/// preserving rows that already have reviews.
pub fn backfill_source_records(
    path: &Path,
    collection: &str,
    mut compute: impl FnMut(&Game) -> i64,
    cancel: &AtomicBool,
) -> Result<usize> {
    let mut db = open_with_timeout(path, Duration::from_secs(30))?;
    let rows: Vec<(i64, String)> = {
        let mut stmt = db
            .prepare(
                "SELECT id, pgn FROM games WHERE collection=?1 AND source_record IS NULL ORDER BY id",
            )
            .map_err(err)?;
        let iter = stmt
            .query_map([collection], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(err)?;
        iter.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(err)?
    };
    if rows.is_empty() {
        return Ok(0);
    }
    let mut existing: std::collections::HashSet<i64> = {
        let mut stmt = db
            .prepare(
                "SELECT source_record FROM games WHERE collection=?1 AND source_record IS NOT NULL",
            )
            .map_err(err)?;
        let iter = stmt
            .query_map([collection], |r| r.get::<_, i64>(0))
            .map_err(err)?;
        iter.filter_map(|r| r.ok()).collect()
    };
    let tx = write_transaction(&mut db)?;
    let mut updated = 0usize;
    let mut dup_ids = Vec::new();
    for (id, pgn) in rows {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(mut games) = chess::parse_games(pgn.as_bytes()) else {
            continue;
        };
        let Some(game) = games.drain(..).next() else {
            continue;
        };
        let sr = compute(&game);
        if existing.insert(sr) {
            tx.execute(
                "UPDATE games SET source_record=?1 WHERE id=?2",
                params![sr, id],
            )
            .map_err(err)?;
            updated += 1;
        } else {
            // Only remove duplicate mirror if it has no saved review.
            let has_review: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM game_analyses WHERE game_id=?1)",
                    [id],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if !has_review {
                dup_ids.push(id);
            }
        }
    }
    for id in dup_ids {
        let _ = tx.execute("DELETE FROM games WHERE id=?1", [id]);
    }
    tx.commit().map_err(err)?;
    Ok(updated)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LichessBroadcastArchive {
    pub url: String,
    pub month: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub min_elo: i64,
    pub speeds: String,
    pub complete: bool,
    pub imported: u64,
    pub synced_at: i64,
}

pub fn lichess_broadcast_archive(
    path: &Path,
    url: &str,
) -> Result<Option<LichessBroadcastArchive>> {
    let db = pooled(path)?;
    db.query_row(
        "SELECT url,month,etag,last_modified,min_elo,speeds,complete,imported,synced_at
         FROM lichess_broadcast_archives WHERE url=?1",
        [url],
        |r| {
            Ok(LichessBroadcastArchive {
                url: r.get(0)?,
                month: r.get(1)?,
                etag: r.get(2)?,
                last_modified: r.get(3)?,
                min_elo: r.get(4)?,
                speeds: r.get(5)?,
                complete: r.get::<_, i64>(6)? != 0,
                imported: r.get::<_, i64>(7)?.max(0) as u64,
                synced_at: r.get(8)?,
            })
        },
    )
    .optional()
    .map_err(err)
}

pub fn save_lichess_broadcast_archive(path: &Path, rec: &LichessBroadcastArchive) -> Result<()> {
    let mut db = open_with_timeout(path, Duration::from_secs(15))?;
    let tx = write_transaction(&mut db)?;
    tx.execute(
        "INSERT INTO lichess_broadcast_archives(url,month,etag,last_modified,min_elo,speeds,complete,imported,synced_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
         ON CONFLICT(url) DO UPDATE SET
           month=excluded.month,
           etag=COALESCE(excluded.etag, lichess_broadcast_archives.etag),
           last_modified=COALESCE(excluded.last_modified, lichess_broadcast_archives.last_modified),
           min_elo=excluded.min_elo,
           speeds=excluded.speeds,
           complete=excluded.complete,
           imported=excluded.imported,
           synced_at=excluded.synced_at",
        params![
            rec.url,
            rec.month,
            rec.etag,
            rec.last_modified,
            rec.min_elo,
            rec.speeds,
            if rec.complete { 1i64 } else { 0i64 },
            rec.imported as i64,
            rec.synced_at,
        ],
    )
    .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(())
}

/// Permanently removes all games belonging to `collection` (and their position/move
/// index rows, summaries, and database entry) without touching any other collection,
/// Studies, or Repertoire chapters. Returns the number of deleted games.
pub fn clear_collection(path: &Path, collection: &str) -> Result<u64> {
    let mut db = open_with_timeout(path, Duration::from_secs(60))?;
    let tx = write_transaction(&mut db)?;
    tx.execute(
        "DELETE FROM explorer_summaries WHERE collection=?1",
        [collection],
    )
    .map_err(err)?;
    tx.execute(
        "DELETE FROM filtered_summaries WHERE collection=?1",
        [collection],
    )
    .map_err(err)?;
    tx.execute(
        "DELETE FROM occurrences WHERE game_id IN (SELECT id FROM games WHERE collection=?1)",
        [collection],
    )
    .map_err(err)?;
    tx.execute(
        "DELETE FROM continuations WHERE game_id IN (SELECT id FROM games WHERE collection=?1)",
        [collection],
    )
    .map_err(err)?;
    tx.execute(
        "DELETE FROM game_time_controls WHERE game_id IN (SELECT id FROM games WHERE collection=?1)",
        [collection],
    )
    .map_err(err)?;
    tx.execute(
        "DELETE FROM game_analyses WHERE game_id IN (SELECT id FROM games WHERE collection=?1)",
        [collection],
    )
    .map_err(err)?;
    let deleted = tx
        .execute("DELETE FROM games WHERE collection=?1", [collection])
        .map_err(err)? as u64;
    tx.execute("DELETE FROM databases WHERE name=?1", [collection])
        .map_err(err)?;
    tx.commit().map_err(err)?;
    let _ = db.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
    Ok(deleted)
}

/// Clears tracked Lichess broadcast archive sync history so future pulls re-scan from scratch.
pub fn clear_lichess_broadcast_archives(path: &Path) -> Result<()> {
    let mut db = open_with_timeout(path, Duration::from_secs(15))?;
    let tx = write_transaction(&mut db)?;
    tx.execute("DELETE FROM lichess_broadcast_archives", [])
        .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(())
}

pub fn repair_import(path: &Path, source: &Path, collection: &str) -> Result<ImportProgress> {
    import_impl(
        path,
        source,
        collection,
        &AtomicBool::new(false),
        &mut |_| {},
        true,
    )
}

fn import_impl(
    path: &Path,
    source: &Path,
    collection: &str,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(&ImportProgress),
    repair: bool,
) -> Result<ImportProgress> {
    let start = Instant::now();
    let mut db = open_with_timeout(path, Duration::from_secs(60))?;
    let mut reader = Reader::new(File::open(source).map_err(err)?);
    let mut state = ImportProgress::default();
    let mut pending = Vec::new();
    // Commit complete groups, with a savepoint around each game. This avoids
    // one filesystem sync per game while keeping cancellation/retry atomic.
    db.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA cache_size=-65536; BEGIN IMMEDIATE;")
        .map_err(err)?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            state.cancelled = true;
            break;
        }
        let reading = Instant::now();
        let item = reader.read_game(&mut GameReader).map_err(err)?;
        state.parse_seconds += reading.elapsed().as_secs_f64();
        let Some(item) = item else {
            break;
        };
        state.read += 1;
        let storing = Instant::now();
        match item.and_then(|game| insert_game(&mut db, collection, &game, repair, &mut pending)) {
            Ok(Some(nodes)) => {
                state.imported += 1;
                state.nodes += nodes as u64;
            }
            Ok(None) => state.duplicate += 1,
            Err(e) => {
                state.failed += 1;
                if state.errors.len() < 30 {
                    state.errors.push(format!("Game {}: {e}", state.read));
                }
            }
        }
        state.store_seconds += storing.elapsed().as_secs_f64();
        if state.read % 1000 == 0 {
            let indexing = Instant::now();
            flush_occurrences(&db, &mut pending)?;
            state.index_seconds += indexing.elapsed().as_secs_f64();
            let committing = Instant::now();
            db.execute_batch("COMMIT;").map_err(err)?;
            state.commit_seconds += committing.elapsed().as_secs_f64();
            state.elapsed_seconds = start.elapsed().as_secs_f64();
            progress(&state);
            db.execute_batch("BEGIN IMMEDIATE;").map_err(err)?;
        }
    }
    let indexing = Instant::now();
    flush_occurrences(&db, &mut pending)?;
    state.index_seconds += indexing.elapsed().as_secs_f64();
    let committing = Instant::now();
    db.execute_batch("COMMIT;").map_err(err)?;
    db.execute_batch("PRAGMA wal_checkpoint(PASSIVE);")
        .map_err(err)?;
    state.commit_seconds += committing.elapsed().as_secs_f64();
    state.elapsed_seconds = start.elapsed().as_secs_f64();
    progress(&state);
    Ok(state)
}

fn insert_game(
    db: &mut Connection,
    collection: &str,
    game: &Game,
    repair: bool,
    pending: &mut Vec<PendingOccurrence>,
) -> Result<Option<usize>> {
    insert_game_with_options(db, collection, game, repair, false, pending)
}

fn insert_game_with_options(
    db: &mut Connection,
    collection: &str,
    game: &Game,
    repair: bool,
    dedup_source_record: bool,
    pending: &mut Vec<PendingOccurrence>,
) -> Result<Option<usize>> {
    let pgn = game.to_pgn();
    let fingerprint = Sha256::digest(pgn.as_bytes()).to_vec();
    let h = |key: &str| game.headers.get(key).cloned().unwrap_or_default();
    let annotations = game
        .nodes
        .iter()
        .map(|n| format!("{} {}", n.starting_comment, n.comment))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let tx = db.savepoint().map_err(err)?;
    let source_record = h("SourceRecord").parse::<i64>().ok();
    if !repair
        && dedup_source_record
        && let Some(source) = source_record
    {
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM games WHERE collection=?1 AND source_record=?2)",
                params![collection, source],
                |r| r.get(0),
            )
            .map_err(err)?;
        if exists {
            return Ok(None);
        }
    }
    let mut tournament = game.headers.get("EventTimeControl").cloned();
    let replaced_id = if repair {
        tx.execute(
            "DELETE FROM explorer_summaries WHERE collection=?",
            [collection],
        )
        .map_err(err)?;
        tx.execute(
            "DELETE FROM filtered_summaries WHERE collection=?",
            [collection],
        )
        .map_err(err)?;
        let source = source_record.ok_or("Repair PGN requires a SourceRecord identity")?;
        let ids = tx
            .prepare("SELECT id FROM games WHERE collection=? AND source_record=? ORDER BY id")
            .map_err(err)?
            .query_map(params![collection, source], |r| r.get::<_, i64>(0))
            .map_err(err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(err)?;
        if ids.len() > 1 {
            return Err(format!(
                "Source record {source} has multiple games; refusing an ambiguous replacement"
            ));
        }
        if let Some(id) = ids.first() {
            if tournament.is_none() {
                tournament = tx
                    .query_row(
                        "SELECT event_time_control FROM game_time_controls WHERE game_id=?",
                        [id],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .optional()
                    .map_err(err)?
                    .flatten();
            }
            tx.execute("DELETE FROM games WHERE id=?", [id])
                .map_err(err)?;
        }
        ids.first().copied()
    } else {
        None
    };
    let inserted=tx.execute("INSERT OR IGNORE INTO games(id,collection,fingerprint,white,black,white_key,black_key,event,date,eco,white_elo,black_elo,result,plies,annotations,pgn,source_record) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![replaced_id,collection,fingerprint,h("White"),h("Black"),h("White").to_lowercase(),h("Black").to_lowercase(),h("Event"),h("Date"),h("ECO"),h("WhiteElo").parse::<i64>().ok(),h("BlackElo").parse::<i64>().ok(),h("Result"),game.mainline().len().saturating_sub(1) as i64,annotations,pgn,source_record]).map_err(err)?;
    if inserted == 0 {
        return Ok(None);
    }
    let id = tx.last_insert_rowid();
    let control = game.headers.get("TimeControl");
    let classification = time_control::classify_with_tournament(
        control.map(String::as_str),
        &h("Event"),
        tournament.as_deref(),
    );
    tx.execute("INSERT INTO game_time_controls(game_id,category,source,time_control,event_time_control,collection,date,result) VALUES(?,?,?,?,?,?,?,?)",params![id,classification.category,classification.source,control,tournament,collection,h("Date"),h("Result")]).map_err(err)?;
    let mut occurrences = Vec::with_capacity(game.nodes.len());
    {
        let mut edges = tx
            .prepare("INSERT INTO continuations(game_id,node,child,uci,mainline) VALUES(?,?,?,?,?)")
            .map_err(err)?;
        for (index, node) in game.nodes.iter().enumerate() {
            occurrences.push(PendingOccurrence {
                game: id,
                node: index as i64,
                parent: node.parent.map(|p| p as i64),
                key: chess::position_key(&node.fen)?,
                mainline: node.mainline,
            });
            if let Some(parent) = node.parent {
                edges
                    .execute(params![
                        id,
                        parent as i64,
                        index as i64,
                        node.uci,
                        node.mainline
                    ])
                    .map_err(err)?;
            }
        }
    }
    tx.commit().map_err(err)?;
    if repair {
        pending.retain(|row| row.game != id);
    }
    pending.extend(occurrences);
    Ok(Some(game.nodes.len()))
}

/// Called inside the provider import transaction, so game and source identity
/// are committed together. Existing PGN imports are reused by fingerprint.
pub(crate) fn insert_online_game(
    db: &mut Connection,
    collection: &str,
    game: &Game,
) -> Result<i64> {
    let mut pending = vec![];
    insert_game(db, collection, game, false, &mut pending)?;
    flush_occurrences(db, &mut pending)?;
    let fingerprint = Sha256::digest(game.to_pgn().as_bytes()).to_vec();
    db.query_row(
        "SELECT id FROM games WHERE collection=? AND fingerprint=?",
        params![collection, fingerprint],
        |r| r.get(0),
    )
    .map_err(err)
}

/// Remove only untagged fragments reproduced from a known malformed export.
/// Complete source games always carry SourceRecord; originals remain on disk.
pub fn remove_export_fragments(path: &Path, source: &Path, collection: &str) -> Result<u64> {
    let mut reader = Reader::new(File::open(source).map_err(err)?);
    let mut db = open(path)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    let mut removed = 0;
    while let Some(game) = reader.read_game(&mut GameReader).map_err(err)? {
        let game = game?;
        if !game.headers.contains_key("SourceRecord") {
            let fingerprint = Sha256::digest(game.to_pgn().as_bytes()).to_vec();
            removed+=tx.execute("DELETE FROM games WHERE collection=? AND fingerprint=? AND source_record IS NULL",params![collection,fingerprint]).map_err(err)? as u64;
        }
    }
    if removed > 0 {
        tx.execute(
            "DELETE FROM explorer_summaries WHERE collection=?",
            [collection],
        )
        .map_err(err)?;
        tx.execute(
            "DELETE FROM filtered_summaries WHERE collection=?",
            [collection],
        )
        .map_err(err)?;
    }
    tx.commit().map_err(err)?;
    Ok(removed)
}

pub fn load_game(path: &Path, id: i64) -> Result<Game> {
    let db = pooled(path)?;
    load_game_conn(&db, id)
}

pub fn load_game_conn(db: &Connection, id: i64) -> Result<Game> {
    let pgn = db
        .query_row("SELECT pgn FROM games WHERE id=?", [id], |r| {
            r.get::<_, String>(0)
        })
        .map_err(err)?;
    let mut game = chess::parse_games(pgn.as_bytes())?
        .into_iter()
        .next()
        .ok_or("Game is empty")?;
    if let Some(category) = db
        .query_row(
            "SELECT event_time_control FROM game_time_controls WHERE game_id=?",
            [id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(err)?
        .flatten()
    {
        game.headers.insert("EventTimeControl".into(), category);
    }
    Ok(game)
}

#[derive(Deserialize)]
struct TournamentClockRecord {
    source_record: i64,
    event: String,
    time_control: String,
}

/// Restore omitted source metadata by exact source-record identity, without
/// rewriting PGNs or rebuilding any move/position indexes. A mismatch rolls
/// back the whole operation, including category changes and cache invalidation.
pub fn restore_tournament_clocks(path: &Path, collection: &str, metadata: &Path) -> Result<u64> {
    use std::io::BufRead;
    let mut db = open(path)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    let mut count = 0;
    let mut seen = std::collections::HashSet::new();
    {
        let mut lookup=tx.prepare("SELECT g.id,g.event,t.time_control FROM games s INDEXED BY game_source_record JOIN games g INDEXED BY game_summary ON g.id=s.id JOIN game_time_controls t ON t.game_id=g.id WHERE s.collection=? AND s.source_record=?").map_err(err)?;
        let mut update=tx.prepare("UPDATE game_time_controls SET category=?,source=?,event_time_control=? WHERE game_id=?").map_err(err)?;
        for line in std::io::BufReader::new(File::open(metadata).map_err(err)?).lines() {
            let row: TournamentClockRecord =
                serde_json::from_str(&line.map_err(err)?).map_err(err)?;
            if !seen.insert(row.source_record) {
                return Err("Duplicate source clock record".into());
            }
            if !matches!(
                row.time_control.as_str(),
                "normal" | "rapid" | "blitz" | "corr"
            ) {
                return Err("Invalid source tournament category".into());
            }
            let matches = lookup
                .query_map(params![collection, row.source_record], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                })
                .map_err(err)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(err)?;
            if matches.len() != 1 || matches[0].1 != row.event {
                return Err(format!(
                    "Source identity/event mismatch at record {}",
                    row.source_record
                ));
            }
            let (id, event, control) = &matches[0];
            let classification = time_control::classify_with_tournament(
                control.as_deref(),
                event,
                Some(&row.time_control),
            );
            update
                .execute(params![
                    classification.category,
                    classification.source,
                    row.time_control,
                    id
                ])
                .map_err(err)?;
            count += 1;
        }
    }
    // Unfiltered statistics remain valid and page metadata is refreshed on read.
    tx.execute(
        "DELETE FROM filtered_summaries WHERE collection=? AND (instr(filter,'\"time_category\":\"')>0 OR instr(filter,'\"time_categories\":[')>0)",
        [collection],
    )
    .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(count)
}

pub fn collections(path: &Path) -> Result<Vec<(String, u64)>> {
    let db = pooled(path)?;
    collections_conn(&db)
}

pub fn collections_conn(db: &Connection) -> Result<Vec<(String, u64)>> {
    let mut statement = db
        .prepare("SELECT name,game_count FROM databases ORDER BY name")
        .map_err(err)?;
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(err)?;
    Ok(rows)
}

pub fn create_database(path: &Path, name: &str) -> Result<()> {
    let name = name.trim();
    if name.is_empty() || name.len() > 150 {
        return Err("Choose a database name between 1 and 150 characters".into());
    }
    pooled(path)?
        .execute("INSERT INTO databases(name) VALUES(?)", [name])
        .map_err(err)?;
    Ok(())
}

/// Updates a stored game's PGN, searchable annotation text, and mainline ply count
/// in place inside an `IMMEDIATE` transaction (preserving `id`, `fingerprint`,
/// linked reviews, and `master_sessions`). Returns `true` if the row existed.
pub fn update_game_pgn(path: &Path, id: i64, game: &Game) -> Result<bool> {
    let pgn = game.to_pgn();
    let annotations = game
        .nodes
        .iter()
        .map(|n| format!("{} {}", n.starting_comment, n.comment))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let plies = game.mainline().len().saturating_sub(1) as i64;
    let mut db = pooled(path)?;
    let tx = write_transaction(&mut db)?;
    let changed = tx
        .execute(
            "UPDATE games SET pgn=?1, annotations=?2, plies=?3 WHERE id=?4",
            params![pgn, annotations, plies, id],
        )
        .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(changed > 0)
}

/// Removes a single game and cascades to its occurrences, analyses, and linked
/// metadata inside an `IMMEDIATE` transaction. Returns `true` if a row existed.
pub fn delete_game(path: &Path, id: i64) -> Result<bool> {
    let mut db = pooled(path)?;
    let tx = write_transaction(&mut db)?;
    let changed = tx
        .execute("DELETE FROM games WHERE id=?", [id])
        .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(changed > 0)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedChapter {
    pub id: i64,
    pub title: String,
    pub side: String,
    pub revision: i64,
    pub pgn: String,
}
pub fn chapters(path: &Path) -> Result<Vec<SavedChapter>> {
    let db = pooled(path)?;
    chapters_conn(&db)
}

pub fn chapters_conn(db: &Connection) -> Result<Vec<SavedChapter>> {
    let mut s = db
        .prepare("SELECT id,title,side,revision,pgn FROM chapters ORDER BY id DESC")
        .map_err(err)?;
    let rows = s
        .query_map([], |r| {
            Ok(SavedChapter {
                id: r.get(0)?,
                title: r.get(1)?,
                side: r.get(2)?,
                revision: r.get(3)?,
                pgn: r.get(4)?,
            })
        })
        .map_err(err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(err)?;
    Ok(rows)
}
pub fn save_chapter(
    path: &Path,
    id: Option<i64>,
    title: &str,
    side: &str,
    pgn: &str,
) -> Result<i64> {
    if title.trim().is_empty() || !["white", "black"].contains(&side) {
        return Err("A chapter needs a title and a side".into());
    }
    if chess::parse_games(pgn.as_bytes())?.is_empty() {
        return Err("Chapter needs at least one line".into());
    }
    let db = open(path)?;
    if let Some(id) = id {
        if db
            .execute(
                "UPDATE chapters SET title=?,side=?,pgn=?,revision=revision+1 WHERE id=?",
                params![title, side, pgn, id],
            )
            .map_err(err)?
            == 0
        {
            return Err("Chapter does not exist".into());
        }
        Ok(id)
    } else {
        db.execute(
            "INSERT INTO chapters(title,side,pgn,revision) VALUES(?,?,?,1)",
            params![title, side, pgn],
        )
        .map_err(err)?;
        Ok(db.last_insert_rowid())
    }
}

/// Deletes a saved repertoire chapter (cascading to `repertoire_progress`).
pub fn delete_chapter(path: &Path, id: i64) -> Result<bool> {
    let mut db = pooled(path)?;
    let tx = write_transaction(&mut db)?;
    let changed = tx
        .execute("DELETE FROM chapters WHERE id=?", [id])
        .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(changed > 0)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedStudy {
    pub id: i64,
    pub title: String,
    pub source_game_id: Option<i64>,
    pub is_draft: bool,
    pub pgn: String,
    pub updated: i64,
}

pub fn studies(path: &Path) -> Result<Vec<SavedStudy>> {
    let db = pooled(path)?;
    let mut s = db
        .prepare(
            "SELECT id,title,source_game_id,is_draft,pgn,updated
             FROM studies ORDER BY updated DESC, id DESC",
        )
        .map_err(err)?;
    let rows = s
        .query_map([], |r| {
            Ok(SavedStudy {
                id: r.get(0)?,
                title: r.get(1)?,
                source_game_id: r.get(2)?,
                is_draft: r.get::<_, i64>(3)? != 0,
                pgn: r.get(4)?,
                updated: r.get(5)?,
            })
        })
        .map_err(err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(err)?;
    Ok(rows)
}

pub fn load_study(path: &Path, id: i64) -> Result<SavedStudy> {
    let db = pooled(path)?;
    db.query_row(
        "SELECT id,title,source_game_id,is_draft,pgn,updated FROM studies WHERE id=?",
        [id],
        |r| {
            Ok(SavedStudy {
                id: r.get(0)?,
                title: r.get(1)?,
                source_game_id: r.get(2)?,
                is_draft: r.get::<_, i64>(3)? != 0,
                pgn: r.get(4)?,
                updated: r.get(5)?,
            })
        },
    )
    .optional()
    .map_err(err)?
    .ok_or_else(|| "Study not found".into())
}

pub fn study_for_game(path: &Path, game_id: i64) -> Result<Option<SavedStudy>> {
    let db = pooled(path)?;
    db.query_row(
        "SELECT id,title,source_game_id,is_draft,pgn,updated
         FROM studies WHERE source_game_id=? ORDER BY updated DESC, id DESC LIMIT 1",
        [game_id],
        |r| {
            Ok(SavedStudy {
                id: r.get(0)?,
                title: r.get(1)?,
                source_game_id: r.get(2)?,
                is_draft: r.get::<_, i64>(3)? != 0,
                pgn: r.get(4)?,
                updated: r.get(5)?,
            })
        },
    )
    .optional()
    .map_err(err)
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn save_study(
    path: &Path,
    id: Option<i64>,
    title: &str,
    source_game_id: Option<i64>,
    is_draft: bool,
    pgn: &str,
) -> Result<i64> {
    let clean_title = title.trim();
    if clean_title.is_empty() || clean_title.chars().count() > 200 {
        return Err("A study needs a title between 1 and 200 characters".into());
    }
    if chess::parse_games(pgn.as_bytes())?.is_empty() {
        return Err("Study PGN is empty".into());
    }
    let now = unix_now();
    let draft_flag = i64::from(is_draft);
    let mut db = pooled(path)?;
    let tx = write_transaction(&mut db)?;
    let saved_id = if let Some(id) = id {
        let changed = tx
            .execute(
                "UPDATE studies SET title=?1,source_game_id=?2,is_draft=?3,pgn=?4,updated=?5 WHERE id=?6",
                params![clean_title, source_game_id, draft_flag, pgn, now, id],
            )
            .map_err(err)?;
        if changed == 0 {
            return Err("Study does not exist".into());
        }
        id
    } else {
        tx.execute(
            "INSERT INTO studies(title,source_game_id,is_draft,pgn,updated) VALUES(?1,?2,?3,?4,?5)",
            params![clean_title, source_game_id, draft_flag, pgn, now],
        )
        .map_err(err)?;
        tx.last_insert_rowid()
    };
    tx.commit().map_err(err)?;
    Ok(saved_id)
}

pub fn rename_study(path: &Path, id: i64, title: &str, clear_draft: bool) -> Result<bool> {
    let clean_title = title.trim();
    if clean_title.is_empty() || clean_title.chars().count() > 200 {
        return Err("A study needs a title between 1 and 200 characters".into());
    }
    let now = unix_now();
    let mut db = pooled(path)?;
    let tx = write_transaction(&mut db)?;
    let changed = if clear_draft {
        tx.execute(
            "UPDATE studies SET title=?1,is_draft=0,updated=?2 WHERE id=?3",
            params![clean_title, now, id],
        )
        .map_err(err)?
    } else {
        tx.execute(
            "UPDATE studies SET title=?1,updated=?2 WHERE id=?3",
            params![clean_title, now, id],
        )
        .map_err(err)?
    };
    tx.commit().map_err(err)?;
    Ok(changed > 0)
}

pub fn delete_study(path: &Path, id: i64) -> Result<bool> {
    let mut db = pooled(path)?;
    let tx = write_transaction(&mut db)?;
    let changed = tx
        .execute("DELETE FROM studies WHERE id=?", [id])
        .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(changed > 0)
}

/// Deletes a saved training review session from `reviews`.
pub fn delete_review(path: &Path, id: &str) -> Result<bool> {
    let mut db = pooled(path)?;
    let tx = write_transaction(&mut db)?;
    let changed = tx
        .execute("DELETE FROM reviews WHERE id=?", [id])
        .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(changed > 0)
}

pub fn save_review(path: &Path, id: &str, data: &str) -> Result<()> {
    serde_json::from_str::<serde_json::Value>(data).map_err(err)?;
    open(path)?.execute("INSERT INTO reviews(id,data) VALUES(?,?) ON CONFLICT(id) DO UPDATE SET data=excluded.data",params![id,data]).map_err(err)?;
    Ok(())
}
pub fn update_review_transcript(path: &Path, recording_id: &str, transcript: &str) -> Result<bool> {
    let mut db = open(path)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    let rows: Vec<(String, String)> = {
        let mut s = tx.prepare("SELECT id,data FROM reviews").map_err(err)?;
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(err)?
    };
    let mut updated = false;
    for (id, raw) in rows {
        let mut review: serde_json::Value = serde_json::from_str(&raw).map_err(err)?;
        let mut changed = false;
        if let Some(entries) = review
            .get_mut("entries")
            .and_then(serde_json::Value::as_array_mut)
        {
            for entry in entries {
                if entry
                    .pointer("/audio/recording_id")
                    .and_then(serde_json::Value::as_str)
                    == Some(recording_id)
                {
                    entry["audio"]["transcript"] = serde_json::json!(transcript);
                    changed = true;
                }
            }
        }
        if changed {
            tx.execute(
                "UPDATE reviews SET data=?2 WHERE id=?1",
                params![id, review.to_string()],
            )
            .map_err(err)?;
            updated = true;
        }
    }
    tx.commit().map_err(err)?;
    Ok(updated)
}
pub fn reviews(path: &Path) -> Result<Vec<serde_json::Value>> {
    let db = pooled(path)?;
    reviews_conn(&db)
}
pub fn reviews_conn(db: &Connection) -> Result<Vec<serde_json::Value>> {
    let mut s = db
        .prepare("SELECT data FROM reviews ORDER BY id DESC")
        .map_err(err)?;
    let records = s
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(err)?;
    records
        .iter()
        .map(|r| serde_json::from_str(r).map_err(err))
        .collect()
}
pub fn setting(path: &Path, name: &str) -> Result<Option<String>> {
    let db = pooled(path)?;
    setting_conn(&db, name)
}
pub fn setting_conn(db: &Connection, name: &str) -> Result<Option<String>> {
    db.query_row("SELECT value FROM settings WHERE name=?", [name], |r| {
        r.get(0)
    })
    .optional()
    .map_err(err)
}
pub fn set_setting(path: &Path, name: &str, value: &str) -> Result<()> {
    pooled(path)?.execute("INSERT INTO settings(name,value) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET value=excluded.value",params![name,value]).map_err(err)?;
    Ok(())
}

/// Persisted snapshot of an in-progress Guess-the-Move session so users can
/// resume cleanly after closing or restarting the app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasterSessionRecord {
    pub id: String,
    pub game_id: i64,
    pub side: String,
    pub start_ply: u64,
    pub seconds: u64,
    pub cursor: u64,
    pub guessed_move: Option<String>,
    pub audio_json: Option<String>,
    pub revealed: bool,
    pub started_at: i64,
    pub review_json: String,
    pub updated: i64,
}

fn master_session_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MasterSessionRecord> {
    Ok(MasterSessionRecord {
        id: r.get(0)?,
        game_id: r.get(1)?,
        side: r.get(2)?,
        start_ply: r.get::<_, i64>(3)?.max(0) as u64,
        seconds: r.get::<_, i64>(4)?.max(0) as u64,
        cursor: r.get::<_, i64>(5)?.max(0) as u64,
        guessed_move: r.get(6)?,
        audio_json: r.get(7)?,
        revealed: r.get::<_, i64>(8)? != 0,
        started_at: r.get(9)?,
        review_json: r.get(10)?,
        updated: r.get(11)?,
    })
}

pub fn save_master_session(path: &Path, record: &MasterSessionRecord) -> Result<()> {
    if record.id.trim().is_empty() {
        return Err("Master session id must not be empty".into());
    }
    if !matches!(record.side.as_str(), "white" | "black") {
        return Err("Master session side must be 'white' or 'black'".into());
    }
    if let Some(audio) = record.audio_json.as_deref() {
        serde_json::from_str::<serde_json::Value>(audio).map_err(err)?;
    }
    serde_json::from_str::<serde_json::Value>(&record.review_json).map_err(err)?;
    let start_ply = i64::try_from(record.start_ply).map_err(err)?;
    let seconds = i64::try_from(record.seconds).map_err(err)?;
    let cursor = i64::try_from(record.cursor).map_err(err)?;
    let db = pooled(path)?;
    db.execute(
        "INSERT INTO master_sessions(id,game_id,side,start_ply,seconds,cursor,guessed_move,audio_json,revealed,started_at,review_json,updated)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
         ON CONFLICT(id) DO UPDATE SET
           game_id=excluded.game_id,
           side=excluded.side,
           start_ply=excluded.start_ply,
           seconds=excluded.seconds,
           cursor=excluded.cursor,
           guessed_move=excluded.guessed_move,
           audio_json=excluded.audio_json,
           revealed=excluded.revealed,
           started_at=excluded.started_at,
           review_json=excluded.review_json,
           updated=excluded.updated",
        params![
            record.id,
            record.game_id,
            record.side,
            start_ply,
            seconds,
            cursor,
            record.guessed_move,
            record.audio_json,
            i64::from(record.revealed),
            record.started_at,
            record.review_json,
            record.updated,
        ],
    )
    .map_err(err)?;
    Ok(())
}

pub fn load_master_session(path: &Path, id: &str) -> Result<Option<MasterSessionRecord>> {
    let db = pooled(path)?;
    db.query_row(
        "SELECT id,game_id,side,start_ply,seconds,cursor,guessed_move,audio_json,revealed,started_at,review_json,updated
         FROM master_sessions WHERE id=?1",
        [id],
        master_session_from_row,
    )
    .optional()
    .map_err(err)
}

pub fn latest_master_session(path: &Path) -> Result<Option<MasterSessionRecord>> {
    let db = pooled(path)?;
    db.query_row(
        "SELECT id,game_id,side,start_ply,seconds,cursor,guessed_move,audio_json,revealed,started_at,review_json,updated
         FROM master_sessions ORDER BY updated DESC, id DESC LIMIT 1",
        [],
        master_session_from_row,
    )
    .optional()
    .map_err(err)
}

pub fn delete_master_session(path: &Path, id: &str) -> Result<bool> {
    let changed = pooled(path)?
        .execute("DELETE FROM master_sessions WHERE id=?1", [id])
        .map_err(err)?;
    Ok(changed > 0)
}

/// Cross-run accuracy stored per `(chapter_id, line_id, revision, node)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepertoireNodeProgress {
    pub chapter_id: i64,
    pub line_id: String,
    pub revision: u64,
    pub node: u64,
    pub attempts: u64,
    pub correct: u64,
    pub consecutive_correct: u64,
    pub last_practiced: i64,
}

pub fn record_repertoire_attempt(
    path: &Path,
    chapter_id: i64,
    line_id: &str,
    revision: u64,
    node: u64,
    correct: bool,
    practiced_at: i64,
) -> Result<RepertoireNodeProgress> {
    if line_id.trim().is_empty() {
        return Err("Repertoire line id must not be empty".into());
    }
    let rev = i64::try_from(revision).map_err(err)?;
    let node_i64 = i64::try_from(node).map_err(err)?;
    let hit = i64::from(correct);
    let mut db = pooled(path)?;
    let tx = write_transaction(&mut db)?;
    tx.execute(
        "INSERT INTO repertoire_progress(chapter_id,line_id,revision,node,attempts,correct,consecutive_correct,last_practiced)
         VALUES(?1,?2,?3,?4,1,?5,?5,?6)
         ON CONFLICT(chapter_id,line_id,revision,node) DO UPDATE SET
           attempts=repertoire_progress.attempts+1,
           correct=repertoire_progress.correct+?5,
           consecutive_correct=CASE WHEN ?5=1 THEN repertoire_progress.consecutive_correct+1 ELSE 0 END,
           last_practiced=excluded.last_practiced",
        params![chapter_id, line_id, rev, node_i64, hit, practiced_at],
    )
    .map_err(err)?;
    let row = tx
        .query_row(
            "SELECT chapter_id,line_id,revision,node,attempts,correct,consecutive_correct,last_practiced
             FROM repertoire_progress
             WHERE chapter_id=?1 AND line_id=?2 AND revision=?3 AND node=?4",
            params![chapter_id, line_id, rev, node_i64],
            |r| {
                Ok(RepertoireNodeProgress {
                    chapter_id: r.get(0)?,
                    line_id: r.get(1)?,
                    revision: r.get::<_, i64>(2)?.max(0) as u64,
                    node: r.get::<_, i64>(3)?.max(0) as u64,
                    attempts: r.get::<_, i64>(4)?.max(0) as u64,
                    correct: r.get::<_, i64>(5)?.max(0) as u64,
                    consecutive_correct: r.get::<_, i64>(6)?.max(0) as u64,
                    last_practiced: r.get(7)?,
                })
            },
        )
        .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(row)
}

/// Loads persisted repertoire progress for a chapter at a specific revision
/// (or all revisions when `revision` is `None`).
pub fn chapter_progress(
    path: &Path,
    chapter_id: i64,
    revision: Option<u64>,
) -> Result<Vec<RepertoireNodeProgress>> {
    let db = pooled(path)?;
    let mut rows = Vec::new();
    let map_row = |r: &rusqlite::Row<'_>| {
        Ok(RepertoireNodeProgress {
            chapter_id: r.get(0)?,
            line_id: r.get(1)?,
            revision: r.get::<_, i64>(2)?.max(0) as u64,
            node: r.get::<_, i64>(3)?.max(0) as u64,
            attempts: r.get::<_, i64>(4)?.max(0) as u64,
            correct: r.get::<_, i64>(5)?.max(0) as u64,
            consecutive_correct: r.get::<_, i64>(6)?.max(0) as u64,
            last_practiced: r.get(7)?,
        })
    };
    if let Some(rev) = revision {
        let rev_i64 = i64::try_from(rev).map_err(err)?;
        let mut stmt = db
            .prepare(
                "SELECT chapter_id,line_id,revision,node,attempts,correct,consecutive_correct,last_practiced
                 FROM repertoire_progress
                 WHERE chapter_id=?1 AND revision=?2
                 ORDER BY line_id, node",
            )
            .map_err(err)?;
        for item in stmt
            .query_map(params![chapter_id, rev_i64], map_row)
            .map_err(err)?
        {
            rows.push(item.map_err(err)?);
        }
    } else {
        let mut stmt = db
            .prepare(
                "SELECT chapter_id,line_id,revision,node,attempts,correct,consecutive_correct,last_practiced
                 FROM repertoire_progress
                 WHERE chapter_id=?1
                 ORDER BY revision DESC, line_id, node",
            )
            .map_err(err)?;
        for item in stmt.query_map([chapter_id], map_row).map_err(err)? {
            rows.push(item.map_err(err)?);
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod delete_tests {
    use super::*;

    #[test]
    fn delete_game_removes_row_and_decrements_collection_count() {
        let dir = std::env::temp_dir().join(format!(
            "chess-core-del-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("study.sqlite");
        initialize(&db).unwrap();
        create_database(&db, "Test").unwrap();
        let g = crate::chess::parse_games(&b"1. e4 e5 2. Nf3 Nc6 *"[..])
            .unwrap()
            .remove(0);
        let mut conn = open(&db).unwrap();
        let id = insert_online_game(&mut conn, "Test", &g).unwrap();
        drop(conn);

        assert_eq!(collections(&db).unwrap(), vec![("Test".into(), 1)]);
        let mut edited = load_game(&db, id).unwrap();
        edited.nodes[1].comment =
            "[%clk 0:09:55.6] [%csl Ge4] [%cal Ge2e4] Central push\nLine 2".into();
        edited.nodes[1].nags = vec![1];
        assert!(update_game_pgn(&db, id, &edited).unwrap());
        let reloaded = load_game(&db, id).unwrap();
        assert!(reloaded.nodes[1].comment.contains("[%csl Ge4]"));
        assert!(reloaded.nodes[1].comment.contains("Central push\nLine 2"));
        assert_eq!(reloaded.nodes[1].nags, vec![1]);
        assert!(delete_game(&db, id).unwrap());
        assert!(!delete_game(&db, id).unwrap());
        assert_eq!(collections(&db).unwrap(), vec![("Test".into(), 0)]);
        assert!(load_game(&db, id).is_err());

        // Deleting a chapter cascades to `repertoire_progress`.
        let cid = save_chapter(
            &db,
            None,
            "Ruy Lopez",
            "white",
            "1. e4 e5 2. Nf3 Nc6 3. Bb5 *",
        )
        .unwrap();
        record_repertoire_attempt(&db, cid, "line-0", 1, 0, true, 1_700_000_000).unwrap();
        assert_eq!(chapter_progress(&db, cid, Some(1)).unwrap().len(), 1);
        assert!(delete_chapter(&db, cid).unwrap());
        assert!(!delete_chapter(&db, cid).unwrap());
        assert!(chapter_progress(&db, cid, None).unwrap().is_empty());

        save_review(&db, "rev-1", r#"{"id":"rev-1","entries":[]}"#).unwrap();
        assert!(delete_review(&db, "rev-1").unwrap());
        assert!(!delete_review(&db, "rev-1").unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn query_filter_matches_partial_player_eco_and_opening() {
        let dir = std::env::temp_dir().join(format!(
            "chess-study-query-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("study.sqlite");
        initialize(&db).unwrap();
        create_database(&db, "Online").unwrap();
        let pgn = b"[Event \"Live Chess\"]\n[White \"alice_chess\"]\n[Black \"tactic_shark\"]\n[ECO \"B12\"]\n[Result \"1-0\"]\n\n1. e4 c6 2. d4 d5 1-0\n\n[Event \"Opera House\"]\n[White \"Morphy, Paul\"]\n[Black \"Duke Karl\"]\n[ECO \"C41\"]\n[Result \"1-0\"]\n\n1. e4 e5 2. Nf3 d6 1-0\n";
        let games = crate::chess::parse_games(&pgn[..]).unwrap();
        let mut conn = open(&db).unwrap();
        let gid1 = insert_online_game(&mut conn, "Online", &games[0]).unwrap();
        let _gid2 = insert_online_game(&mut conn, "Online", &games[1]).unwrap();
        conn.execute(
            "INSERT INTO chesscom_accounts(username,collection,profile) VALUES('alice_chess','Online','{}')",
            [],
        )
        .unwrap();
        let acct_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO chesscom_games(account,url,game_id,ended,time_class,rated,side,opponent,outcome,termination,opening,raw) VALUES(?1,'https://example/1',?2,1700000000,'rapid',1,'white','tactic_shark','win','win','Caro Kann Defense 2.d4 d5','{}')",
            params![acct_id, gid1],
        )
        .unwrap();
        drop(conn);

        let run = |q: &str, acct: Option<i64>, color: Option<&str>| {
            search(
                &db,
                &Filters {
                    collection: "Online".into(),
                    games_only: true,
                    query: Some(q.into()),
                    chesscom_account: acct,
                    color: color.map(str::to_string),
                    ..Default::default()
                },
                std::sync::Arc::new(AtomicBool::new(false)),
            )
            .unwrap()
            .games
        };

        // Partial username match
        assert_eq!(run("morphy", None, None).len(), 1);
        assert_eq!(run("shark", Some(acct_id), Some("white")).len(), 1);
        // Side remains user's side on Chess.com accounts
        assert_eq!(run("shark", Some(acct_id), Some("black")).len(), 0);
        // Hyphen-insensitive opening name match
        assert_eq!(run("caro-kann", Some(acct_id), None).len(), 1);
        assert_eq!(run("caro kann", Some(acct_id), None).len(), 1);
        // ECO and event substring match + opening name populated on GameSummary
        let opera = run("c41", None, None);
        assert_eq!(opera.len(), 1);
        assert!(opera[0].opening.contains("Philidor"));
        let caro = run("caro-kann", Some(acct_id), None);
        assert_eq!(caro.len(), 1);
        assert!(caro[0].opening.contains("Caro Kann"));
        assert_eq!(run("opera", None, None).len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
