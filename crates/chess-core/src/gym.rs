//! Personal review drills shared by native and browser engine workflows.
use crate::{
    chess::{self, Game},
    engine::{self, EngineRequest, EngineResult},
    move_classification::{self, Candidate},
    personal_analysis::Evaluation,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, sync::atomic::AtomicBool};

pub mod discovery;
pub mod personal;
pub mod tactics;
#[cfg(test)]
mod tests;
pub const SCHEMA: &str = include_str!("gym.sql");
pub const REPLAY_SCHEMA: &str = include_str!("gym/replays.sql");
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn mode(value: &str) -> Result<&str> {
    match value {
        "tactics" | "avoidance" => Ok(value),
        _ => Err("Choose Tactics or Blunder avoidance.".into()),
    }
}
pub fn mode_label(value: &str) -> &'static str {
    if value == "tactics" {
        "Tactics"
    } else {
        "Blunder avoidance"
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Exercise {
    pub node: usize,
    pub fen: String,
    pub side: String,
    pub title: String,
    pub source_url: String,
    pub grade: String,
    pub best: String,
    pub played: String,
    pub before: Evaluation,
    pub after: Evaluation,
    pub alternatives: Vec<Candidate>,
    pub pv: Vec<String>,
    pub themes: Vec<String>,
    pub initial_fen: String,
    pub history: Vec<String>,
    #[serde(default)]
    pub tactic: Option<tactics::Solution>,
}
impl Exercise {
    pub fn tactical(&self) -> bool {
        tactics::candidate(self)
    }
    pub fn avoidance(&self) -> bool {
        matches!(self.grade.as_str(), "Inaccuracy" | "Mistake" | "Blunder")
    }
    fn request(&self) -> EngineRequest {
        EngineRequest {
            initial_fen: self.initial_fen.clone(),
            moves: self.history.clone(),
            nodes: Some(100_000),
            elo: None,
        }
    }
}

/// Only the attributed player's errors on the saved main line become drills.
pub fn extract(
    game: &Game,
    data: &Value,
    side: &str,
    title: &str,
    source_url: &str,
) -> Result<Vec<Exercise>> {
    if !matches!(side, "white" | "black") {
        return Err("A player colour is required.".into());
    }
    let mut data = data.clone();
    move_classification::reclassify(game, &mut data)?;
    let main = game.mainline();
    let mut out = vec![];
    for m in data["moves"].as_array().into_iter().flatten() {
        let grade = m["classification"]["name"].as_str().unwrap_or("");
        if m["side"] != side {
            continue;
        }
        let Some(node) = m["node"].as_u64().map(|n| n as usize) else {
            continue;
        };
        let Some(index) = main.iter().position(|n| *n == node) else {
            continue;
        };
        let Some(next) = main.get(index + 1).and_then(|n| game.nodes.get(*n)) else {
            continue;
        };
        let fen = &game.nodes[node].fen;
        let board = chess::board_state(fen)?;
        let before: Evaluation = serde_json::from_value(m["before"].clone()).map_err(err)?;
        let after: Evaluation = serde_json::from_value(m["after"].clone()).map_err(err)?;
        let best = &before.best;
        if board.turn != side
            || !board.legal_moves.iter().any(|m| &m.uci == best)
            || &next.uci == best
            || move_classification::win_percent(&before, side).is_none()
        {
            continue;
        }
        let pv: Vec<String> = serde_json::from_value(m["pv"].clone()).unwrap_or_default();
        let pv = if pv.first() == Some(best) {
            pv
        } else {
            vec![best.clone()]
        };
        let mut themes: Vec<String> = crate::tactics::line(fen, &pv)
            .and_then(|v| v["tags"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let mate = before
            .mate_white
            .map(|m| if side == "white" { m } else { -m });
        if mate.is_some_and(|m| (1..=3).contains(&m))
            || crate::tactics::mate_in_one(fen).contains(best)
        {
            themes.push("checkmate".into());
        }
        let e = Exercise {
            node,
            fen: fen.clone(),
            side: side.into(),
            title: title.into(),
            source_url: source_url.into(),
            grade: grade.into(),
            best: best.clone(),
            played: next.uci.clone(),
            before,
            after,
            alternatives: serde_json::from_value(m["alternatives"].clone()).unwrap_or_default(),
            pv,
            themes,
            initial_fen: game.nodes[0].fen.clone(),
            history: main[1..=index]
                .iter()
                .map(|n| game.nodes[*n].uci.clone())
                .collect(),
            tactic: None,
        };
        if e.avoidance() || e.tactical() {
            out.push(e);
        }
    }
    Ok(out)
}

pub fn sync(
    c: &Connection,
    owner: i64,
    key: &str,
    revision: &str,
    exercises: &[Exercise],
) -> Result<()> {
    // Call in the adapter's transaction: source refresh and card changes are atomic.
    c.execute(
        "UPDATE gym_cards SET active=0 WHERE owner=?1 AND source_key=?2",
        params![owner, key],
    )
    .map_err(err)?;
    for e in exercises {
        c.execute("INSERT INTO gym_cards(owner,source_key,node,tactical,avoidance,data) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(owner,source_key,node) DO UPDATE SET data=excluded.data,tactical=excluded.tactical,avoidance=excluded.avoidance,active=1",params![owner,key,e.node,e.tactic.is_some(),e.avoidance(),serde_json::to_string(e).map_err(err)?]).map_err(err)?;
    }
    c.execute("INSERT INTO gym_sources(owner,source_key,revision) VALUES(?1,?2,?3) ON CONFLICT(owner,source_key) DO UPDATE SET revision=excluded.revision",params![owner,key,revision]).map_err(err)?;
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct Stats {
    pub mode: String,
    pub label: String,
    pub available: i64,
    pub resumable: bool,
    pub answered: i64,
    pub correct: i64,
    pub unseen: i64,
}
pub fn stats(c: &Connection, owner: i64) -> Result<Vec<Stats>> {
    ["tactics","avoidance"].iter().map(|mode| {
        let (available,unseen)=c.query_row("SELECT COUNT(*),COALESCE(SUM(NOT EXISTS(SELECT 1 FROM gym_attempts a WHERE a.card=g.id AND a.owner=?1 AND a.mode=?2 AND a.replay_of IS NULL AND a.state='complete')),0) FROM gym_cards g WHERE g.owner=?1 AND g.active=1 AND ((?2='avoidance' AND g.avoidance=1) OR (?2='tactics' AND g.tactical=1 AND json_extract(g.data,'$.tactic') IS NOT NULL))",params![owner,mode],|r|Ok((r.get(0)?,r.get(1)?))).map_err(err)?;
        let (answered,correct)=c.query_row("SELECT COUNT(*),COALESCE(SUM(json_extract(feedback,'$.correct')=1),0) FROM gym_attempts WHERE owner=?1 AND mode=?2 AND replay_of IS NULL AND state='complete'",params![owner,mode],|r|Ok((r.get(0)?,r.get(1)?))).map_err(err)?;
        let resumable = unfinished_attempt(c, owner, mode)?.is_some();
        Ok(Stats{mode:mode.to_string(),label:mode_label(mode).into(),available,resumable,answered,correct,unseen})
    }).collect()
}

fn unfinished_attempt(c: &Connection, owner: i64, kind: &str) -> Result<Option<i64>> {
    c.query_row(
        "SELECT id FROM gym_attempts WHERE owner=?1 AND mode=?2 AND replay_of IS NULL
         AND state IN ('preparing','choosing','checking','failed')
         AND (mode!='tactics' OR state='checking' OR json_extract(data,'$.tactic') IS NOT NULL)
         ORDER BY id LIMIT 1",
        params![owner, kind],
        |r| r.get(0),
    )
    .optional()
    .map_err(err)
}

pub struct Attempt {
    pub id: i64,
    pub replay_of: Option<i64>,
    pub owner: i64,
    pub mode: String,
    pub state: String,
    pub exercise: Exercise,
    pub cursor: usize,
    pub uci: String,
    pub feedback: Option<Feedback>,
    pub error: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Feedback {
    pub correct: bool,
    pub chosen: String,
    pub best: String,
    pub original: String,
    pub grade: String,
    pub loss: Option<f64>,
    pub explanation: String,
    pub continuation: String,
    pub themes: Vec<String>,
    pub source_url: String,
    #[serde(default)]
    pub revealed: bool,
}
#[derive(Serialize)]
pub struct View {
    pub id: i64,
    pub replay: bool,
    pub mode: String,
    pub label: String,
    pub state: String,
    pub cursor: usize,
    pub played: String,
    pub board: chess::BoardState,
    pub history: EngineRequest,
    pub game: Game,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub solution: Option<Game>,
    pub ready: bool,
    pub side: String,
    pub title: String,
    pub feedback: Option<Feedback>,
    pub error: String,
}
pub fn load(c: &Connection, owner: i64, id: i64) -> Result<Attempt> {
    let row=c.query_row("SELECT mode,state,data,uci,feedback,error,cursor,replay_of FROM gym_attempts WHERE owner=?1 AND id=?2",params![owner,id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,String>(5)?,r.get::<_,usize>(6)?,r.get::<_,Option<i64>>(7)?))).optional().map_err(err)?.ok_or("Gym attempt not found.")?;
    Ok(Attempt {
        id,
        replay_of: row.7,
        owner,
        mode: row.0,
        state: row.1,
        exercise: serde_json::from_str(&row.2).map_err(err)?,
        uci: row.3,
        feedback: row
            .4
            .map(|v| serde_json::from_str(&v))
            .transpose()
            .map_err(err)?,
        error: row.5,
        cursor: row.6,
    })
}
fn played_game(a: &Attempt) -> Result<Game> {
    let mut game = load_position(a)?;
    let node = game.nodes.len() - 1;
    if !a.uci.is_empty()
        && (a.mode != "tactics"
            || a.cursor < a.exercise.tactic.as_ref().map_or(0, |t| t.line.len()))
    {
        game.add_move(node, &a.uci)?;
    }
    Ok(game)
}
fn position(a: &Attempt) -> Result<String> {
    Ok(load_position(a)?.nodes.last().unwrap().fen.clone())
}
fn load_position(a: &Attempt) -> Result<Game> {
    let mut game = Game::new(&a.exercise.fen)?;
    let mut node = 0;
    if let Some(t) = &a.exercise.tactic {
        for u in t.line.iter().take(a.cursor) {
            node = game.add_move(node, u)?;
        }
    }
    Ok(game)
}
pub fn view(a: &Attempt) -> Result<View> {
    let ready = a.state != "unavailable" && (a.mode != "tactics" || a.exercise.tactic.is_some());
    let game = if ready {
        played_game(a)?
    } else {
        Game::new(chess::START_FEN)?
    };
    let fen = &game.nodes.last().unwrap().fen;
    let played = game
        .nodes
        .iter()
        .skip(1)
        .map(|n| n.san.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let mut feedback = if a.state == "complete" {
        a.feedback.clone()
    } else {
        None
    };
    let revealed = feedback.as_ref().is_some_and(|f| f.revealed);
    let solution = if revealed {
        let mut solution = Game::new(&a.exercise.fen)?;
        let mut node = 0;
        for u in a
            .exercise
            .tactic
            .as_ref()
            .map(|t| &t.line)
            .unwrap_or(&a.exercise.pv)
            .iter()
            .take(24)
        {
            let Ok(next) = solution.add_move(node, u) else {
                break;
            };
            node = next;
        }
        Some(solution)
    } else {
        None
    };
    if let Some(f) = feedback.as_mut().filter(|f| !f.revealed) {
        f.best.clear();
        f.continuation.clear();
        f.themes.clear();
        f.source_url.clear();
    }
    Ok(View {
        id: a.id,
        replay: a.replay_of.is_some(),
        mode: a.mode.clone(),
        label: mode_label(&a.mode).into(),
        state: a.state.clone(),
        cursor: a.cursor,
        played,
        board: chess::board_state(fen)?,
        history: a.exercise.request(),
        game,
        solution,
        ready,
        side: a.exercise.side.clone(),
        title: a.exercise.title.clone(),
        feedback,
        error: a.error.clone(),
    })
}
pub fn start(c: &Connection, owner: i64, kind: &str, now: i64) -> Result<Option<i64>> {
    mode(kind)?;
    // Retire legacy, unverified candidates without presenting them as puzzles.
    if kind == "tactics" {
        c.execute("UPDATE gym_attempts SET state='unavailable',error='' WHERE owner=?1 AND mode='tactics' AND state IN ('preparing','choosing','checking','failed') AND json_extract(data,'$.tactic') IS NULL", [owner]).map_err(err)?;
        c.execute("UPDATE gym_cards SET tactical=0 WHERE owner=?1 AND tactical=1 AND json_extract(data,'$.tactic') IS NULL", [owner]).map_err(err)?;
    }
    if let Some(id) = unfinished_attempt(c, owner, kind)? {
        return Ok(Some(id));
    }
    // New positions first, then the least recently answered. Results are separate per mode.
    let card=c.query_row("SELECT g.id,g.data FROM gym_cards g WHERE g.owner=?1 AND g.active=1 AND ((?2='avoidance' AND g.avoidance=1) OR (?2='tactics' AND g.tactical=1 AND json_extract(g.data,'$.tactic') IS NOT NULL)) ORDER BY COALESCE((SELECT MAX(a.id) FROM gym_attempts a WHERE a.owner=?1 AND a.card=g.id AND a.mode=?2 AND a.replay_of IS NULL AND a.state='complete'),0),g.id LIMIT 1",params![owner,kind],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional().map_err(err)?;
    let Some((card, data)) = card else {
        return Ok(None);
    };
    let e: Exercise = serde_json::from_str(&data).map_err(err)?;
    let inserted = c
        .execute(
            "INSERT OR IGNORE INTO gym_attempts(owner,card,mode,data,created,state) VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                owner,
                card,
                kind,
                data,
                now,
                if kind == "tactics" && e.tactic.is_none() {
                    "preparing"
                } else {
                    "choosing"
                }
            ],
        )
        .map_err(err)?;
    if inserted == 0 {
        return unfinished_attempt(c, owner, kind);
    }
    Ok(Some(c.last_insert_rowid()))
}
/// Returns the attempt to display and whether it needs an engine check.
pub fn action(
    c: &Connection,
    a: &Attempt,
    kind: &str,
    cursor: usize,
    uci: &str,
    now: i64,
) -> Result<(i64, bool)> {
    let check = match kind {
        "move" | "reveal" => submit(c, a.owner, a.id, cursor, uci, kind == "reveal", now)?,
        "retry" => retry(c, a.owner, a.id)?,
        "restart" => {
            c.execute("UPDATE gym_attempts SET cursor=0 WHERE owner=?1 AND id=?2 AND state='choosing' AND cursor=?3 AND cursor>0",
                params![a.owner, a.id, cursor]).map_err(err)?;
            false
        }
        "replay" => return Ok((replay(c, a, now)?, false)),
        _ => return Err("Unknown gym action".into()),
    };
    Ok((a.id, check))
}

fn replay(c: &Connection, a: &Attempt, now: i64) -> Result<i64> {
    if a.state != "complete" || (a.mode == "tactics" && a.exercise.tactic.is_none()) {
        return Err("Finish this exercise before replaying it.".into());
    }
    let original = a.replay_of.unwrap_or(a.id);
    c.execute(
        "INSERT INTO gym_attempts(owner,card,mode,data,created,replay_of)
         SELECT owner,card,mode,data,?3,?4 FROM gym_attempts WHERE owner=?1 AND id=?2
         ON CONFLICT DO NOTHING",
        params![a.owner, a.id, now, original],
    )
    .map_err(err)?;
    // A second request from the same result resumes its active replay.
    c.query_row(
        "SELECT id FROM gym_attempts WHERE owner=?1 AND replay_of=?2
         AND state IN ('preparing','choosing','checking','failed')",
        params![a.owner, original],
        |r| r.get(0),
    )
    .map_err(err)
}

fn san(fen: &str, uci: &str) -> String {
    chess::board_state(fen)
        .ok()
        .and_then(|b| b.legal_moves.into_iter().find(|m| m.uci == uci))
        .map(|m| m.san)
        .unwrap_or_default()
}
fn feedback(
    e: &Exercise,
    uci: &str,
    correct: bool,
    loss: Option<f64>,
    explanation: &str,
) -> Feedback {
    let mut fen = e.fen.clone();
    let mut line = vec![];
    for u in e
        .tactic
        .as_ref()
        .map(|t| t.line.as_slice())
        .unwrap_or(&e.pv)
        .iter()
        .take(24)
    {
        let label = san(&fen, u);
        let Ok(next) = chess::play(&fen, u) else {
            break;
        };
        line.push(label);
        fen = next.fen;
    }
    Feedback {
        correct,
        chosen: san(&e.fen, uci),
        best: san(&e.fen, &e.best),
        original: san(&e.fen, &e.played),
        grade: e.grade.clone(),
        loss,
        explanation: explanation.into(),
        continuation: line.join(" "),
        themes: e.themes.clone(),
        source_url: e.source_url.clone(),
        revealed: false,
    }
}
fn judge(e: &Exercise, uci: &str, before: &Evaluation, after: &Evaluation) -> Result<Feedback> {
    judge_with(e, uci, before, after, true)
}
fn judge_with(
    e: &Exercise,
    uci: &str,
    before: &Evaluation,
    after: &Evaluation,
    allow_inaccuracy_improvement: bool,
) -> Result<Feedback> {
    let loss = (move_classification::win_percent(before, &e.side)
        .ok_or("The engine did not return a reliable score. Try again.")?
        - move_classification::win_percent(after, &e.side)
            .ok_or("The engine did not return a reliable score. Try again.")?)
    .max(0.0);
    let mut game = Game::new(&e.fen)?;
    let child = game.add_move(0, uci)?;
    let assessed = crate::personal_analysis::assess(
        0,
        child,
        &e.side,
        uci,
        &game.nodes[child].san,
        "",
        before.clone(),
        after.clone(),
    );
    let classification = move_classification::classify(&game, &assessed, &[]);
    let grade = classification["name"].as_str().unwrap_or("Unclassified");
    let improved = allow_inaccuracy_improvement
        && move_classification::win_percent(after, &e.side)
            .zip(move_classification::win_percent(&e.after, &e.side))
            .is_some_and(|(a, original)| a > original);
    let correct = !matches!(grade, "Mistake" | "Blunder" | "Unclassified")
        && (grade != "Inaccuracy" || improved);
    let explanation = if correct && grade == "Inaccuracy" {
        "Accepted: this is better than the move you played, but it is still an inaccuracy. Better options are available."
    } else if correct && uci == before.best {
        "You found the engine’s best move."
    } else if correct {
        "Accepted: your move keeps the position sound. You do not have to match the engine’s first choice."
    } else if grade == "Inaccuracy" && !allow_inaccuracy_improvement {
        "This move is an inaccuracy and misses the stronger tactical continuation. Try another idea, or reveal the solution when you are ready."
    } else if grade == "Inaccuracy" {
        "This is still an inaccuracy and does not improve on your original move. Try another idea, or reveal the solution when you are ready."
    } else {
        "This move is a mistake or blunder. Try another idea, or reveal the solution when you are ready."
    };
    Ok(feedback(e, uci, correct, Some(loss), explanation))
}
pub fn finish(c: &Connection, owner: i64, id: i64, result: &Feedback, now: i64) -> Result<()> {
    c.execute("UPDATE gym_attempts SET state='complete',feedback=?3,completed=?4,error='' WHERE owner=?1 AND id=?2 AND state='checking'",params![owner,id,serde_json::to_string(result).map_err(err)?,now]).map_err(err)?;
    Ok(())
}
/// Commit the answer once. A retry cannot change it or increment the score twice.
/// Returns true only when an engine job is needed.
pub fn submit(
    c: &Connection,
    owner: i64,
    id: i64,
    cursor: usize,
    uci: &str,
    reveal: bool,
    now: i64,
) -> Result<bool> {
    let a = load(c, owner, id)?;
    if reveal && a.state == "complete" {
        if let Some(mut feedback) = a.feedback {
            feedback.revealed = true;
            c.execute(
                "UPDATE gym_attempts SET feedback=?3 WHERE owner=?1 AND id=?2",
                params![owner, id, serde_json::to_string(&feedback).map_err(err)?],
            )
            .map_err(err)?;
        }
        return Ok(false);
    }
    if a.state != "choosing" || a.cursor != cursor {
        return Ok(false);
    }
    let current = position(&a)?;
    if !reveal
        && !chess::board_state(&current)?
            .legal_moves
            .iter()
            .any(|m| m.uci == uci)
    {
        return Err("Choose a legal move on the board.".into());
    }
    if a.mode == "tactics" && !reveal {
        return tactics::submit(c, &a, &current, uci, now);
    }
    let changed = c
        .execute(
            "UPDATE gym_attempts SET state='checking',uci=?3 WHERE owner=?1 AND id=?2 AND state='choosing'",
            params![owner, id, if reveal { "" } else { uci }],
        )
        .map_err(err)?;
    if changed == 0 {
        return Ok(false);
    }
    let e = &a.exercise;
    let known =
        if reveal {
            let mut result = feedback(
                e,
                "",
                false,
                None,
                "Solution revealed. This position will return for practice.",
            );
            result.revealed = true;
            Some(result)
        } else if uci == e.best {
            Some(feedback(
                e,
                uci,
                true,
                Some(0.0),
                "You found the engine’s best move.",
            ))
        } else if uci == e.played {
            Some(judge(e, uci, &e.before, &e.after)?)
        } else if let Some(line) = e.alternatives.iter().find(|v| {
            v.pv.first().is_some_and(|u| u == uci) && v.evaluation.depth == e.before.depth
        }) {
            Some(judge(e, uci, &e.before, &line.evaluation)?)
        } else {
            None
        };
    if let Some(result) = known {
        finish(c, owner, id, &result, now)?;
        Ok(false)
    } else {
        Ok(true)
    }
}
pub fn fail(c: &Connection, owner: i64, id: i64, message: &str) -> Result<()> {
    c.execute("UPDATE gym_attempts SET state='failed',error=?3 WHERE owner=?1 AND id=?2 AND state IN ('checking','preparing')",params![owner,id,message]).map_err(err)?;
    Ok(())
}
pub fn retry(c: &Connection, owner: i64, id: i64) -> Result<bool> {
    Ok(c.execute("UPDATE gym_attempts SET state=CASE WHEN mode='tactics' AND json_extract(data,'$.tactic') IS NULL THEN 'preparing' ELSE 'checking' END,error='' WHERE owner=?1 AND id=?2 AND state='failed'",params![owner,id]).map_err(err)?>0)
}

fn evaluation_position(r: &EngineRequest) -> Result<(chess::BoardState, Option<Evaluation>)> {
    let mut board = chess::board_state(&r.initial_fen)?;
    let mut keys = vec![chess::position_key(&board.fen)?];
    for u in &r.moves {
        board = chess::play(&board.fen, u)?;
        keys.push(chess::position_key(&board.fen)?);
    }
    let sign = if board.turn == "white" { 1 } else { -1 };
    let score = |cp, mate| Evaluation {
        cp_white: cp,
        mate_white: mate,
        best: String::new(),
        depth: 0,
    };
    if board.checkmate {
        return Ok((board, Some(score(None, Some(-sign)))));
    }
    if board.stalemate
        || board.insufficient_material
        || board
            .fen
            .split_whitespace()
            .nth(4)
            .and_then(|s| s.parse::<u32>().ok())
            .is_some_and(|n| n >= 150)
        || keys.iter().filter(|k| Some(*k) == keys.last()).count() >= 5
    {
        return Ok((board, Some(score(Some(0), None))));
    }
    Ok((board, None))
}
fn evaluate_with(
    r: &EngineRequest,
    search: &mut impl FnMut(&EngineRequest, bool) -> Result<EngineResult>,
) -> Result<Evaluation> {
    let (board, terminal) = evaluation_position(r)?;
    if let Some(score) = terminal {
        return Ok(score);
    }
    let sign = if board.turn == "white" { 1 } else { -1 };
    let result = search(r, false)?;
    Ok(Evaluation {
        cp_white: result.score_cp.map(|n| n.saturating_mul(sign)),
        mate_white: result.mate.map(|n| n.saturating_mul(sign)),
        best: result.best_move,
        depth: result.depth,
    })
}
pub fn check(a: &Attempt, executable: &Path, cancel: &AtomicBool) -> Result<Feedback> {
    let mut session = None;
    check_with_session(a, executable, &mut session, cancel)
}
pub fn check_with_session(
    a: &Attempt,
    executable: &Path,
    session: &mut Option<engine::EngineSession>,
    cancel: &AtomicBool,
) -> Result<Feedback> {
    let mut first = true;
    check_with(a, &mut |r, _| {
        let reset = first;
        first = false;
        engine::analyze_with_session(session, executable, r, cancel, 1, reset)
    })
}
/// The callback lets browser searches checkpoint between positions while
/// retaining the same grading rules and full-history requests as the desktop.
pub fn check_with(
    a: &Attempt,
    search: &mut impl FnMut(&EngineRequest, bool) -> Result<EngineResult>,
) -> Result<Feedback> {
    if a.state != "checking" {
        return Err("This answer is not waiting for an engine check.".into());
    }
    let mut request = a.exercise.request();
    if a.mode == "tactics" {
        request.moves.extend(
            a.exercise
                .tactic
                .as_ref()
                .ok_or("The tactic is not verified yet.")?
                .line
                .iter()
                .take(a.cursor)
                .cloned(),
        );
    }
    let before = evaluate_with(&request, search)?;
    request.moves.push(a.uci.clone());
    let after = evaluate_with(&request, search)?;
    let mut exercise = a.exercise.clone();
    exercise.fen = position(a)?;
    let mut result = judge_with(&exercise, &a.uci, &before, &after, a.mode == "avoidance")?;
    result.best = san(&a.exercise.fen, &a.exercise.best);
    result.original = san(&a.exercise.fen, &a.exercise.played);
    result.continuation = feedback(&a.exercise, "", false, None, "").continuation;
    Ok(result)
}
