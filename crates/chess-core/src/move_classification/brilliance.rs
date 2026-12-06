//! Adapted from Siderite's BrilliantMoveAnalyzer, commit e14ad29 (MIT).
//! See licenses/lichess-tools.txt and research/move-classification.md.
//! This is material-only capture search, not a replacement for engine evaluation.
use super::win_percent;
use crate::{
    chess::{self, Game},
    personal_analysis::{AssessedMove, Evaluation},
};
use pgn_reader::shakmaty::{
    Chess, Color, Move, Position, Role, Square, san::SanPlus, uci::UciMove,
};
use serde_json::{Value, json};

fn value(role: Role) -> i32 {
    chess::piece_value(role)
}
fn attacker(role: Role) -> f64 {
    if role == Role::King {
        2.5
    } else {
        value(role) as f64
    }
}
fn balance(pos: &Chess, side: Color) -> i32 {
    pos.board()
        .iter()
        .map(|(_, p)| value(p.role) * if p.color == side { 1 } else { -1 })
        .sum()
}
fn ramp(n: f64, zero: f64, full: f64) -> f64 {
    ((n - zero) / (full - zero)).clamp(0.0, 1.0)
}
fn cp(e: &Evaluation, side: Color) -> f64 {
    let v = e
        .mate_white
        .map(|m| m.signum() * 1000)
        .unwrap_or_else(|| e.cp_white.unwrap_or(0).clamp(-1000, 1000));
    v as f64 * if side.is_white() { 1.0 } else { -1.0 }
}

fn captures(pos: &Chess) -> Vec<Move> {
    let mut moves = pos
        .legal_moves()
        .into_iter()
        .filter(|m| m.is_capture() && m.promotion().is_none_or(|r| r == Role::Queen))
        .collect::<Vec<_>>();
    moves.sort_by_key(|m| {
        (
            -(value(m.capture().unwrap()) + m.promotion().map(|r| value(r) - 1).unwrap_or(0)),
            value(m.role()),
        )
    });
    moves
}
fn qs(
    pos: &Chess,
    mut alpha: i32,
    beta: i32,
    depth: u8,
    budget: &mut usize,
    exhausted: &mut bool,
) -> i32 {
    let mut best = 0;
    if best >= beta || depth == 0 {
        return best;
    }
    if *budget == 0 {
        *exhausted = true;
        return best;
    }
    *budget -= 1;
    alpha = alpha.max(best);
    for m in captures(pos) {
        let gain = value(m.capture().unwrap()) + m.promotion().map(|r| value(r) - 1).unwrap_or(0);
        let mut child = pos.clone();
        child.play_unchecked(m);
        best = best.max(
            gain - qs(
                &child,
                gain - beta,
                gain - alpha,
                depth - 1,
                budget,
                exhausted,
            ),
        );
        if best >= beta {
            break;
        }
        alpha = alpha.max(best);
    }
    best
}
fn resolved(pos: &Chess, exhausted: &mut bool) -> i32 {
    qs(pos, -99, 99, 8, &mut 2000, exhausted)
}
fn attacked(pos: &Chess, sq: Square, by: Color) -> bool {
    !pos.board()
        .attacks_to(sq, by, pos.board().occupied())
        .is_empty()
}
fn threatened(pos: &Chess, side: Color) -> usize {
    pos.board()
        .iter()
        .filter(|(sq, p)| {
            if p.color != side || matches!(p.role, Role::Pawn | Role::King) {
                return false;
            }
            let attackers = pos.board().attacks_to(*sq, !side, pos.board().occupied());
            !attackers.is_empty()
                && (!attacked(pos, *sq, side)
                    || attackers
                        .into_iter()
                        .filter_map(|s| pos.board().piece_at(s))
                        .any(|p2| attacker(p2.role) < value(p.role) as f64))
        })
        .count()
}

struct Offer {
    square: Square,
    worth: i32,
    attacker: f64,
    net: i32,
    check: bool,
}
// Indices follow the article's sixteen principles.
const NAMES: [&str; 16] = [
    "bestMove",
    "notAlreadyWinning",
    "soundAfter",
    "sacrifice",
    "heavySacrifice",
    "compensation",
    "regainsMaterial",
    "lastingSacrifice",
    "surprise",
    "quietMove",
    "onlyMove",
    "independence",
    "matingAttack",
    "attackerValue",
    "checkOffer",
    "comeback",
];
struct Kind {
    key: &'static str,
    label: &'static str,
    threshold: f64,
    weights: [f64; 16],
    requires: Option<usize>,
}
// Ordered by specificity, so mating wins ties over quiet, positional, combination, sound.
const KINDS: [Kind; 5] = [
    Kind {
        key: "mating",
        label: "Mating sacrifice",
        threshold: 0.85,
        weights: [
            18., 0., 6., 22., 8., 0., 0., 0., 8., 0., 0., 0., 28., 5., 5., 0.,
        ],
        requires: None,
    },
    Kind {
        key: "quiet",
        label: "Quiet sacrifice",
        threshold: 0.87,
        weights: [
            16., 6., 14., 18., 0., 0., 0., 0., 6., 16., 12., 12., 0., 0., 0., 0.,
        ],
        requires: None,
    },
    Kind {
        key: "positional",
        label: "Positional sacrifice",
        threshold: 0.88,
        weights: [
            18., 13., 15., 18., 0., 5., 0., 18., 0., 0., 0., 13., 0., 0., 0., 0.,
        ],
        requires: Some(7),
    },
    Kind {
        key: "combination",
        label: "Sacrificial combination",
        threshold: 0.86,
        weights: [
            18., 5., 15., 18., 0., 3., 18., 0., 8., 0., 0., 15., 0., 0., 0., 0.,
        ],
        requires: Some(6),
    },
    Kind {
        key: "sacrifice",
        label: "Sound sacrifice",
        threshold: 0.88,
        weights: [
            20., 13., 15., 20., 3., 6., 0., 0., 6., 0., 0., 13., 0., 2., 1., 1.,
        ],
        requires: None,
    },
];

pub(super) fn analyze(
    game: &Game,
    m: &AssessedMove,
    reply: &[String],
    gap: Option<f64>,
    two_before: Option<&Evaluation>,
) -> Option<Value> {
    let node = game.nodes.get(m.node)?;
    let played = game.nodes.get(m.child)?;
    let pos = chess::position(&node.fen).ok()?;
    let movement = played.uci.parse::<UciMove>().ok()?.to_move(&pos).ok()?;
    // A known book move would be excluded too, but ECO alone does not prove it.
    if pos.legal_moves().len() <= 1 || movement.is_promotion() {
        return None;
    }
    let mut after = pos.clone();
    after.play_unchecked(movement);
    let side = pos.turn();
    let before_win = win_percent(&m.before, &m.side)?;
    let after_win = win_percent(&m.after, &m.side)?;
    let loss = if played.uci == m.before.best {
        0.0
    } else {
        (before_win - after_win).max(0.0)
    };
    if loss >= 6.0 || after_win <= 35.0 {
        return None;
    }
    let mut exhausted = false;
    let initial = balance(&pos, side);
    let settled = balance(&after, side) - resolved(&after, &mut exhausted);
    let sacrifice = (initial - settled) as f64;
    let gate = ramp(sacrifice, 1.0, 2.0);
    if gate == 0.0 || exhausted {
        return None;
    }

    let mut offers = vec![];
    for mv in captures(&after) {
        let worth = value(mv.capture()?);
        let mut next = after.clone();
        next.play_unchecked(mv);
        offers.push(Offer {
            square: mv.to(),
            worth,
            attacker: attacker(mv.role()),
            net: worth - resolved(&next, &mut exhausted),
            check: next.is_check(),
        });
    }
    let top = offers
        .iter()
        .filter(|o| o.net > 0)
        .map(|o| (o.net, o.worth))
        .max();
    let targets = offers
        .iter()
        .filter(|o| Some((o.net, o.worth)) == top)
        .map(|o| o.square)
        .collect::<Vec<_>>();
    let worth = top.map(|(_, v)| v as f64).unwrap_or(0.0);
    let cheapest = offers
        .iter()
        .filter(|o| targets.contains(&o.square))
        .map(|o| o.attacker)
        .fold(f64::INFINITY, f64::min);
    let check_offer = offers
        .iter()
        .any(|o| targets.contains(&o.square) && o.check);

    // Replay only a complete legal engine continuation; a truncated illegal line
    // is not evidence that material stays sacrificed or is won back.
    let mut end = after.clone();
    let mut san = vec![];
    let mut valid = !reply.is_empty();
    for uci in reply.iter().take(32) {
        let mv = uci
            .parse::<UciMove>()
            .ok()
            .and_then(|u| u.to_move(&end).ok());
        let Some(mv) = mv else {
            valid = false;
            break;
        };
        san.push(SanPlus::from_move(end.clone(), mv).to_string());
        end.play_unchecked(mv);
        if end.is_game_over() {
            break;
        }
    }
    let mate = m
        .after
        .mate_white
        .filter(|n| n.signum() == if side.is_white() { 1 } else { -1 });
    let recovery = if mate.is_some() || after.is_checkmate() {
        Some(1.0)
    } else if valid {
        if end.is_checkmate() {
            Some(if end.turn() != side { 1.0 } else { 0.0 })
        } else {
            let gain = if end.is_game_over() {
                0
            } else {
                resolved(&end, &mut exhausted)
            };
            let final_balance = balance(&end, side) + if end.turn() == side { gain } else { -gain };
            Some(((final_balance - settled) as f64 / sacrifice).clamp(0.0, 1.0))
        }
    } else {
        None
    };

    let mut greedy = i32::MIN;
    for mv in pos.legal_moves() {
        if mv.promotion().is_some_and(|r| r != Role::Queen) {
            continue;
        }
        let mut next = pos.clone();
        next.play_unchecked(mv);
        greedy = greedy.max(mv.capture().map(value).unwrap_or(0) - resolved(&next, &mut exhausted));
    }
    // Bound exhaustion abstains, instead of turning partial material search into praise.
    if exhausted {
        return None;
    }
    let retreat = movement.role() != Role::Pawn
        && movement.from().is_some_and(|from| {
            (i32::from(movement.to().rank()) - i32::from(from.rank()))
                * if side.is_white() { 1 } else { -1 }
                < 0
        });
    let regret = (greedy as f64 + sacrifice).max(0.0);
    let surprise = (regret / 4.0).min(1.0)
        * (0.8
            + if retreat { 0.1 } else { 0.0 }
            + if attacked(&after, movement.to(), !side) {
                0.1
            } else {
                0.0
            });
    let rescue = threatened(&pos, side) > threatened(&after, side);
    let undefended = movement.is_capture() && !attacked(&pos, movement.to(), !side);
    let quiet = if pos.is_check() || movement.is_capture() {
        0.0
    } else if after.is_check() {
        0.3
    } else {
        1.0
    };
    let independent = if rescue || undefended || pos.is_check() {
        0.0
    } else {
        1.0
    };
    let mate_in = if after.is_checkmate() {
        Some(1.0)
    } else {
        mate.map(|n| n.unsigned_abs() as f64 + 1.0)
    };
    let comeback = two_before
        .and_then(|e| win_percent(e, &m.side))
        .filter(|p| *p < 45.0)
        .map(|p| ((after_win - p) / 30.0).clamp(0.0, 1.0));
    let principles = [
        Some(ramp(loss, 6., 1.)),
        Some(ramp(before_win, 97., 80.)),
        Some(ramp(after_win, 35., 48.)),
        Some(gate),
        Some(gate * ((worth - 1.0) / 8.0).clamp(0.0, 1.0)),
        Some(
            gate * ((cp(&m.after, side) - cp(&m.before, side)) / 100.0 / sacrifice + 1.0)
                .clamp(0.0, 1.0),
        ),
        recovery.map(|r| gate * r),
        recovery.map(|r| gate * (1.0 - r)),
        Some(surprise),
        Some(quiet),
        gap.map(|g| {
            if played.uci == m.before.best {
                (g / 20.0).clamp(0.0, 1.0)
            } else {
                0.0
            }
        }),
        Some(independent),
        Some(mate_in.map(|n| ramp(n, 14., 6.)).unwrap_or(0.0)),
        Some(if worth > 0.0 {
            gate * (1.0 - cheapest / worth).clamp(0.0, 1.0)
        } else {
            0.0
        }),
        Some(if check_offer { gate } else { 0.0 }),
        comeback,
    ];
    let mut types = json!({});
    let mut best_fit: f64 = 0.0;
    let mut chosen = None;
    for kind in &KINDS {
        let applicable = kind.requires.is_none_or(|i| principles[i].is_some());
        let (sum, used) = kind
            .weights
            .iter()
            .zip(principles)
            .filter_map(|(w, v)| v.map(|v| (w * v, w)))
            .fold((0.0, 0.0), |(s, u), (v, w)| (s + v, u + w));
        let score = if used > 0.0 { sum / used } else { 0.0 };
        let baseline = [0, 1, 2, 9, 11]
            .iter()
            .map(|i| kind.weights[*i])
            .sum::<f64>()
            / kind.weights.iter().sum::<f64>();
        let fit = if !applicable {
            0.0
        } else if score < kind.threshold {
            70.0 * ((score - baseline) / (kind.threshold - baseline)).clamp(0.0, 1.0)
        } else {
            70.0 + 30.0 * (score - kind.threshold) / (1.0 - kind.threshold)
        };
        let inside = applicable && score >= kind.threshold;
        if inside && chosen.is_none() {
            chosen = Some(kind);
        }
        best_fit = best_fit.max(fit);
        types[kind.key] = json!({"score":score,"threshold":kind.threshold,"applicable":applicable,"is_brilliant":inside});
    }
    let values = NAMES
        .into_iter()
        .zip(principles)
        .map(|(name, v)| (name.to_string(), json!(v)))
        .collect::<serde_json::Map<_, _>>();
    Some(
        json!({"score":(best_fit*10.0).round()/10.0,"threshold":70,"is_brilliant":chosen.is_some(),"type":chosen.map(|k|k.key),"label":chosen.map(|k|k.label),"principles":values,"types":types,"material_conceded":sacrifice,"line":san}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{move_classification::classify, personal_analysis::assess};
    fn evaluation(cp: i32, best: &str) -> Evaluation {
        Evaluation {
            cp_white: Some(cp),
            mate_white: None,
            best: best.into(),
            depth: 20,
        }
    }
    #[test]
    fn mating_sacrifice_counts_even_when_the_engine_already_sees_mate() {
        let mut game = Game::new("5r1k/6pp/4Q2N/8/8/8/8/K7 w - - 0 1").unwrap();
        let child = game.add_move(0, "e6g8").unwrap();
        let mut before = evaluation(0, "e6g8");
        before.cp_white = None;
        before.mate_white = Some(2);
        let mut after = before.clone();
        after.best = "f8g8".into();
        after.mate_white = Some(1);
        let m = assess(0, child, "white", "e6g8", "Qg8+", "Qg8+", before, after);
        let grade = classify(&game, &m, &["f8g8".into(), "h6f7".into()]);
        assert_eq!(grade["name"], "Brilliant");
        assert_eq!(grade["brilliance"]["type"], "mating");
        assert_eq!(grade["sacrifice"]["material_conceded"], 7.0);
    }
    #[test]
    fn fischer_quiet_queen_offer_is_found_when_best_defence_declines_it() {
        let mut game =
            Game::new("r3r1k1/pp3pbp/1qp3p1/2B5/2BP2b1/Q1n2N2/P4PPP/3R1K1R b - - 3 17").unwrap();
        let child = game.add_move(0, "g4e6").unwrap();
        let m = assess(
            0,
            child,
            "black",
            "g4e6",
            "Be6",
            "Be6",
            evaluation(-304, "g4e6"),
            evaluation(-303, ""),
        );
        let proof = analyze(
            &game,
            &m,
            &["a3c3", "b6c5", "d4c5", "g7c3", "c4e6"].map(str::to_owned),
            Some(32.0),
            None,
        )
        .unwrap();
        assert_eq!(proof["is_brilliant"], true);
        assert_eq!(proof["type"], "quiet");
    }
    #[test]
    fn equal_exchanges_pawn_gambits_and_unsound_offers_are_not_brilliant() {
        for (pgn, uci) in [
            ("1. e4 d5 *", "e4d5"),
            ("1. d4 d5 *", "c2c4"),
            ("1. e4 e5 2. Nf3 Nc6 *", "f1a6"),
        ] {
            let mut g = chess::parse_games(pgn.as_bytes()).unwrap().remove(0);
            let node = *g.mainline().last().unwrap();
            let child = g.add_move(node, uci).unwrap();
            let m = assess(
                node,
                child,
                "white",
                uci,
                "",
                "",
                evaluation(0, uci),
                evaluation(if uci == "f1a6" { -400 } else { 0 }, ""),
            );
            assert_ne!(classify(&g, &m, &[])["name"], "Brilliant");
        }
    }
    #[test]
    fn brilliance_is_colour_symmetric() {
        use pgn_reader::shakmaty::{EnPassantMode, fen::Fen};
        let text = "r3r1k1/pp3pbp/1qp3p1/2B5/2BP2b1/Q1n2N2/P4PPP/3R1K1R b - - 3 17";
        let mut setup = chess::position(text)
            .unwrap()
            .to_setup(EnPassantMode::Legal);
        setup.mirror();
        let mirrored = Fen::try_from_setup(setup).unwrap().to_string();
        let mut results = vec![];
        for (fen, uci, side, sign) in [
            (text, "g4e6", "black", 1),
            (mirrored.as_str(), "g5e3", "white", -1),
        ] {
            let mut g = Game::new(fen).unwrap();
            let child = g.add_move(0, uci).unwrap();
            let m = assess(
                0,
                child,
                side,
                uci,
                "",
                "",
                evaluation(-304 * sign, uci),
                evaluation(-303 * sign, ""),
            );
            results.push(analyze(&g, &m, &[], Some(32.0), None).unwrap());
        }
        assert_eq!(results[0]["is_brilliant"], true);
        assert_eq!(results[0]["type"], results[1]["type"]);
        for name in NAMES {
            match (
                results[0]["principles"][name].as_f64(),
                results[1]["principles"][name].as_f64(),
            ) {
                (Some(a), Some(b)) => assert!((a - b).abs() < 1e-10, "{name}: {a} != {b}"),
                (None, None) => (),
                _ => panic!("Missing {name}"),
            }
        }
    }
    #[test]
    fn promotions_forced_moves_and_en_passant_do_not_invent_sacrifices() {
        for (fen, uci, side) in [
            ("7k/P7/8/8/8/8/8/K7 w - - 0 1", "a7a8q", "white"),
            ("7k/5K2/8/8/8/8/8/6R1 b - - 0 1", "h8h7", "black"),
            ("7k/8/8/3pP3/8/8/8/K7 w - d6 0 1", "e5d6", "white"),
        ] {
            let mut g = Game::new(fen).unwrap();
            let child = g.add_move(0, uci).unwrap();
            let m = assess(
                0,
                child,
                side,
                uci,
                "",
                "",
                evaluation(0, uci),
                evaluation(0, ""),
            );
            assert!(analyze(&g, &m, &[], Some(25.0), None).is_none());
        }
    }
}
