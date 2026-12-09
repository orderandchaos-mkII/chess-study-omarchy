//! Evaluation bar normalization, move grades, Cairo eval chart projection, and
//! Key Moments extraction from saved `game_analyses` JSON.

use chess_core::{chess::Game, game_phase};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MoveGrade {
    Brilliant,
    Great,
    Best,
    Excellent,
    Good,
    Inaccuracy,
    Mistake,
    Blunder,
}

impl MoveGrade {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Brilliant" => Some(Self::Brilliant),
            "Great" => Some(Self::Great),
            "Best" => Some(Self::Best),
            "Excellent" => Some(Self::Excellent),
            "Good" => Some(Self::Good),
            "Inaccuracy" => Some(Self::Inaccuracy),
            "Mistake" => Some(Self::Mistake),
            "Blunder" => Some(Self::Blunder),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Brilliant => "Brilliant",
            Self::Great => "Great",
            Self::Best => "Best",
            Self::Excellent => "Excellent",
            Self::Good => "Good",
            Self::Inaccuracy => "Inaccuracy",
            Self::Mistake => "Mistake",
            Self::Blunder => "Blunder",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::Brilliant => "grade-brilliant",
            Self::Great => "grade-great",
            Self::Best => "grade-best",
            Self::Excellent => "grade-excellent",
            Self::Good => "grade-good",
            Self::Inaccuracy => "grade-inaccuracy",
            Self::Mistake => "grade-mistake",
            Self::Blunder => "grade-blunder",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Brilliant => "!!",
            Self::Great => "!",
            Self::Best => "★",
            Self::Excellent => "✓",
            Self::Good => "•",
            Self::Inaccuracy => "?!",
            Self::Mistake => "?",
            Self::Blunder => "??",
        }
    }
}

/// Evaluation always stored from White's perspective.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EvalScore {
    pub cp_white: Option<i32>,
    pub mate_white: Option<i32>,
}

impl EvalScore {
    /// Converts a side-to-move engine score into White's perspective.
    pub fn from_turn_score(cp: Option<i32>, mate: Option<i32>, turn: &str) -> Self {
        let sign = if turn == "black" { -1 } else { 1 };
        Self {
            cp_white: cp.map(|v| v.saturating_mul(sign)),
            // In UCI, `score mate 0` means the side to move is checkmated.
            mate_white: mate.map(|v| {
                if v == 0 {
                    -sign
                } else {
                    v.saturating_mul(sign)
                }
            }),
        }
    }

    /// Clamped score in pawns (`-6.0..=+6.0`) for vertical bar and eval chart.
    pub fn clamped_pawns(self) -> f64 {
        if let Some(m) = self.mate_white {
            return match m.cmp(&0) {
                std::cmp::Ordering::Greater => 6.0,
                std::cmp::Ordering::Less => -6.0,
                std::cmp::Ordering::Equal => 0.0,
            };
        }
        self.cp_white
            .map(|cp| (f64::from(cp) / 100.0).clamp(-6.0, 6.0))
            .unwrap_or(0.0)
    }

    /// Fraction of the vertical eval bar filled with White (`0.02..=0.98`).
    pub fn white_share(self) -> f64 {
        if let Some(m) = self.mate_white {
            return match m.cmp(&0) {
                std::cmp::Ordering::Greater => 0.98,
                std::cmp::Ordering::Less => 0.02,
                std::cmp::Ordering::Equal => 0.5,
            };
        }
        let pawns = self.clamped_pawns();
        // Gentle non-linear compression so +/-1..3 pawn edges read vividly while
        // saturating cleanly at +/-6 pawns.
        let shaped = (pawns / 3.2).tanh();
        (0.5 + shaped * 0.46).clamp(0.04, 0.96)
    }

    pub fn format_label(self) -> String {
        if let Some(m) = self.mate_white {
            if m == 0 {
                return "M".into();
            }
            return format!("{}M{}", if m > 0 { "+" } else { "−" }, m.unsigned_abs());
        }
        match self.cp_white {
            Some(cp) if cp.unsigned_abs() < 5 => "0.0".into(),
            Some(cp) => {
                let pawns = f64::from(cp) / 100.0;
                if pawns > 0.0 {
                    format!("+{pawns:.1}")
                } else {
                    format!("−{:.1}", pawns.abs())
                }
            }
            None => "—".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GradeCounts {
    pub brilliant: usize,
    pub great: usize,
    pub best: usize,
    pub excellent: usize,
    pub good: usize,
    pub inaccuracy: usize,
    pub mistake: usize,
    pub blunder: usize,
}

impl GradeCounts {
    pub fn add(&mut self, grade: MoveGrade) {
        match grade {
            MoveGrade::Brilliant => self.brilliant += 1,
            MoveGrade::Great => self.great += 1,
            MoveGrade::Best => self.best += 1,
            MoveGrade::Excellent => self.excellent += 1,
            MoveGrade::Good => self.good += 1,
            MoveGrade::Inaccuracy => self.inaccuracy += 1,
            MoveGrade::Mistake => self.mistake += 1,
            MoveGrade::Blunder => self.blunder += 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EvalPoint {
    pub ply: usize,
    pub node: usize,
    pub clamped_pawns: f64,
    pub label: String,
    pub grade: Option<MoveGrade>,
    pub is_key_moment: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct KeyMoment {
    pub ply: usize,
    pub node: usize,
    pub pre_node: usize,
    pub move_label: String,
    pub side: String,
    pub grade: MoveGrade,
    pub swing_score: f64,
    pub best_san: String,
    pub loss_label: String,
    pub refutation_pv: Vec<String>,
    pub refutation_pv_tokens: Vec<String>,
    pub refutation_line_san: String,
    pub best_pv: Vec<String>,
    pub best_pv_tokens: Vec<String>,
    pub best_line_san: String,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewSummary {
    pub points: Vec<EvalPoint>,
    pub key_moments: Vec<KeyMoment>,
    pub grades_by_node: HashMap<usize, MoveGrade>,
    pub evals_by_node: HashMap<usize, EvalScore>,
    pub white_grades: GradeCounts,
    pub black_grades: GradeCounts,
    pub white_avg_cp_loss: Option<f64>,
    pub black_avg_cp_loss: Option<f64>,
}

fn parse_eval(v: &Json) -> EvalScore {
    let clamp_i32 = |n: i64| n.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    EvalScore {
        cp_white: v["cp_white"].as_i64().map(clamp_i32),
        mate_white: v["mate_white"].as_i64().map(clamp_i32),
    }
}

fn avg_cp_loss(summary: &Json, side: &str) -> Option<f64> {
    let s = &summary[side];
    let compared = s["compared_moves"].as_u64()?;
    if compared == 0 {
        return None;
    }
    let sum = s["cp_loss_sum"].as_i64()?;
    Some(sum as f64 / compared as f64)
}

fn parse_uci_list(v: &Json) -> Vec<String> {
    v.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().filter(|s| !s.is_empty()).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Formats up to `max_plies` UCI moves from `fen` into per-ply compact SAN
/// tokens (omitting redundant black move numbers after a preceding white move,
/// and using non-breaking hyphens so castling notation stays intact).
pub fn format_compact_pv_tokens(fen: &str, pv: &[String], max_plies: usize) -> Vec<String> {
    if pv.is_empty() || max_plies == 0 {
        return Vec::new();
    }
    let Ok(mut scratch) = Game::new(fen) else {
        return Vec::new();
    };
    let mut cursor = 0usize;
    let mut parts = Vec::new();
    for (i, uci) in pv.iter().take(max_plies).enumerate() {
        let parent_fen = scratch.nodes[cursor].fen.clone();
        let Ok(next) = scratch.add_move(cursor, uci) else {
            break;
        };
        let mut fields = parent_fen.split_whitespace();
        let _board = fields.next();
        let turn = fields.next().unwrap_or("w");
        let fullmove = fields.nth(3).unwrap_or("1");
        let san = scratch.nodes[next].san.replace('-', "\u{2011}");
        if turn == "w" {
            parts.push(format!("{fullmove}. {san}"));
        } else if i == 0 {
            parts.push(format!("{fullmove}... {san}"));
        } else {
            parts.push(san);
        }
        cursor = next;
    }
    parts
}

/// Formats up to `max_plies` UCI moves from `fen` as a compact PGN string.
pub fn format_compact_pv(fen: &str, pv: &[String], max_plies: usize) -> String {
    format_compact_pv_tokens(fen, pv, max_plies).join(" ")
}

/// Builds a calm, digest-ready `ReviewSummary` (eval curve + top 5 key moments
/// + optional collapsed details) from a saved `game_analyses` JSON document.
pub fn summarize_review(game: &Game, review: &Json) -> ReviewSummary {
    let mut out = ReviewSummary {
        white_avg_cp_loss: avg_cp_loss(&review["summary"], "white"),
        black_avg_cp_loss: avg_cp_loss(&review["summary"], "black"),
        ..Default::default()
    };
    let Some(moves) = review["moves"].as_array() else {
        return out;
    };

    if let Some(first) = moves.first() {
        let start_eval = parse_eval(&first["before"]);
        out.evals_by_node.insert(0, start_eval);
        out.points.push(EvalPoint {
            ply: 0,
            node: 0,
            clamped_pawns: start_eval.clamped_pawns(),
            label: start_eval.format_label(),
            grade: None,
            is_key_moment: false,
        });
    }

    let mut candidates = Vec::new();
    for (idx, m) in moves.iter().enumerate() {
        let Some(child_u64) = m["child"].as_u64() else {
            continue;
        };
        let pre_node = m["node"].as_u64().unwrap_or(0) as usize;
        let child = child_u64 as usize;
        let side = m["side"].as_str().unwrap_or("white").to_string();
        let after = parse_eval(&m["after"]);
        let before = parse_eval(&m["before"]);
        let grade = m["classification"]["name"]
            .as_str()
            .and_then(MoveGrade::from_name);

        out.evals_by_node.entry(pre_node).or_insert(before);
        out.evals_by_node.insert(child, after);

        if let Some(g) = grade {
            out.grades_by_node.insert(child, g);
            if side == "white" {
                out.white_grades.add(g);
            } else {
                out.black_grades.add(g);
            }

            let win_drop = m["classification"]["win_percent_loss"]
                .as_f64()
                .or_else(|| m["classification"]["win_loss"].as_f64())
                .or_else(|| m["loss_cp"].as_f64().map(|cp| (cp / 12.0).min(100.0)))
                .or_else(|| {
                    (before.mate_white.is_some() != after.mate_white.is_some()).then_some(50.0)
                })
                .unwrap_or(0.0)
                .abs();
            let priority_bonus = match g {
                MoveGrade::Brilliant => 45.0,
                MoveGrade::Blunder => 30.0,
                MoveGrade::Mistake => 16.0,
                MoveGrade::Great => 22.0,
                _ => 0.0,
            };
            let is_notable = matches!(
                g,
                MoveGrade::Brilliant | MoveGrade::Great | MoveGrade::Mistake | MoveGrade::Blunder
            );
            if is_notable && child < game.nodes.len() {
                let best_san = m["best"].as_str().unwrap_or("").to_string();
                let loss_label = match g {
                    MoveGrade::Brilliant => "Tactical sacrifice".into(),
                    MoveGrade::Great => "Only critical move".into(),
                    _ => m["loss_cp"]
                        .as_i64()
                        .map(|cp| format!("−{:.1} pawns", cp as f64 / 100.0))
                        .unwrap_or_else(|| {
                            m["label"].as_str().unwrap_or("Eval swing").to_string()
                        }),
                };
                let is_error = matches!(g, MoveGrade::Mistake | MoveGrade::Blunder);
                let mut refutation_pv = if is_error {
                    parse_uci_list(&m["reply_pv"])
                } else {
                    Vec::new()
                };
                if is_error
                    && refutation_pv.is_empty()
                    && let Some(reply_uci) = m["after"]["best"].as_str().filter(|s| !s.is_empty())
                {
                    refutation_pv.push(reply_uci.to_string());
                }
                let refutation_pv_tokens = if is_error {
                    game.nodes
                        .get(child)
                        .map(|n| format_compact_pv_tokens(&n.fen, &refutation_pv, 5))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let refutation_line_san = refutation_pv_tokens.join(" ");

                let mut best_pv = parse_uci_list(&m["pv"]);
                if best_pv.is_empty()
                    && let Some(best_uci) = m["before"]["best"].as_str().filter(|s| !s.is_empty())
                {
                    best_pv.push(best_uci.to_string());
                }
                let best_max_plies = if is_error { 5 } else { 6 };
                let best_pv_tokens = game
                    .nodes
                    .get(pre_node)
                    .map(|n| format_compact_pv_tokens(&n.fen, &best_pv, best_max_plies))
                    .unwrap_or_default();
                let best_line_san = best_pv_tokens.join(" ");
                let detail = match g {
                    MoveGrade::Brilliant => "Sacrifice finding a strong tactical idea".into(),
                    MoveGrade::Great => "Only critical move keeping the advantage".into(),
                    _ => {
                        if !best_san.is_empty() {
                            format!("{loss_label} · best was {best_san}")
                        } else {
                            loss_label.clone()
                        }
                    }
                };
                candidates.push(KeyMoment {
                    ply: idx + 1,
                    node: child,
                    pre_node,
                    move_label: game_phase::move_label(game, child),
                    side,
                    grade: g,
                    swing_score: win_drop + priority_bonus,
                    best_san,
                    loss_label,
                    refutation_pv,
                    refutation_pv_tokens,
                    refutation_line_san,
                    best_pv,
                    best_pv_tokens,
                    best_line_san,
                    detail,
                });
            }
        }

        out.points.push(EvalPoint {
            ply: idx + 1,
            node: child,
            clamped_pawns: after.clamped_pawns(),
            label: after.format_label(),
            grade,
            is_key_moment: false,
        });
    }

    candidates.sort_by(|a, b| {
        b.swing_score
            .total_cmp(&a.swing_score)
            .then(a.ply.cmp(&b.ply))
    });
    candidates.truncate(5);
    candidates.sort_by_key(|m| m.ply);
    for moment in &candidates {
        if let Some(pt) = out.points.get_mut(moment.ply) {
            pt.is_key_moment = true;
        }
    }
    out.key_moments = candidates;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chess_core::chess;
    use serde_json::json;

    #[test]
    fn eval_score_normalizes_and_formats_cleanly() {
        let eq = EvalScore {
            cp_white: Some(0),
            mate_white: None,
        };
        assert_eq!(eq.format_label(), "0.0");
        assert!((eq.white_share() - 0.5).abs() < 1e-6);

        let black_edge = EvalScore::from_turn_score(Some(150), None, "black");
        assert_eq!(black_edge.cp_white, Some(-150));
        assert_eq!(black_edge.format_label(), "−1.5");
        assert!(black_edge.white_share() < 0.35);

        let mate = EvalScore {
            cp_white: None,
            mate_white: Some(3),
        };
        assert_eq!(mate.format_label(), "+M3");
        assert_eq!(mate.white_share(), 0.98);
    }

    #[test]
    fn summarize_review_caps_key_moments_at_five_in_chronological_order() {
        let g = chess::parse_games(&b"1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 4. Ba4 Nf6 *"[..])
            .unwrap()
            .remove(0);
        let line = g.mainline();
        let moves: Vec<Json> = line
            .windows(2)
            .enumerate()
            .map(|(i, pair)| {
                let name = if i % 2 == 0 { "Blunder" } else { "Brilliant" };
                json!({
                    "node": pair[0],
                    "child": pair[1],
                    "side": if i % 2 == 0 { "white" } else { "black" },
                    "played": g.nodes[pair[1]].san,
                    "best": "d4",
                    "loss_cp": 250 + (i as i64) * 30,
                    "before": {"cp_white": 20, "mate_white": null},
                    "after": {"cp_white": -200, "mate_white": null},
                    "classification": {"name": name, "win_percent_loss": 20.0 + i as f64}
                })
            })
            .collect();
        let review = json!({
            "moves": moves,
            "summary": {
                "white": {"compared_moves": 4, "cp_loss_sum": 400},
                "black": {"compared_moves": 4, "cp_loss_sum": 120}
            }
        });
        let summary = summarize_review(&g, &review);
        assert_eq!(summary.points.len(), 9);
        assert_eq!(summary.key_moments.len(), 5);
        assert!(summary.key_moments.windows(2).all(|w| w[0].ply < w[1].ply));
        assert_eq!(summary.white_avg_cp_loss, Some(100.0));
        assert_eq!(summary.black_avg_cp_loss, Some(30.0));
        assert_eq!(summary.white_grades.blunder, 4);
        assert_eq!(summary.black_grades.brilliant, 4);
    }

    #[test]
    fn eval_score_handles_mate_zero_min_int_and_zero_sign() {
        let white_mated = EvalScore::from_turn_score(None, Some(0), "white");
        assert_eq!(white_mated.mate_white, Some(-1));
        let black_mated = EvalScore::from_turn_score(None, Some(0), "black");
        assert_eq!(black_mated.mate_white, Some(1));

        let min_mate = EvalScore {
            cp_white: None,
            mate_white: Some(i32::MIN),
        };
        assert!(min_mate.format_label().starts_with("−M"));

        let near_zero = EvalScore {
            cp_white: Some(-3),
            mate_white: None,
        };
        assert_eq!(near_zero.format_label(), "0.0");
    }

    #[test]
    fn summarize_review_ranks_mate_flip_above_small_mistake_and_skips_missing_child() {
        let g = chess::parse_games(&b"1. e4 e5 2. Nf3 Nc6 *"[..])
            .unwrap()
            .remove(0);
        let line = g.mainline();
        let review = json!({
            "moves": [
                {
                    "node": 0,
                    "side": "white",
                    "before": {"cp_white": 0, "mate_white": null},
                    "after": {"cp_white": 0, "mate_white": null},
                    "classification": {"name": "Best"}
                },
                {
                    "node": line[0],
                    "child": line[1],
                    "side": "white",
                    "played": "e4",
                    "best": "d4",
                    "loss_cp": 110,
                    "before": {"cp_white": 20, "mate_white": null},
                    "after": {"cp_white": -90, "mate_white": null},
                    "classification": {"name": "Mistake", "win_percent_loss": 11.0}
                },
                {
                    "node": line[1],
                    "child": line[2],
                    "side": "black",
                    "played": "e5",
                    "best": "c5",
                    "label": "Allowed forced mate",
                    "before": {"cp_white": 0, "mate_white": null},
                    "after": {"cp_white": null, "mate_white": 3},
                    "classification": {"name": "Blunder"}
                }
            ],
            "summary": {}
        });
        let summary = summarize_review(&g, &review);
        assert_eq!(summary.key_moments.len(), 2);
        assert!(summary.key_moments[1].swing_score > summary.key_moments[0].swing_score);
        // Entry missing `child` was skipped rather than inserted as node 0.
        assert!(!summary.grades_by_node.contains_key(&0));
    }

    #[test]
    fn format_compact_pv_handles_white_and_black_starts() {
        let g = chess::parse_games(&b"1. e4 e5 2. Nf3 Nc6 *"[..])
            .unwrap()
            .remove(0);
        let line = g.mainline();
        let white_pv = vec![
            "f1b5".to_string(),
            "a7a6".to_string(),
            "b5a4".to_string(),
            "g8f6".to_string(),
            "e1g1".to_string(),
        ];
        assert_eq!(
            format_compact_pv(&g.nodes[line[4]].fen, &white_pv, 6),
            "3. Bb5 a6 4. Ba4 Nf6 5. O\u{2011}O"
        );
        let black_pv = vec![
            "c7c5".to_string(),
            "g1f3".to_string(),
            "d7d6".to_string(),
            "d2d4".to_string(),
        ];
        assert_eq!(
            format_compact_pv(&g.nodes[line[1]].fen, &black_pv, 6),
            "1... c5 2. Nf3 d6 3. d4"
        );
    }
}
