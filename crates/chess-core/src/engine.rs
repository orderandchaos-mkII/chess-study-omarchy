use crate::chess;
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EngineRequest {
    pub initial_fen: String,
    #[serde(default)]
    pub moves: Vec<String>,
    pub nodes: Option<u64>,
    pub elo: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EngineResult {
    pub best_move: String,
    pub san: String,
    pub depth: u32,
    pub score_cp: Option<i32>,
    pub mate: Option<i32>,
    pub pv: Vec<String>,
    pub elapsed_ms: u64,
    #[serde(default)]
    pub effective_elo: Option<u32>,
    #[serde(default)]
    pub variations: Vec<EngineVariation>,
}

/// Scores are from the root side to move. Only exact, same-depth MultiPV lines
/// are returned together, so callers can safely compare candidate moves.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EngineVariation {
    pub depth: u32,
    pub score_cp: Option<i32>,
    pub mate: Option<i32>,
    pub pv: Vec<String>,
}

/// Returns true if `path` points to an existing regular executable file.
pub const MIN_ENGINE_NODES: u64 = 1_000;
pub const MAX_ENGINE_NODES: u64 = 5_000_000;
const MAX_UCI_LINE_BYTES: u64 = 64 * 1024;
const MAX_UCI_BUFFERED_LINES: usize = 4096;

pub fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Locates a local Stockfish binary using `$CHESS_STUDY_ENGINE`, common Arch /
/// Linux / macOS install locations, and finally `PATH`.
pub fn detect_stockfish() -> Option<PathBuf> {
    if let Some(override_path) = std::env::var_os("CHESS_STUDY_ENGINE") {
        let candidate = PathBuf::from(override_path);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    for fixed in [
        "/usr/bin/stockfish",
        "/usr/local/bin/stockfish",
        "/opt/homebrew/bin/stockfish",
    ] {
        let candidate = PathBuf::from(fixed);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if !dir.is_absolute() {
                continue;
            }
            let candidate = dir.join("stockfish");
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn parse_variation(line: &str) -> Option<(usize, EngineVariation)> {
    let words: Vec<_> = line.split_whitespace().collect();
    if words.first() != Some(&"info")
        || words.get(1) == Some(&"string")
        || words.contains(&"lowerbound")
        || words.contains(&"upperbound")
    {
        return None;
    }
    let field = |key: &str| {
        words
            .iter()
            .position(|w| *w == key)
            .and_then(|i| words.get(i + 1))
            .copied()
    };
    let depth = field("depth")?.parse().ok()?;
    let index = field("multipv").unwrap_or("1").parse().ok()?;
    let score = words.iter().position(|w| *w == "score")?;
    let value = words.get(score + 2)?.parse().ok()?;
    let (score_cp, mate) = match words.get(score + 1) {
        Some(&"cp") => (Some(value), None),
        Some(&"mate") => (None, Some(value)),
        _ => return None,
    };
    let start = words.iter().position(|w| *w == "pv")? + 1;
    if start == words.len() {
        return None;
    }
    Some((
        index,
        EngineVariation {
            depth,
            score_cp,
            mate,
            pv: words[start..].iter().map(|w| w.to_string()).collect(),
        },
    ))
}

fn select_variations<'a>(
    lines: &'a std::collections::BTreeMap<(u32, usize), EngineVariation>,
    best: &str,
    count: usize,
) -> Option<(&'a EngineVariation, Vec<EngineVariation>)> {
    let matches = |v: &EngineVariation| v.pv.first().is_some_and(|s| s == best);
    let complete = lines.iter().rev().find(|((depth, index), v)| {
        *index == 1
            && (count > 1 || matches(v))
            && (1..=count).all(|i| lines.contains_key(&(*depth, i)))
    });
    let ((depth, _), chosen) = complete.or_else(|| {
        lines
            .iter()
            .rev()
            .find(|((_, index), v)| *index == 1 && matches(v))
    })?;
    Some((
        chosen,
        if complete.is_some() {
            (1..=count)
                .filter_map(|i| lines.get(&(*depth, i)).cloned())
                .collect()
        } else {
            vec![]
        },
    ))
}

/// A warm UCI engine child process reused across multiple searches.
///
/// The session performs the `uci` / `uciok` handshake and configures static
/// `Threads` / `Hash` options once on spawn. Dynamic options (`MultiPV`,
/// `UCI_LimitStrength`, `UCI_Elo`) are re-sent only when they change. Any
/// timeout, I/O error, or cancellation marks the session unhealthy so callers
/// drop and respawn a clean process rather than reusing a wedged engine.
pub struct EngineSession {
    executable: PathBuf,
    process: Child,
    stdin: Option<ChildStdin>,
    receive: mpsc::Receiver<std::io::Result<String>>,
    options: Vec<String>,
    configured_multipv: Option<usize>,
    configured_elo: Option<Option<u32>>,
    effective_elo: Option<u32>,
    healthy: bool,
}

impl Drop for EngineSession {
    fn drop(&mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = writeln!(stdin, "quit");
            let _ = stdin.flush();
        }
        let grace = Instant::now() + Duration::from_millis(150);
        loop {
            match self.process.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < grace => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = self.process.kill();
                    let _ = self.process.wait();
                    return;
                }
            }
        }
    }
}

impl EngineSession {
    pub fn spawn(executable: &Path, cancel: &AtomicBool) -> Result<Self, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("Analysis cancelled".into());
        }
        let mut process = Command::new(executable)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let stdout = process.stdout.take().ok_or("Engine output unavailable")?;
        let stdin = process.stdin.take().ok_or("Engine input unavailable")?;
        let (send, receive) = mpsc::sync_channel(MAX_UCI_BUFFERED_LINES);
        std::thread::spawn(move || {
            use std::io::Read;
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader
                    .by_ref()
                    .take(MAX_UCI_LINE_BYTES + 1)
                    .read_until(b'\n', &mut buf)
                {
                    Ok(0) => break,
                    Ok(_) => {
                        if buf.len() as u64 > MAX_UCI_LINE_BYTES {
                            let _ = send.send(Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "Engine output line exceeded maximum length",
                            )));
                            break;
                        }
                        if buf.last() == Some(&b'\n') {
                            buf.pop();
                            if buf.last() == Some(&b'\r') {
                                buf.pop();
                            }
                        }
                        let line = String::from_utf8_lossy(&buf).into_owned();
                        if send.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = send.send(Err(e));
                        break;
                    }
                }
            }
        });
        let mut session = Self {
            executable: executable.to_path_buf(),
            process,
            stdin: Some(stdin),
            receive,
            options: Vec::new(),
            configured_multipv: None,
            configured_elo: None,
            effective_elo: None,
            healthy: false,
        };
        session.send("uci")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Analysis cancelled".into());
            }
            if Instant::now() > deadline {
                return Err("Engine did not complete the UCI handshake".into());
            }
            match session.receive.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => {
                    let line = line.map_err(|e| e.to_string())?;
                    if line == "uciok" {
                        break;
                    }
                    if line.to_ascii_lowercase().starts_with("option name ") {
                        session.options.push(line);
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("Engine exited during the UCI handshake".into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
        for (name, value) in [("Threads", "1"), ("Hash", "32")] {
            if session.has_option(&format!("option name {name} type")) {
                session.send(&format!("setoption name {name} value {value}"))?;
            }
        }
        session.healthy = true;
        Ok(session)
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    pub fn is_healthy(&mut self) -> bool {
        if !self.healthy {
            return false;
        }
        matches!(self.process.try_wait(), Ok(None))
    }

    fn has_option(&self, prefix: &str) -> bool {
        let wanted = prefix.to_ascii_lowercase();
        self.options
            .iter()
            .any(|s| s.to_ascii_lowercase().starts_with(&wanted))
    }

    fn send(&mut self, text: &str) -> Result<(), String> {
        let stdin = self.stdin.as_mut().ok_or("Engine input unavailable")?;
        writeln!(stdin, "{text}")
            .and_then(|_| stdin.flush())
            .map_err(|e| {
                self.healthy = false;
                e.to_string()
            })
    }

    fn wait_ready(&mut self, cancel: &AtomicBool) -> Result<(), String> {
        self.send("isready")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if cancel.load(Ordering::Relaxed) {
                self.healthy = false;
                return Err("Analysis cancelled".into());
            }
            if Instant::now() > deadline {
                self.healthy = false;
                return Err("Engine readiness timed out".into());
            }
            match self.receive.recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(line)) => {
                    if line == "readyok" {
                        return Ok(());
                    }
                }
                Ok(Err(e)) => {
                    self.healthy = false;
                    return Err(e.to_string());
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.healthy = false;
                    return Err("Engine exited before it was ready".into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
    }

    pub fn analyze(
        &mut self,
        request: &EngineRequest,
        cancel: &AtomicBool,
        line_count: usize,
        reset_game: bool,
    ) -> Result<EngineResult, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("Analysis cancelled".into());
        }
        let initial = chess::board_state(&request.initial_fen)?;
        let mut final_board = initial.clone();
        let mut canonical_moves = Vec::with_capacity(request.moves.len());
        for uci in &request.moves {
            let pos = chess::position(&final_board.fen)?;
            let movement = uci
                .parse::<pgn_reader::shakmaty::uci::UciMove>()
                .map_err(|e| e.to_string())?
                .to_move(&pos)
                .map_err(|e| e.to_string())?;
            let canonical = pgn_reader::shakmaty::uci::UciMove::from_standard(movement).to_string();
            final_board = chess::play(&final_board.fen, &canonical)?;
            canonical_moves.push(canonical);
        }
        if final_board.legal_moves.is_empty() {
            return Err("This position has no legal moves".into());
        }
        if !self.is_healthy() {
            return Err("Engine process is no longer running".into());
        }
        let started = Instant::now();
        let line_count = if self.has_option("option name MultiPV type") {
            line_count.clamp(1, final_board.legal_moves.len())
        } else {
            1
        };
        if self.configured_multipv != Some(line_count)
            && self.has_option("option name MultiPV type")
        {
            self.send(&format!("setoption name MultiPV value {line_count}"))?;
            self.configured_multipv = Some(line_count);
        }
        if self.configured_elo != Some(request.elo) {
            if let Some(elo) = request.elo {
                if !self.has_option("option name UCI_LimitStrength type check") {
                    return Err("This engine does not support strength limits".into());
                }
                let option = self
                    .options
                    .iter()
                    .find(|s| {
                        s.to_ascii_lowercase()
                            .starts_with("option name uci_elo type")
                    })
                    .cloned()
                    .ok_or("This engine does not advertise an Elo range")?;
                let words: Vec<_> = option.split_whitespace().collect();
                let limit = |name: &str| {
                    words
                        .iter()
                        .position(|s| s.eq_ignore_ascii_case(name))
                        .and_then(|i| words.get(i + 1))
                        .and_then(|n| n.parse::<u32>().ok())
                };
                let minimum = limit("min").unwrap_or(0);
                let maximum = limit("max").unwrap_or(u32::MAX).max(minimum);
                let clamped = elo.clamp(minimum, maximum);
                self.send("setoption name UCI_LimitStrength value true")?;
                self.send(&format!("setoption name UCI_Elo value {clamped}"))?;
                self.effective_elo = Some(clamped);
            } else {
                if self.configured_elo.flatten().is_some()
                    && self.has_option("option name UCI_LimitStrength type check")
                {
                    self.send("setoption name UCI_LimitStrength value false")?;
                }
                self.effective_elo = None;
            }
            self.configured_elo = Some(request.elo);
        }
        if reset_game {
            self.send("ucinewgame")?;
        }
        self.wait_ready(cancel)?;
        let history = if canonical_moves.is_empty() {
            String::new()
        } else {
            format!(" moves {}", canonical_moves.join(" "))
        };
        self.send(&format!("position fen {}{}", initial.fen, history))?;
        self.send(&format!(
            "go nodes {}",
            request
                .nodes
                .unwrap_or(300_000)
                .clamp(MIN_ENGINE_NODES, MAX_ENGINE_NODES)
        ))?;
        let mut result = EngineResult {
            best_move: String::new(),
            san: String::new(),
            depth: 0,
            score_cp: None,
            mate: None,
            pv: vec![],
            elapsed_ms: 0,
            effective_elo: self.effective_elo,
            variations: vec![],
        };
        let mut lines = std::collections::BTreeMap::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if cancel.load(Ordering::Relaxed) {
                self.healthy = false;
                let _ = self.send("stop");
                return Err("Analysis cancelled".into());
            }
            if Instant::now() > deadline {
                self.healthy = false;
                let _ = self.send("stop");
                return Err("Engine search timed out".into());
            }
            let line = match self.receive.recv_timeout(Duration::from_millis(50)) {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    self.healthy = false;
                    return Err(e.to_string());
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.healthy = false;
                    return Err("Engine exited without a best move".into());
                }
                Err(_) => continue,
            };
            let words: Vec<_> = line.split_whitespace().collect();
            if let Some((index, variation)) = parse_variation(&line)
                && index > 0
                && index <= line_count
            {
                lines.insert((variation.depth, index), variation);
            }
            if words.first() == Some(&"bestmove") {
                let best = words.get(1).ok_or("Missing best move")?;
                let legal = final_board
                    .legal_moves
                    .iter()
                    .find(|m| m.uci == *best)
                    .ok_or("Engine returned an illegal move")?;
                result.best_move = legal.uci.clone();
                result.san = legal.san.clone();
                // An interrupted iteration can leave rank 1 deeper than rank 2.
                // Review uses the last completed iteration, even if the unfinished
                // iteration reports a different bestmove with only a score bound.
                if let Some((v, variations)) =
                    select_variations(&lines, &result.best_move, line_count)
                {
                    result.depth = v.depth;
                    result.score_cp = v.score_cp;
                    result.mate = v.mate;
                    result.pv = v.pv.clone();
                    if line_count > 1 && !variations.is_empty() {
                        let choice = final_board
                            .legal_moves
                            .iter()
                            .find(|m| Some(&m.uci) == v.pv.first())
                            .ok_or("Engine returned an illegal principal variation")?;
                        result.best_move = choice.uci.clone();
                        result.san = choice.san.clone();
                    }
                    result.variations = variations;
                }
                result.elapsed_ms = started.elapsed_ms_u64();
                return Ok(result);
            }
        }
    }
}

trait ElapsedMs {
    fn elapsed_ms_u64(&self) -> u64;
}
impl ElapsedMs for Instant {
    fn elapsed_ms_u64(&self) -> u64 {
        self.elapsed().as_millis() as u64
    }
}

pub fn analyze_with_session(
    slot: &mut Option<EngineSession>,
    executable: &Path,
    request: &EngineRequest,
    cancel: &AtomicBool,
    line_count: usize,
    reset_game: bool,
) -> Result<EngineResult, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Analysis cancelled".into());
    }
    let initial = chess::board_state(&request.initial_fen)?;
    let mut final_board = initial;
    for uci in &request.moves {
        final_board = chess::play(&final_board.fen, uci)?;
    }
    if final_board.legal_moves.is_empty() {
        return Err("This position has no legal moves".into());
    }
    let reuse = slot
        .as_mut()
        .is_some_and(|s| s.executable() == executable && s.is_healthy());
    if !reuse {
        *slot = Some(EngineSession::spawn(executable, cancel)?);
    }
    let session = slot.as_mut().expect("engine session initialized");
    let outcome = session.analyze(request, cancel, line_count, reset_game || !reuse);
    if outcome.is_err() || !session.is_healthy() {
        *slot = None;
    }
    outcome
}

pub fn analyze(
    executable: &Path,
    request: &EngineRequest,
    cancel: &AtomicBool,
) -> Result<EngineResult, String> {
    let mut slot = None;
    analyze_with_session(&mut slot, executable, request, cancel, 1, true)
}

pub fn analyze_review(
    executable: &Path,
    request: &EngineRequest,
    cancel: &AtomicBool,
) -> Result<EngineResult, String> {
    let mut slot = None;
    analyze_with_session(&mut slot, executable, request, cancel, 2, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multipv_keeps_scores_and_pvs_together_and_uses_completed_iterations() {
        let mut lines = std::collections::BTreeMap::new();
        for raw in [
            "info depth 10 multipv 1 score cp 60 pv e2e4 e7e5",
            "info depth 10 multipv 2 score cp -250 pv d2d4 d7d5",
            "info depth 11 multipv 1 score mate 4 pv e2e4 e7e5",
        ] {
            let (i, v) = parse_variation(raw).unwrap();
            lines.insert((v.depth, i), v);
        }
        let (top, alternatives) = select_variations(&lines, "e2e4", 2).unwrap();
        assert_eq!(top.depth, 10);
        assert_eq!(top.score_cp, Some(60));
        assert_eq!(alternatives.len(), 2);
        assert_eq!(alternatives[1].pv[0], "d2d4");
        let (top, _) = select_variations(&lines, "e2e4", 1).unwrap();
        assert_eq!(top.mate, Some(4));
        assert_eq!(top.score_cp, None);
        assert_eq!(
            select_variations(&lines, "g1f3", 2).unwrap().0.pv[0],
            "e2e4"
        );
        assert!(select_variations(&lines, "g1f3", 1).is_none());
        lines.remove(&(10, 2));
        assert!(select_variations(&lines, "e2e4", 2).unwrap().1.is_empty());
    }
    #[test]
    fn bounds_and_partial_info_are_not_exact_evaluations() {
        for line in [
            "info depth 12 nodes 100000",
            "info string depth 12 score cp 50 pv e2e4",
            "info depth 12 score cp 50 lowerbound pv e2e4",
            "info depth 12 score mate -3 upperbound pv e2e4",
            "info depth 12 score cp 30 pv",
        ] {
            assert!(parse_variation(line).is_none());
        }
        let (i, v) = parse_variation("info depth 9 score cp -31 nodes 2000 pv e7e5").unwrap();
        assert_eq!(i, 1);
        assert_eq!(v.score_cp, Some(-31));
    }

    #[cfg(unix)]
    #[test]
    fn engine_session_reuses_one_process_across_searches_and_option_changes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("chess-uci-mock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("uci.log");
        let script = dir.join("fake-uci.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n\
                 echo \"PID=$$\" >> \"{log}\"\n\
                 while IFS= read -r line; do\n\
                   echo \"$line\" >> \"{log}\"\n\
                   case \"$line\" in\n\
                     uci)\n\
                       echo 'option name multipv type spin default 1 min 1 max 4'\n\
                       echo 'option name UCI_LimitStrength type check default false'\n\
                       echo 'option name uci_elo type spin default 1500 min 1320 max 3190'\n\
                       echo 'uciok'\n\
                       ;;\n\
                     isready)\n\
                       echo 'readyok'\n\
                       ;;\n\
                     'go '*)\n\
                       echo 'info string depth 99 score cp 999 pv a2a3'\n\
                       echo 'info depth 8 multipv 1 score cp 25 pv e2e4 e7e5'\n\
                       echo 'info depth 8 multipv 2 score cp 15 pv d2d4 d7d5'\n\
                       echo 'bestmove e2e4'\n\
                       ;;\n\
                     quit)\n\
                       exit 0\n\
                       ;;\n\
                   esac\n\
                 done\n",
                log = log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cancel = AtomicBool::new(false);
        let mut slot = None;
        let first = EngineRequest {
            initial_fen: chess::START_FEN.into(),
            moves: vec![],
            nodes: Some(1_000),
            elo: Some(1800),
        };
        let r1 = analyze_with_session(&mut slot, &script, &first, &cancel, 1, true).unwrap();
        assert_eq!(r1.best_move, "e2e4");
        assert_eq!(r1.effective_elo, Some(1800));
        assert_eq!(r1.depth, 8);

        let second = EngineRequest {
            initial_fen: chess::START_FEN.into(),
            moves: vec![],
            nodes: Some(1_000),
            elo: None,
        };
        let r2 = analyze_with_session(&mut slot, &script, &second, &cancel, 2, false).unwrap();
        assert_eq!(r2.variations.len(), 2);
        assert_eq!(r2.effective_elo, None);
        drop(slot);

        let transcript = std::fs::read_to_string(&log).unwrap();
        let pids: Vec<_> = transcript
            .lines()
            .filter(|l| l.starts_with("PID="))
            .collect();
        assert_eq!(pids.len(), 1, "expected single engine spawn: {transcript}");
        assert!(transcript.contains("setoption name UCI_LimitStrength value true"));
        assert!(transcript.contains("setoption name UCI_LimitStrength value false"));
        assert!(transcript.contains("setoption name MultiPV value 2"));
        assert!(transcript.contains("quit"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
