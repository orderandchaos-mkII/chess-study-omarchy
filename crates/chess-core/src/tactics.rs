//! Conservative motifs in an engine continuation, not an exhaustive tactics oracle.
use crate::chess;
use pgn_reader::shakmaty::{Chess, Color, Position, Role, Square, uci::UciMove};
use serde_json::{Value, json};

fn value(role: Role) -> i32 {
    if role == Role::King {
        100
    } else {
        chess::piece_value(role)
    }
}
fn material(p: &Chess, side: Color) -> i32 {
    p.board()
        .occupied()
        .into_iter()
        .filter_map(|sq| p.board().piece_at(sq))
        .filter(|piece| piece.role != Role::King)
        .map(|piece| value(piece.role) * if piece.color == side { 1 } else { -1 })
        .sum()
}
pub fn mate_in_one(fen: &str) -> Vec<String> {
    let Ok(p) = chess::position(fen) else {
        return vec![];
    };
    p.legal_moves()
        .iter()
        .filter_map(|&m| {
            let mut next = p.clone();
            next.play_unchecked(m);
            next.is_checkmate()
                .then(|| UciMove::from_standard(m).to_string())
        })
        .collect()
}
fn rays(p: &Chess, side: Color) -> Vec<(Square, Square, Square)> {
    let mut out = vec![];
    for from in p.board().by_color(side) {
        let role = p.board().piece_at(from).unwrap().role;
        if ![Role::Bishop, Role::Rook, Role::Queen].contains(&role) {
            continue;
        }
        for (df, dr) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (-1, 1),
            (1, -1),
            (-1, -1),
        ] {
            if role == Role::Bishop && (df == 0 || dr == 0)
                || role == Role::Rook && df != 0 && dr != 0
            {
                continue;
            }
            let (mut f, mut r) = (from.file().to_u32() as i32, from.rank().to_u32() as i32);
            let mut front = None;
            loop {
                f += df;
                r += dr;
                if !(0..8).contains(&f) || !(0..8).contains(&r) {
                    break;
                }
                let sq = Square::new((r * 8 + f) as u32);
                if let Some(piece) = p.board().piece_at(sq) {
                    if piece.color == side {
                        break;
                    }
                    if let Some(first) = front {
                        out.push((from, first, sq));
                        break;
                    }
                    front = Some(sq);
                }
            }
        }
    }
    out
}

/// Detect only motifs supported by a legal PV that retains a material gain after
/// an opponent reply and the following move, or ends with checkmate. Tags are
/// conservative descriptions of that line; they do not prove uniqueness.
pub fn line(fen: &str, pv: &[String]) -> Option<Value> {
    let initial = chess::position(fen).ok()?;
    let side = initial.turn();
    let mut p = initial.clone();
    let mut states = vec![p.clone()];
    let mut moves = vec![];
    let mut san = vec![];
    let mut captured = vec![];
    for uci in pv.iter().take(7) {
        let m = uci.parse::<UciMove>().ok()?.to_move(&p).ok()?;
        if !p.is_legal(m) {
            return None;
        }
        san.push(pgn_reader::shakmaty::san::SanPlus::from_move(p.clone(), m).to_string());
        if p.turn() == side && m.capture().is_some() {
            captured.push(m.to());
        }
        moves.push(m);
        p.play_unchecked(m);
        states.push(p.clone());
        if p.is_checkmate() {
            break;
        }
    }
    let first = *moves.first()?;
    let after = states.get(1)?;
    let start = material(&initial, side);
    let gain = states
        .iter()
        .skip(1)
        .collect::<Vec<_>>()
        .windows(3)
        .filter(|w| w[0].turn() != side)
        .map(|w| w.iter().map(|b| material(b, side) - start).min().unwrap())
        .max()
        .unwrap_or(0);
    let mate = p.is_checkmate() && p.turn() != side;
    if gain < 1 && !mate {
        return None;
    }
    let mut tags = vec![];
    if first.capture().is_some()
        && initial
            .board()
            .piece_at(first.to())
            .is_some_and(|target| target.role != Role::Pawn)
        && initial
            .board()
            .attacks_to(first.to(), !side, initial.board().occupied())
            .is_empty()
    {
        tags.push("hanging_piece");
    }
    let targets = after.board().attacks_from(first.to()) & after.board().by_color(!side);
    let attacker_role = first.promotion().unwrap_or_else(|| first.role());
    let valuable = targets
        .into_iter()
        .filter(|&sq| {
            after.board().piece_at(sq).is_some_and(|piece| {
                piece.role != Role::Pawn
                    && (value(piece.role) > value(attacker_role)
                        || after
                            .board()
                            .attacks_to(sq, !side, after.board().occupied())
                            .is_empty())
            })
        })
        .collect::<Vec<_>>();
    if valuable.len() >= 2 && valuable.iter().any(|sq| captured.contains(sq)) {
        tags.push("fork");
    }
    for position in [&initial, after] {
        for (_, front, rear) in rays(position, side) {
            let a = position.board().piece_at(front).unwrap().role;
            let b = position.board().piece_at(rear).unwrap().role;
            if value(b) > value(a) && captured.contains(&front) {
                tags.push("pin");
            }
            if value(a) > value(b) && captured.contains(&rear) {
                tags.push("skewer");
            }
        }
    }
    for sq in after.board().by_color(side) {
        if Some(sq) == first.from() || sq == first.to() {
            continue;
        }
        if !after
            .board()
            .piece_at(sq)
            .is_some_and(|p| [Role::Bishop, Role::Rook, Role::Queen].contains(&p.role))
        {
            continue;
        }
        if initial.board().piece_at(sq) != after.board().piece_at(sq) {
            continue;
        }
        let newly_attacked = (after.board().attacks_from(sq) & after.board().by_color(!side))
            & !initial.board().attacks_from(sq);
        if newly_attacked
            .into_iter()
            .any(|target| captured.contains(&target))
        {
            tags.push("discovered_attack");
        }
    }
    tags.sort_unstable();
    tags.dedup();
    if tags.is_empty() {
        return None;
    }
    Some(json!({"tags":tags,"line":san,"material_gain":gain,"ends_in_mate":mate}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pv(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }
    #[test]
    fn detects_exact_mates_in_either_colour_and_rejects_stalemate() {
        let white = "7k/5Q2/6K1/8/8/8/8/8 w - - 0 1";
        assert!(mate_in_one(white).contains(&"f7g7".into()));
        assert!(!mate_in_one(white).contains(&"f7e6".into()));
        assert!(!mate_in_one("8/8/8/8/8/6k1/5q2/7K b - - 0 1").is_empty());
        assert!(mate_in_one(chess::START_FEN).is_empty());
    }
    #[test]
    fn hanging_piece_requires_a_sustained_gain_and_legal_continuation() {
        let fen = "6k1/8/8/8/3q4/8/8/3R2K1 w - - 0 1";
        let result = line(fen, &pv("d1d4 g8f7 g1f2")).unwrap();
        assert!(
            result["tags"]
                .as_array()
                .unwrap()
                .contains(&json!("hanging_piece"))
        );
        assert_eq!(result["material_gain"], 9);
        assert!(line(fen, &pv("d1d4")).is_none());
        assert!(line(fen, &pv("d1a8")).is_none());
        assert!(line(chess::START_FEN, &pv("e2e4 e7e5 g1f3")).is_none());
    }
    #[test]
    fn a_rook_exchange_is_not_a_hanging_piece_win() {
        assert!(line("3r2k1/3q4/8/8/8/8/8/3Q2K1 w - - 0 1", &pv("d1d7 d8d7 g1f2")).is_none());
    }
    #[test]
    fn motifs_require_the_target_to_be_won_in_the_continuation() {
        for (fen, moves, tag) in [
            (
                "4k1r1/8/8/3N4/8/8/8/4K3 w - - 0 1",
                "d5f6 e8f7 f6g8 f7g8 e1f2",
                "fork",
            ),
            (
                "4r3/8/8/4k3/8/8/8/R5K1 w - - 0 1",
                "a1e1 e5f5 e1e8 f5f4 g1f2",
                "skewer",
            ),
            ("3k4/8/8/3q4/8/8/8/3R2K1 w - - 0 1", "d1d5 d8e7 d5d1", "pin"),
            (
                "8/5k2/8/5q2/8/3N4/8/1B4K1 w - - 0 1",
                "d3e5 f7g7 b1f5 g7f6 g1f2",
                "discovered_attack",
            ),
        ] {
            let evidence =
                line(fen, &pv(moves)).unwrap_or_else(|| panic!("Missing evidence for {tag}"));
            assert!(
                evidence["tags"].as_array().unwrap().contains(&json!(tag)),
                "{tag}: {evidence}"
            );
        }
        // A king/rook fork geometry without a captured target is not counted.
        assert!(line("4k1r1/8/8/3N4/8/8/8/4K3 w - - 0 1", &pv("d5f6 e8f7 e1f2")).is_none());
    }
}
