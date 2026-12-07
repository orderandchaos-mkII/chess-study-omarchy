//! Variation-aware two-column mainline move list layout builder.

use crate::eval::MoveGrade;
use chess_core::chess::Game;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveToken {
    pub node_id: usize,
    pub move_number: u32,
    pub is_black: bool,
    pub san: String,
    pub nags: String,
    pub grade: Option<MoveGrade>,
    pub has_comment: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MoveRow {
    MainlinePair {
        number: u32,
        white: Option<MoveToken>,
        black: Option<MoveToken>,
    },
    VariationLine {
        depth: usize,
        tokens: Vec<MoveToken>,
    },
}

pub fn format_nags(nags: &[u8]) -> String {
    let mut out = String::new();
    for &nag in nags {
        let glyph = match nag {
            1 => "!",
            2 => "?",
            3 => "!!",
            4 => "??",
            5 => "!?",
            6 => "?!",
            10 => "=",
            13 => "∞",
            14 => "⩲",
            15 => "⩱",
            16 => "±",
            17 => "∓",
            18 => "+−",
            19 => "−+",
            _ => continue,
        };
        out.push_str(glyph);
    }
    out
}

fn turn_and_number(fen: &str) -> (bool, u32) {
    let mut fields = fen.split_whitespace();
    let _board = fields.next();
    let is_black = fields.next() == Some("b");
    let _castling = fields.next();
    let _ep = fields.next();
    let _half = fields.next();
    let full = fields
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(1)
        .max(1);
    (is_black, full)
}

fn make_token(game: &Game, node_id: usize, grades: &HashMap<usize, MoveGrade>) -> MoveToken {
    let node = &game.nodes[node_id];
    let parent_fen = node
        .parent
        .and_then(|p| game.nodes.get(p))
        .map(|p| p.fen.as_str())
        .unwrap_or(&node.fen);
    let (is_black, move_number) = turn_and_number(parent_fen);
    MoveToken {
        node_id,
        move_number,
        is_black,
        san: node.san.clone(),
        nags: format_nags(&node.nags),
        grade: grades.get(&node_id).copied(),
        has_comment: !node.comment.trim().is_empty(),
    }
}

fn collect_variation(
    game: &Game,
    start: usize,
    depth: usize,
    grades: &HashMap<usize, MoveGrade>,
    visited: &mut [bool],
    out: &mut Vec<MoveRow>,
) {
    if depth > 6 || start >= game.nodes.len() || visited[start] {
        return;
    }
    let mut tokens = Vec::new();
    let mut nested = Vec::new();
    let mut cur = start;
    while cur < game.nodes.len() && !visited[cur] {
        visited[cur] = true;
        tokens.push(make_token(game, cur, grades));
        let children = &game.nodes[cur].children;
        for &alt in children.iter().skip(1) {
            nested.push(alt);
        }
        match children.first().copied() {
            Some(next) => cur = next,
            None => break,
        }
    }
    if !tokens.is_empty() {
        out.push(MoveRow::VariationLine { depth, tokens });
    }
    for alt in nested {
        collect_variation(game, alt, depth + 1, grades, visited, out);
    }
}

/// Builds a compact two-column mainline move list with indented side variations.
pub fn build_move_rows(game: &Game, grades: &HashMap<usize, MoveGrade>) -> Vec<MoveRow> {
    if game.nodes.is_empty() {
        return Vec::new();
    }
    let mut visited = vec![false; game.nodes.len()];
    visited[0] = true;
    let mut rows = Vec::new();
    let mut parent = 0usize;

    while let Some(&first_child) = game.nodes[parent].children.first() {
        if first_child >= game.nodes.len() || visited[first_child] {
            break;
        }
        visited[first_child] = true;
        let first_tok = make_token(game, first_child, grades);
        let first_alts: Vec<usize> = game.nodes[parent]
            .children
            .iter()
            .skip(1)
            .copied()
            .collect();

        if first_tok.is_black {
            rows.push(MoveRow::MainlinePair {
                number: first_tok.move_number,
                white: None,
                black: Some(first_tok),
            });
            for alt in first_alts {
                collect_variation(game, alt, 1, grades, &mut visited, &mut rows);
            }
            parent = first_child;
            continue;
        }

        let number = first_tok.move_number;
        if !first_alts.is_empty() {
            // Break the pair so variations on White's move sit directly below it.
            rows.push(MoveRow::MainlinePair {
                number,
                white: Some(first_tok),
                black: None,
            });
            for alt in first_alts {
                collect_variation(game, alt, 1, grades, &mut visited, &mut rows);
            }
            parent = first_child;
            continue;
        }

        if let Some(&black_child) = game.nodes[first_child].children.first()
            && black_child < game.nodes.len()
            && !visited[black_child]
        {
            visited[black_child] = true;
            let black_tok = make_token(game, black_child, grades);
            let black_alts: Vec<usize> = game.nodes[first_child]
                .children
                .iter()
                .skip(1)
                .copied()
                .collect();
            rows.push(MoveRow::MainlinePair {
                number,
                white: Some(first_tok),
                black: Some(black_tok),
            });
            for alt in black_alts {
                collect_variation(game, alt, 1, grades, &mut visited, &mut rows);
            }
            parent = black_child;
        } else {
            rows.push(MoveRow::MainlinePair {
                number,
                white: Some(first_tok),
                black: None,
            });
            break;
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use chess_core::chess;

    #[test]
    fn builds_pairs_and_indented_variations_cleanly() {
        let g = chess::parse_games(&b"1. e4! e5 (1... c5 2. Nf3) 2. Nf3 Nc6 *"[..])
            .unwrap()
            .remove(0);
        let rows = build_move_rows(&g, &HashMap::new());
        assert_eq!(rows.len(), 3);
        match &rows[0] {
            MoveRow::MainlinePair {
                number,
                white,
                black,
            } => {
                assert_eq!(*number, 1);
                assert_eq!(white.as_ref().unwrap().san, "e4");
                assert_eq!(white.as_ref().unwrap().nags, "!");
                assert_eq!(black.as_ref().unwrap().san, "e5");
            }
            other => panic!("unexpected row 0: {other:?}"),
        }
        match &rows[1] {
            MoveRow::VariationLine { depth, tokens } => {
                assert_eq!(*depth, 1);
                assert_eq!(tokens[0].san, "c5");
                assert!(tokens[0].is_black);
                assert_eq!(tokens[1].san, "Nf3");
            }
            other => panic!("unexpected row 1: {other:?}"),
        }
    }

    #[test]
    fn handles_black_to_move_custom_fen_start() {
        let pgn = "[SetUp \"1\"]\n[FEN \"rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 12\"]\n\n12... c5 13. Nf3 *\n";
        let g = chess::parse_games(pgn.as_bytes()).unwrap().remove(0);
        let rows = build_move_rows(&g, &HashMap::new());
        assert_eq!(rows.len(), 2);
        assert!(matches!(
            &rows[0],
            MoveRow::MainlinePair {
                number: 12,
                white: None,
                black: Some(_)
            }
        ));
    }
}
