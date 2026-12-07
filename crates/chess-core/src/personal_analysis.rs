//! Reproducible local engine review; never presented as Chess.com Accuracy.
use crate::{chess, chesscom, engine, store};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
type Result<T> = std::result::Result<T, String>;
const VERSION: i64 = 4;

fn hash_file_sha256(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Evaluation {
    pub cp_white: Option<i32>,
    pub mate_white: Option<i32>,
    pub best: String,
    pub depth: u32,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct AssessedMove {
    pub node: usize,
    pub child: usize,
    pub side: String,
    pub played: String,
    pub best: String,
    pub loss_cp: Option<i32>,
    pub label: String,
    pub before: Evaluation,
    pub after: Evaluation,
}
#[allow(clippy::too_many_arguments)]
pub fn assess(
    node: usize,
    child: usize,
    side: &str,
    uci: &str,
    san: &str,
    best_san: &str,
    before: Evaluation,
    after: Evaluation,
) -> AssessedMove {
    let sign = if side == "white" { 1 } else { -1 };
    let is_best = uci == before.best;
    let loss = before.cp_white.zip(after.cp_white).map(|(a, b)| {
        if is_best {
            0
        } else {
            ((a.clamp(-2000, 2000) - b.clamp(-2000, 2000)) * sign).max(0)
        }
    });
    let label = if is_best {
        "Engine choice"
    } else if before.mate_white.is_some_and(|m| m.signum() == sign)
        && !after.mate_white.is_some_and(|m| m.signum() == sign)
    {
        "Lost forced mate"
    } else if !before.mate_white.is_some_and(|m| m.signum() == -sign)
        && after.mate_white.is_some_and(|m| m.signum() == -sign)
    {
        "Allowed forced mate"
    } else {
        match loss {
            Some(n) if n >= 200 => "Large loss",
            Some(n) if n >= 100 => "Medium loss",
            Some(n) if n >= 50 => "Small loss",
            Some(_) => "Maintained evaluation",
            None => "Mate sequence",
        }
    };
    AssessedMove {
        node,
        child,
        side: side.into(),
        played: san.into(),
        best: best_san.into(),
        loss_cp: loss,
        label: label.into(),
        before,
        after,
    }
}
pub fn enrich(game: &chess::Game, data: &mut Value) -> Result<()> {
    crate::move_classification::reclassify(game, data)?;
    let moves: Vec<AssessedMove> =
        serde_json::from_value(data["moves"].clone()).map_err(|e| e.to_string())?;
    data["phases"] = crate::game_phase::divide(game, &game.mainline());
    data["summary"]["phase_version"] = json!(crate::game_phase::VERSION);
    data["summary"]["opening_exit"] = crate::game_phase::opening_evaluation(game, &moves);
    data["initial_fen"] = json!(game.nodes[0].fen);
    data["game"] = json!({"headers":game.headers,"plies":game.mainline().len()-1});
    for side in ["white", "black"] {
        let detail = crate::analytics::game_detail(game, data, side)?;
        data["summary"][side]["analytics"] = crate::analytics::compact(&detail);
        data["analytics"][side] = detail;
    }
    data["summary"]["analytics_version"] = json!(crate::analytics::VERSION);
    data["analytics_method"] = json!(crate::analytics::METHOD);
    Ok(())
}
pub fn load(path: &Path, id: i64) -> Result<Option<Value>> {
    let db = store::open(path)?;
    let data: Option<String> = db
        .query_row(
            "SELECT data FROM game_analyses WHERE game_id=?",
            [id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    data.map(|s| {
        let mut value: Value = serde_json::from_str(&s).map_err(|e| e.to_string())?;
        if value["classification_version"] != crate::move_classification::VERSION
            || value["summary"]["phase_version"] != crate::game_phase::VERSION
            || value.get("game").is_none()
            || value["summary"]["analytics_version"] != crate::analytics::VERSION
        {
            enrich(&store::load_game(path, id)?, &mut value)?;
            // Keep the original engine findings and timestamp; avoid overwriting a concurrent review.
            db.execute(
                "UPDATE game_analyses SET summary=?,data=? WHERE game_id=? AND data=?",
                params![value["summary"].to_string(), value.to_string(), id, s],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(value)
    })
    .transpose()
}
/// Upgrade only saved reviews, never scan the master game corpus or rerun an engine.
pub fn backfill_phases(path: &Path) -> Result<()> {
    let db = store::open(path)?;
    let mut statement=db.prepare("SELECT game_id FROM game_analyses WHERE COALESCE(json_extract(summary,'$.phase_version'),0)<>? OR COALESCE(json_extract(summary,'$.analytics_version'),0)<>? OR COALESCE(json_extract(summary,'$.classification_version'),0)<>?").map_err(|e|e.to_string())?;
    let ids = statement
        .query_map(
            [
                crate::game_phase::VERSION,
                crate::analytics::VERSION,
                crate::move_classification::VERSION,
            ],
            |r| r.get::<_, i64>(0),
        )
        .map_err(|e| e.to_string())?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(statement);
    drop(db);
    for id in ids {
        load(path, id)?;
    }
    Ok(())
}
pub fn analyze_game(
    path: &Path,
    id: i64,
    executable: &Path,
    cancel: &AtomicBool,
    progress: impl FnMut(usize, usize),
) -> Result<Value> {
    let mut session = None;
    analyze_game_with_session(path, id, executable, &mut session, cancel, progress)
}
pub fn analyze_game_with_session(
    path: &Path,
    id: i64,
    executable: &Path,
    session: &mut Option<engine::EngineSession>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize),
) -> Result<Value> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Analysis cancelled".into());
    }
    let game = store::load_game(path, id)?;
    let line = game.mainline();
    if line.len() < 2 {
        return Err("This game has no moves to analyse".into());
    }
    let engine_hash = hash_file_sha256(executable)?;
    let nodes = 100_000u64;
    if let Some(data) = load(path, id)?
        && data["engine_sha256"] == engine_hash
        && data["nodes"] == nodes
        && data["version"] == VERSION
    {
        return Ok(data);
    }
    let mut evaluations = vec![];
    let mut variations = vec![];
    let mut alternatives = vec![];
    let mut history = vec![];
    let mut keys = vec![];
    let mut first_search = true;
    for (index, node) in line.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Analysis cancelled. Previously completed games remain saved.".into());
        }
        progress(index, line.len());
        let board = chess::board_state(&game.nodes[*node].fen)?;
        let pos_key = chess::position_key(&board.fen)?;
        keys.push(pos_key);
        let seventy_five = board
            .fen
            .split_whitespace()
            .nth(4)
            .and_then(|s| s.parse::<u32>().ok())
            .is_some_and(|n| n >= 150);
        let five_fold = keys.iter().filter(|k| Some(*k) == keys.last()).count() >= 5;
        let ev = if board.legal_moves.is_empty()
            || board.insufficient_material
            || seventy_five
            || five_fold
        {
            variations.push(vec![]);
            alternatives.push(vec![]);
            Evaluation {
                cp_white: if board.checkmate { None } else { Some(0) },
                mate_white: if board.checkmate {
                    Some(if board.turn == "white" { -1 } else { 1 })
                } else {
                    None
                },
                best: String::new(),
                depth: 0,
            }
        } else {
            let result = engine::analyze_with_session(
                session,
                executable,
                &engine::EngineRequest {
                    initial_fen: game.nodes[0].fen.clone(),
                    moves: history.clone(),
                    nodes: Some(nodes),
                    elo: None,
                },
                cancel,
                2,
                first_search,
            )?;
            first_search = false;
            let sign = if board.turn == "white" { 1 } else { -1 };
            variations.push(result.pv.clone());
            alternatives.push(crate::move_classification::candidates(&result, &board.turn));
            Evaluation {
                cp_white: result.score_cp.map(|n| n.saturating_mul(sign)),
                mate_white: result.mate.map(|n| n.saturating_mul(sign)),
                best: result.best_move,
                depth: result.depth,
            }
        };
        evaluations.push(ev);
        if let Some(next) = line.get(index + 1) {
            history.push(game.nodes[*next].uci.clone());
        }
    }
    let mut moves = vec![];
    for (index, pair) in line.windows(2).enumerate() {
        let board = chess::board_state(&game.nodes[pair[0]].fen)?;
        let best = board
            .legal_moves
            .iter()
            .find(|m| m.uci == evaluations[index].best)
            .map(|m| m.san.clone())
            .unwrap_or_default();
        moves.push(assess(
            pair[0],
            pair[1],
            &board.turn,
            &game.nodes[pair[1]].uci,
            &game.nodes[pair[1]].san,
            &best,
            evaluations[index].clone(),
            evaluations[index + 1].clone(),
        ));
    }
    let mut summary = json!({});
    for side in ["white", "black"] {
        let entries = moves.iter().filter(|m| m.side == side).collect::<Vec<_>>();
        let losses = entries.iter().filter_map(|m| m.loss_cp).collect::<Vec<_>>();
        summary[side] = json!({"moves":entries.len(),"compared_moves":losses.len(),"cp_loss_sum":losses.iter().map(|n|*n as i64).sum::<i64>(),"large_losses":entries.iter().filter(|m|m.label=="Large loss").count(),"mate_errors":entries.iter().filter(|m|m.label=="Lost forced mate"||m.label=="Allowed forced mate").count()});
    }
    let graded = moves
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut v = serde_json::to_value(m).expect("Serializable assessed move");
            v["alternatives"] = json!(alternatives[i]);
            v["pv"] = json!(variations[i]);
            v["reply_pv"] = json!(variations[i + 1]);
            v
        })
        .collect::<Vec<_>>();
    let mut data = json!({"game_id":id,"initial_fen":game.nodes[0].fen,"engine_sha256":engine_hash,"nodes":nodes,"version":VERSION,"updated":chesscom::now(),"summary":summary,"moves":graded,"classification_method":crate::move_classification::METHOD,"method":"Local engine, 100,000 nodes per position, full game history. Centipawn losses compare consecutive evaluations from the mover’s side, clamp to ±2,000 cp and floor at zero. Engine-choice moves have zero loss. Forced mates are classified separately and excluded from the centipawn average. This is not Chess.com Accuracy."});
    enrich(&game, &mut data)?;
    summary = data["summary"].clone();
    if cancel.load(Ordering::Relaxed) {
        return Err("Analysis cancelled".into());
    }
    store::open(path)?.execute("INSERT INTO game_analyses(game_id,engine,nodes,version,summary,data,updated) VALUES(?,?,?,?,?,?,?) ON CONFLICT(game_id) DO UPDATE SET engine=excluded.engine,nodes=excluded.nodes,version=excluded.version,summary=excluded.summary,data=excluded.data,updated=excluded.updated",params![id,engine_hash,nodes,VERSION,summary.to_string(),data.to_string(),chesscom::now()]).map_err(|e|e.to_string())?;
    progress(line.len(), line.len());
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cp(n: i32, best: &str) -> Evaluation {
        Evaluation {
            cp_white: Some(n),
            mate_white: None,
            best: best.into(),
            depth: 15,
        }
    }
    #[test]
    fn losses_use_mover_perspective_and_separate_forced_mates() {
        let white = assess(
            0,
            1,
            "white",
            "a2a3",
            "a3",
            "e4",
            cp(50, "e2e4"),
            cp(-200, ""),
        );
        assert_eq!(white.loss_cp, Some(250));
        assert_eq!(white.label, "Large loss");
        let black = assess(
            1,
            2,
            "black",
            "a7a6",
            "a6",
            "e5",
            cp(-50, "e7e5"),
            cp(100, ""),
        );
        assert_eq!(black.loss_cp, Some(150));
        let best = assess(
            0,
            1,
            "white",
            "e2e4",
            "e4",
            "e4",
            cp(50, "e2e4"),
            cp(-200, ""),
        );
        assert_eq!(best.loss_cp, Some(0));
        assert_eq!(best.label, "Engine choice");
        let lost = assess(
            0,
            1,
            "black",
            "a7a6",
            "a6",
            "Qh4#",
            Evaluation {
                cp_white: None,
                mate_white: Some(-2),
                best: "d8h4".into(),
                depth: 15,
            },
            cp(0, ""),
        );
        assert_eq!(lost.loss_cp, None);
        assert_eq!(lost.label, "Lost forced mate");
    }
}
