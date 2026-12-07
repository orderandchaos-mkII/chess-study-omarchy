//! Shared, versioned move grades for native and web reviews.
mod brilliance;
use crate::{
    chess::{self, Game},
    engine::EngineResult,
    personal_analysis::{AssessedMove, Evaluation},
};
use pgn_reader::shakmaty::Position;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const VERSION: u32 = 2;
pub const METHOD: &str = "Move grades v2. Winning chance uses the Lichess curve, 100 / (1 + exp(−0.00368208 × cp)), with cp capped at ±1,000 and scores viewed from the mover's side. Inaccuracy, Mistake and Blunder begin at losses of 5, 10 and 15 percentage points. Forced-mate transitions use Lichess's separate rules: losing a mate while still above +999/+700 cp, or allowing mate when already below −999/−700 cp, is an Inaccuracy/Mistake; otherwise it is a Blunder. Best is the engine's first choice; Excellent loses at most 1 percentage point and Good loses less than 5. Great is our additional label: the best move, at least two legal choices, at least 48% chance afterwards, and a gap of at least 20 percentage points to the second engine line at the same depth. Brilliant adapts LiChess Tools' 16 principles and five weighted sacrifice types (sound, mating, combination, positional, quiet), with a score threshold of 70/100. Material offers are resolved with a bounded capture search; forced moves and promotions are excluded. Opening-book membership is not inferred. Missing engine lines cannot establish Great or material recovery. These positive grades are local heuristics, not official Lichess or Chess.com grades. Results depend on engine and search budget. Centipawn-loss averages remain a separate metric.";

/// Root alternatives, stored from White's perspective like all saved evaluations.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Candidate {
    pub evaluation: Evaluation,
    pub pv: Vec<String>,
}
pub fn candidates(result: &EngineResult, side: &str) -> Vec<Candidate> {
    let sign = if side == "white" { 1 } else { -1 };
    result
        .variations
        .iter()
        .filter_map(|v| {
            Some(Candidate {
                evaluation: Evaluation {
                    cp_white: v.score_cp.map(|n| n.saturating_mul(sign)),
                    mate_white: v.mate.map(|n| n.saturating_mul(sign)),
                    best: v.pv.first()?.clone(),
                    depth: v.depth,
                },
                pv: v.pv.clone(),
            })
        })
        .collect()
}
pub fn win_percent(e: &Evaluation, side: &str) -> Option<f64> {
    let sign = if side == "white" { 1.0 } else { -1.0 };
    if let Some(m) = e.mate_white {
        return if m == 0 {
            None
        } else {
            Some(if m as f64 * sign > 0.0 { 100.0 } else { 0.0 })
        };
    }
    e.cp_white
        .map(|cp| 100.0 / (1.0 + (-0.00368208 * cp.clamp(-1000, 1000) as f64 * sign).exp()))
}
fn loss_grade(loss: f64) -> &'static str {
    if loss >= 15.0 {
        "Blunder"
    } else if loss >= 10.0 {
        "Mistake"
    } else if loss >= 5.0 {
        "Inaccuracy"
    } else if loss > 1.0 {
        "Good"
    } else {
        "Excellent"
    }
}
fn mate_grade(m: &AssessedMove) -> Option<&'static str> {
    let sign = if m.side == "white" { 1 } else { -1 };
    let before = m.before.mate_white.map(|v| v.signum() * sign);
    let after = m.after.mate_white.map(|v| v.signum() * sign);
    let advantage = if before == Some(1) && (m.after.cp_white.is_some() || after == Some(-1)) {
        Some(m.after.cp_white.unwrap_or(0).saturating_mul(sign))
    } else if m.before.cp_white.is_some() && after == Some(-1) {
        Some(m.before.cp_white.unwrap().saturating_mul(-sign))
    } else {
        None
    };
    advantage.map(|cp| {
        if cp > 999 {
            "Inaccuracy"
        } else if cp > 700 {
            "Mistake"
        } else {
            "Blunder"
        }
    })
}
/// Compare only distinct legal lines from the same completed root iteration.
fn candidate_gap(game: &Game, m: &AssessedMove, lines: &[Candidate]) -> Option<f64> {
    let (first, second) = (lines.first()?, lines.get(1)?);
    if first.evaluation.depth == 0
        || first.evaluation.depth != second.evaluation.depth
        || first.evaluation.depth != m.before.depth
        || first.evaluation.best != m.before.best
        || first.evaluation.best == second.evaluation.best
    {
        return None;
    }
    let position = chess::position(&game.nodes.get(m.node)?.fen).ok()?;
    for line in [first, second] {
        if line.pv.first() != Some(&line.evaluation.best) {
            return None;
        }
        line.evaluation
            .best
            .parse::<pgn_reader::shakmaty::uci::UciMove>()
            .ok()?
            .to_move(&position)
            .ok()?;
    }
    Some(
        (win_percent(&first.evaluation, &m.side)? - win_percent(&second.evaluation, &m.side)?)
            .max(0.0),
    )
}
pub fn classify(game: &Game, m: &AssessedMove, continuation: &[String]) -> Value {
    classify_with_context(game, m, continuation, &[], None)
}
pub fn classify_with_context(
    game: &Game,
    m: &AssessedMove,
    continuation: &[String],
    lines: &[Candidate],
    two_before: Option<&Evaluation>,
) -> Value {
    let is_best = game
        .nodes
        .get(m.child)
        .is_some_and(|n| !m.before.best.is_empty() && n.uci == m.before.best);
    let before = win_percent(&m.before, &m.side);
    let after = win_percent(&m.after, &m.side);
    let loss = before
        .zip(after)
        .map(|(a, b)| if is_best { 0.0 } else { (a - b).max(0.0) });
    let mate_error = if is_best { None } else { mate_grade(m) };
    let base = if let Some(label) = mate_error {
        label
    } else if before.is_none() || after.is_none() {
        "Unclassified"
    } else if is_best {
        "Best"
    } else if m.before.mate_white.is_some() && m.after.mate_white.is_some() {
        "Mate sequence"
    } else {
        loss.map(loss_grade).unwrap_or("Unclassified")
    };
    let mut grade = json!({"name":base,"version":VERSION,"win_percent_before":before,"win_percent_after":after,"win_percent_loss":loss});
    if mate_error.is_some() || !["Best", "Excellent", "Good"].contains(&base) {
        return grade;
    }
    let gap = candidate_gap(game, m, lines);
    let legal_choices = game
        .nodes
        .get(m.node)
        .and_then(|n| chess::position(&n.fen).ok())
        .map(|p| p.legal_moves().len())
        .unwrap_or(0);
    if is_best
        && legal_choices > 1
        && after.is_some_and(|p| p >= 48.0)
        && gap.is_some_and(|g| g >= 20.0)
    {
        grade["name"] = json!("Great");
        grade["reason"] = json!(
            "The engine's best move is at least 20 winning-chance points better than its second choice."
        );
        grade["alternative_gap"] = json!(gap);
    }
    if let Some(proof) = brilliance::analyze(game, m, continuation, gap, two_before) {
        if proof["is_brilliant"] == true {
            grade["name"] = json!("Brilliant");
            grade["reason"] = proof["label"].clone();
            grade["sacrifice"] = json!({"line":proof["line"],"material_conceded":proof["material_conceded"],"description":proof["label"]});
        }
        grade["brilliance"] = proof;
    }
    grade
}

/// Regrade saved findings without changing engine evidence, budgets or dates.
/// Old reviews lack MultiPV; never invent the evidence required for Great.
pub fn reclassify(game: &Game, data: &mut Value) -> Result<(), String> {
    if data["classification_version"] == VERSION {
        return Ok(());
    }
    let moves: Vec<AssessedMove> =
        serde_json::from_value(data["moves"].clone()).map_err(|e| e.to_string())?;
    let main = game.mainline();
    let mainline_pos: std::collections::HashMap<usize, usize> = main
        .iter()
        .enumerate()
        .map(|(pos, &node)| (node, pos))
        .collect();
    let move_by_node: std::collections::HashMap<usize, usize> = moves
        .iter()
        .enumerate()
        .map(|(idx, m)| (m.node, idx))
        .collect();
    for (i, m) in moves.iter().enumerate() {
        let raw = &data["moves"][i];
        let reply =
            serde_json::from_value::<Vec<String>>(raw["reply_pv"].clone()).unwrap_or_default();
        let lines = serde_json::from_value::<Vec<Candidate>>(raw["alternatives"].clone())
            .unwrap_or_default();
        let two_before = mainline_pos
            .get(&m.node)
            .and_then(|pos| pos.checked_sub(2))
            .and_then(|prev_pos| main.get(prev_pos))
            .and_then(|prev_node| move_by_node.get(prev_node))
            .and_then(|&idx| moves.get(idx))
            .map(|prev| &prev.before);
        let grade = classify_with_context(game, m, &reply, &lines, two_before);
        data["moves"][i]["classification"] = grade;
    }
    data["classification_version"] = json!(VERSION);
    data["classification_method"] = json!(METHOD);
    data["summary"]["classification_version"] = json!(VERSION);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::personal_analysis::assess;
    fn ev(cp: i32, best: &str) -> Evaluation {
        Evaluation {
            cp_white: Some(cp),
            mate_white: None,
            best: best.into(),
            depth: 20,
        }
    }
    fn sample(side: &str, before: i32, after: i32) -> (Game, AssessedMove) {
        let fen = if side == "white" {
            chess::START_FEN.to_string()
        } else {
            chess::START_FEN.replace(" w ", " b ")
        };
        let mut game = Game::new(&fen).unwrap();
        let uci = if side == "white" { "a2a3" } else { "a7a6" };
        let best = if side == "white" { "e2e4" } else { "e7e5" };
        let child = game.add_move(0, uci).unwrap();
        let sign = if side == "white" { 1 } else { -1 };
        let m = assess(
            0,
            child,
            side,
            uci,
            "a3",
            "e4",
            ev(before * sign, best),
            ev(after * sign, ""),
        );
        (game, m)
    }
    #[test]
    fn exact_percentage_boundaries() {
        for (loss, name) in [
            (0.0, "Excellent"),
            (1.0, "Excellent"),
            (1.001, "Good"),
            (4.999, "Good"),
            (5.0, "Inaccuracy"),
            (9.999, "Inaccuracy"),
            (10.0, "Mistake"),
            (14.999, "Mistake"),
            (15.0, "Blunder"),
        ] {
            assert_eq!(loss_grade(loss), name);
        }
    }
    #[test]
    fn article_examples_and_both_colours() {
        for side in ["white", "black"] {
            for (before, after, name) in [
                (1100, 800, "Good"),
                (900, 600, "Inaccuracy"),
                (700, 400, "Mistake"),
                (500, 200, "Blunder"),
            ] {
                let (g, m) = sample(side, before, after);
                assert_eq!(classify(&g, &m, &[])["name"], name);
            }
        }
        assert_eq!(win_percent(&ev(0, ""), "white"), Some(50.0));
        assert_eq!(
            win_percent(&ev(50000, ""), "white"),
            win_percent(&ev(1000, ""), "white")
        );
    }
    #[test]
    fn mates_use_separate_thresholds_and_missing_scores_are_unknown() {
        for side in ["white", "black"] {
            for (cp, label) in [
                (1000, "Inaccuracy"),
                (999, "Mistake"),
                (701, "Mistake"),
                (700, "Blunder"),
                (0, "Blunder"),
            ] {
                let (g, mut m) = sample(side, 0, cp);
                let sign = if side == "white" { 1 } else { -1 };
                m.before.cp_white = None;
                m.before.mate_white = Some(3 * sign);
                assert_eq!(classify(&g, &m, &[])["name"], label);
                m.before = ev(-cp * sign, "e2e4");
                m.after.cp_white = None;
                m.after.mate_white = Some(-3 * sign);
                assert_eq!(classify(&g, &m, &[])["name"], label);
            }
        }
        let (g, mut m) = sample("white", 0, 0);
        m.after.cp_white = None;
        assert_eq!(classify(&g, &m, &[])["name"], "Unclassified");
    }
    #[test]
    fn great_requires_two_distinct_legal_same_depth_lines() {
        let (g, mut m) = sample("white", 0, 0);
        m.before.best = "a2a3".into();
        let mut lines = vec![
            Candidate {
                evaluation: m.before.clone(),
                pv: vec!["a2a3".into()],
            },
            Candidate {
                evaluation: ev(-300, "e2e4"),
                pv: vec!["e2e4".into()],
            },
        ];
        assert_eq!(
            classify_with_context(&g, &m, &[], &lines, None)["name"],
            "Great"
        );
        assert_eq!(classify(&g, &m, &[])["name"], "Best");
        lines[1].evaluation.depth = 19;
        assert_eq!(
            classify_with_context(&g, &m, &[], &lines, None)["name"],
            "Best"
        );
        lines[1].evaluation.depth = 20;
        lines[1].evaluation.best = "a2a3".into();
        lines[1].pv = vec!["a2a3".into()];
        assert_eq!(
            classify_with_context(&g, &m, &[], &lines, None)["name"],
            "Best"
        );
    }
    #[test]
    fn best_move_never_downgraded_on_mate_horizon_flip() {
        let (g, mut m) = sample("white", 0, 200);
        m.before.cp_white = None;
        m.before.mate_white = Some(5);
        m.before.best = "a2a3".into();
        m.after.cp_white = Some(200);
        m.after.mate_white = None;
        assert_eq!(classify(&g, &m, &[])["name"], "Best");
    }
}
