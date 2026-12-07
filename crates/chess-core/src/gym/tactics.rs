//! Bounded puzzle extraction: best-defence search, decisive attacker choices,
//! and an actual, sustained material gain. See research/move-classification.md.
use super::*;
use pgn_reader::shakmaty::{Color, Position};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Solution {
    pub line: Vec<String>,
    pub gain: i32,
    pub mate: bool,
}
fn material(fen: &str, side: &str) -> Result<i32> {
    let p = chess::position(fen)?;
    let color = if side == "white" {
        Color::White
    } else {
        Color::Black
    };
    Ok(p.board()
        .occupied()
        .into_iter()
        .filter_map(|s| p.board().piece_at(s))
        .map(|p| {
            let v = chess::piece_value(p.role);
            if p.color == color { v } else { -v }
        })
        .sum())
}
fn pv_gain(e: &Exercise) -> i32 {
    let Ok(start) = material(&e.fen, &e.side) else {
        return 0;
    };
    let mut fen = e.fen.clone();
    let mut gain = 0;
    for u in &e.pv {
        let Ok(b) = chess::play(&fen, u) else {
            return 0;
        };
        fen = b.fen;
        gain = material(&fen, &e.side).unwrap_or(start) - start;
    }
    gain
}
pub(super) fn candidate(e: &Exercise) -> bool {
    let sign = if e.side == "white" { 1 } else { -1 };
    e.before.mate_white.is_some_and(|n| n * sign > 0)
        || pv_gain(e) > 2
        || e.before
            .cp_white
            .zip(e.after.cp_white)
            .is_some_and(|(b, a)| (b - a) * sign >= 200)
}
fn decisive(lines: &[Candidate], side: &str, legal: usize, fen: &str, start: i32) -> bool {
    if legal == 1 {
        return true;
    }
    let Some(a) = lines.first() else {
        return false;
    };
    let Some(b) = lines.get(1) else {
        return false;
    };
    if a.evaluation.depth != b.evaluation.depth {
        return false;
    }
    let sign = if side == "white" { 1 } else { -1 };
    let mate = a.evaluation.mate_white.map(|n| n * sign);
    let other = b.evaluation.mate_white.map(|n| n * sign);
    if mate.is_some_and(|n| n > 0) {
        return !other.is_some_and(|n| n > 0) || mate == Some(1) && other == Some(1);
    }
    // A score gap alone can hide two different material-winning solutions.
    // Abstain when the runner-up also visibly achieves the material target.
    let mut other_fen = fen.to_owned();
    for u in &b.pv {
        let Ok(board) = chess::play(&other_fen, u) else {
            return false;
        };
        other_fen = board.fen;
    }
    if b.pv.len() >= 3 && material(&other_fen, side).unwrap_or(start) - start > 2 {
        return false;
    }
    if other.is_some_and(|n| n < 0) && !mate.is_some_and(|n| n < 0) {
        return true;
    }
    a.evaluation
        .cp_white
        .zip(b.evaluation.cp_white)
        .is_some_and(|(a, b)| (a - b) * sign >= 150)
}
fn sustained(fen: &str, pv: &[String], side: &str, start: i32) -> Option<i32> {
    // Do not stop on a capture that the defender can recapture. Require a
    // best-defence continuation of at least four plies that keeps the full
    // >2 point gain. Inspect its tail too, so delayed recaptures are counted.
    if pv.len() < 4 {
        return None;
    }
    let mut fen = fen.to_owned();
    let mut gain = material(&fen, side).ok()? - start;
    for u in pv.iter().take(24) {
        let Ok(b) = chess::play(&fen, u) else {
            return None;
        };
        if b.checkmate || b.stalemate || b.insufficient_material {
            return None;
        }
        fen = b.fen;
        gain = gain.min(material(&fen, side).ok()? - start);
        if gain <= 2 {
            return None;
        }
    }
    Some(gain)
}

pub fn prepare(e: &Exercise, executable: &Path, cancel: &AtomicBool) -> Result<Option<Solution>> {
    let mut session = None;
    prepare_with_session(e, executable, &mut session, cancel)
}
pub fn prepare_with_session(
    e: &Exercise,
    executable: &Path,
    session: &mut Option<engine::EngineSession>,
    cancel: &AtomicBool,
) -> Result<Option<Solution>> {
    let mut first = true;
    prepare_with(e, cancel, &mut |r, review| {
        let reset = first;
        first = false;
        engine::analyze_with_session(
            session,
            executable,
            r,
            cancel,
            if review { 2 } else { 1 },
            reset,
        )
    })
}
/// Replaying previously completed searches is deterministic; a browser can
/// suspend at the next callback without changing puzzle extraction rules.
pub fn prepare_with(
    e: &Exercise,
    cancel: &AtomicBool,
    search: &mut impl FnMut(&EngineRequest, bool) -> Result<EngineResult>,
) -> Result<Option<Solution>> {
    let mut request = e.request();
    request.nodes = Some(1_000_000);
    let start = material(&e.fen, &e.side)?;
    let mut fen = e.fen.clone();
    let mut line = vec![];
    let mut seen = vec![chess::position_key(&fen)?];
    for ply in 0..24 {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("Tactic search cancelled.".into());
        }
        let (board, terminal) = evaluation_position(&request)?;
        if board.checkmate {
            return Ok((board.turn != e.side).then_some(Solution {
                line,
                gain: material(&fen, &e.side)? - start,
                mate: true,
            }));
        }
        if terminal.is_some() {
            return Ok(None);
        }
        let result = search(&request, true)?;
        let lines = move_classification::candidates(&result, &board.turn);
        if ply == 0 {
            let Some(best) = lines.first() else {
                return Err("The engine did not return an exact tactical score.".into());
            };
            // A move different from the PV is not necessarily a missed tactic.
            let mut actual = request.clone();
            actual.moves.push(e.played.clone());
            let after = evaluate_with(&actual, search)?;
            let sign = if e.side == "white" { 1 } else { -1 };
            let lost_mate = best.evaluation.mate_white.is_some_and(|n| n * sign > 0)
                && !after.mate_white.is_some_and(|n| n * sign > 0);
            let lost_material = best
                .evaluation
                .cp_white
                .zip(after.cp_white)
                .is_some_and(|(b, a)| (b - a) * sign > 200);
            if !lost_mate && !lost_material {
                return Ok(None);
            }
        }
        if board.turn == e.side {
            if !decisive(&lines, &e.side, board.legal_moves.len(), &fen, start) {
                return Ok(None);
            }
        } else if line.len() >= 3
            && material(&fen, &e.side)? - start > 2
            && let Some(gain) = sustained(&fen, &result.pv, &e.side, start)
        {
            let reply = chess::play(&fen, &result.best_move)?;
            if !reply.check {
                line.push(result.best_move);
                return Ok(Some(Solution {
                    line,
                    gain,
                    mate: false,
                }));
            }
        }
        let next = chess::play(&fen, &result.best_move)?;
        let key = chess::position_key(&next.fen)?;
        if seen.contains(&key) {
            return Ok(None);
        }
        seen.push(key);
        line.push(result.best_move.clone());
        request.moves.push(result.best_move);
        fen = next.fen;
    }
    // A truncated line is never a solved puzzle.
    let board = chess::board_state(&fen)?;
    Ok(
        (board.checkmate && board.turn != e.side).then_some(Solution {
            line,
            gain: material(&fen, &e.side)? - start,
            mate: true,
        }),
    )
}
pub fn prepared(c: &Connection, a: &Attempt, solution: Option<Solution>) -> Result<()> {
    if a.state != "preparing" {
        return Err("Stale tactic search.".into());
    }
    if let Some(solution) = solution {
        let mut e = a.exercise.clone();
        e.best = solution.line.first().ok_or("Empty tactic line")?.clone();
        e.pv = solution.line.clone();
        e.themes = crate::tactics::line(&e.fen, &e.pv)
            .and_then(|v| v["tags"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        e.themes.push(
            if solution.mate {
                "checkmate"
            } else {
                "material_gain"
            }
            .into(),
        );
        e.tactic = Some(solution);
        let data = serde_json::to_string(&e).map_err(err)?;
        c.execute("UPDATE gym_attempts SET data=?3,state='choosing',error='' WHERE owner=?1 AND id=?2 AND state='preparing'",params![a.owner,a.id,data]).map_err(err)?;
        // Cache the verified line only if the review card hasn't been replaced.
        c.execute("UPDATE gym_cards SET data=?3 WHERE owner=?1 AND id=(SELECT card FROM gym_attempts WHERE id=?2) AND data=?4",params![a.owner,a.id,data,serde_json::to_string(&a.exercise).map_err(err)?]).map_err(err)?;
    } else {
        c.execute("UPDATE gym_cards SET tactical=0 WHERE owner=?1 AND id=(SELECT card FROM gym_attempts WHERE id=?2) AND data=?3",params![a.owner,a.id,serde_json::to_string(&a.exercise).map_err(err)?]).map_err(err)?;
        c.execute("UPDATE gym_attempts SET state='unavailable',error='This candidate did not produce a clear forced line to mate or a sustained gain above two material points. It has been removed from the tactics pool.' WHERE owner=?1 AND id=?2 AND state='preparing'",params![a.owner,a.id]).map_err(err)?;
    }
    Ok(())
}
pub(super) fn submit(
    c: &Connection,
    a: &Attempt,
    current: &str,
    uci: &str,
    now: i64,
) -> Result<bool> {
    let t = a
        .exercise
        .tactic
        .as_ref()
        .ok_or("The tactic is not verified yet.")?;
    let expected = t.line.get(a.cursor).ok_or("The tactic line is complete.")?;
    let played = chess::play(current, uci)?;
    if uci != expected {
        // An alternative is judged on its quality, not equality with one PV.
        let changed = c
            .execute(
                "UPDATE gym_attempts SET state='checking',uci=?3 WHERE owner=?1 AND id=?2 AND state='choosing' AND cursor=?4",
                params![a.owner, a.id, uci, a.cursor],
            )
            .map_err(err)?;
        return Ok(changed > 0);
    }
    let cursor = if played.checkmate {
        t.line.len()
    } else {
        (a.cursor + 2).min(t.line.len())
    };
    if cursor < t.line.len() {
        c.execute("UPDATE gym_attempts SET cursor=?3 WHERE owner=?1 AND id=?2 AND state='choosing' AND cursor=?4",params![a.owner,a.id,cursor,a.cursor]).map_err(err)?;
    } else {
        let changed = c
            .execute(
                "UPDATE gym_attempts SET state='checking',uci=?3,cursor=?4 WHERE owner=?1 AND id=?2 AND state='choosing' AND cursor=?5",
                params![a.owner, a.id, uci, cursor, a.cursor],
            )
            .map_err(err)?;
        if changed == 0 {
            return Ok(false);
        }
        let explanation = if t.mate {
            "You found the full checkmating line.".into()
        } else {
            format!(
                "You completed the line and secured at least {} points of material against the engine’s best defence.",
                t.gain
            )
        };
        let mut result = feedback(&a.exercise, uci, true, None, &explanation);
        result.chosen = san(current, uci);
        finish(c, a.owner, a.id, &result, now)?;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alternative_material_wins_make_the_candidate_ambiguous() {
        let fen = "6k1/8/8/8/3q4/8/8/3R2K1 w - - 0 1";
        let line = |cp, best: &str, pv: &str| Candidate {
            evaluation: Evaluation {
                cp_white: Some(cp),
                mate_white: None,
                best: best.into(),
                depth: 20,
            },
            pv: pv.split_whitespace().map(str::to_owned).collect(),
        };
        let lines = [
            line(900, "d1d4", "d1d4 g8f7 g1h2"),
            line(300, "g1h2", "g1h2 g8f7 d1d4"),
        ];
        assert!(!decisive(
            &lines,
            "white",
            10,
            fen,
            material(fen, "white").unwrap()
        ));
    }
    #[test]
    fn material_counts_promotions_en_passant_and_both_colours() {
        let promotion = "7k/P7/8/8/8/8/8/K7 w - - 0 1";
        let after = chess::play(promotion, "a7a8q").unwrap();
        assert_eq!(
            material(&after.fen, "white").unwrap() - material(promotion, "white").unwrap(),
            8
        );
        assert_eq!(
            material(&after.fen, "black").unwrap(),
            -material(&after.fen, "white").unwrap()
        );
        let ep = "7k/8/8/3pP3/8/8/8/K7 w - d6 0 1";
        assert_eq!(
            material(&chess::play(ep, "e5d6").unwrap().fen, "white").unwrap()
                - material(ep, "white").unwrap(),
            1
        );
    }
    #[test]
    fn temporary_capture_peaks_and_exactly_two_points_do_not_pass() {
        let fen = "3r2k1/3Q4/8/8/8/8/P7/6K1 b - - 0 1";
        let pv = ["d8d7", "g1f2", "g8f7", "f2e3"].map(str::to_owned);
        // White appears ahead by nine immediately before Black recaptures.
        assert_eq!(sustained(fen, &pv, "white", -5), None);
        let fen = "6k1/8/8/8/8/P7/P7/6K1 b - - 0 1";
        let pv = ["g8f7", "g1f2", "f7e6", "f2e3"].map(str::to_owned);
        assert_eq!(sustained(fen, &pv, "white", 0), None);
        assert_eq!(sustained(fen, &pv, "white", -1), Some(3));
    }
}
