//! Position-based phase boundaries, following scalachess Divider (MIT).
//! See licenses/scalachess.txt and research/game-phases.json for provenance.
use crate::{
    chess::{self, Game},
    personal_analysis::AssessedMove,
};
use serde_json::{Value, json};

pub const VERSION: u32 = 1;
pub const METHOD: &str = "Estimated phases use the Lichess/scalachess rules: middlegame when at most 10 queens, rooks, bishops and knights remain in total, either side has fewer than 4 of its pieces on its home rank, or the mixedness score exceeds 150. Endgame when at most 6 non-pawn, non-king pieces remain. The first transition is retained; castling or exchanging queens alone does not determine a phase. Opening evaluations use the position at the first transition, from the player's side. Approximately equal means −0.50 to +0.50 pawns; advantage means above +0.50. Missing evaluations and games ending before a transition are not counted.";

fn board(fen: &str) -> [char; 64] {
    let mut squares = [' '; 64];
    for (rank, row) in fen
        .split_whitespace()
        .next()
        .unwrap_or("")
        .split('/')
        .take(8)
        .enumerate()
    {
        let mut file = 0;
        for piece in row.chars() {
            if let Some(skip) = piece.to_digit(10) {
                file += skip as usize;
            } else {
                if file < 8 {
                    squares[(7 - rank) * 8 + file] = piece;
                }
                file += 1;
            }
        }
    }
    squares
}

// Port of the MIT-licensed scalachess 2×2-region mixedness weights.
fn weight(rank: i32, white: u32, black: u32) -> i32 {
    match (white, black) {
        (0, 1) => 1 + rank,
        (0, 2) if rank < 6 => 8 - rank,
        (0, 3 | 4) if rank < 7 => 10 - rank,
        (1, 0) => 9 - rank,
        (1, 1) => 5 + (4 - rank).abs(),
        (1, 2) => 11 - rank,
        (1, 3) => 12 - rank,
        (2, 0) if rank > 2 => rank,
        (2, 1) => 3 + rank,
        (2, 2) => 7,
        (3 | 4, 0) if rank > 1 => 2 + rank,
        (3, 1) => 4 + rank,
        _ => 0,
    }
}

fn phase_reason(fen: &str) -> Option<(&'static str, &'static str)> {
    let b = board(fen);
    let pieces = b.iter().filter(|c| "nNbBrRqQ".contains(**c)).count();
    if pieces <= 6 {
        return Some(("endgame", "Six or fewer major and minor pieces remain"));
    }
    if pieces <= 10 {
        return Some(("middlegame", "Ten or fewer major and minor pieces remain"));
    }
    if b[..8].iter().filter(|c| c.is_ascii_uppercase()).count() < 4
        || b[56..].iter().filter(|c| c.is_ascii_lowercase()).count() < 4
    {
        return Some((
            "middlegame",
            "Fewer than four home-rank pieces on at least one side",
        ));
    }
    let mut mixedness = 0;
    for rank in 0..7 {
        for file in 0..7 {
            let cells = [
                b[rank * 8 + file],
                b[rank * 8 + file + 1],
                b[(rank + 1) * 8 + file],
                b[(rank + 1) * 8 + file + 1],
            ];
            mixedness += weight(
                rank as i32 + 1,
                cells.iter().filter(|c| c.is_ascii_uppercase()).count() as u32,
                cells.iter().filter(|c| c.is_ascii_lowercase()).count() as u32,
            );
        }
    }
    (mixedness > 150).then_some(("middlegame", "The two armies are sufficiently intermingled"))
}

pub fn move_label(game: &Game, node: usize) -> String {
    let Some(parent) = game.nodes[node].parent else {
        return "Starting position".into();
    };
    let fields: Vec<_> = game.nodes[parent].fen.split_whitespace().collect();
    format!(
        "{}{} {}",
        fields[5],
        if fields[1] == "w" { "." } else { "..." },
        game.nodes[node].san
    )
}

pub fn divide(game: &Game, line: &[usize]) -> Value {
    let mut middle = None;
    let mut end = None;
    for (ply, &node) in line.iter().enumerate() {
        if let Some((phase, reason)) = phase_reason(&game.nodes[node].fen) {
            let point = json!({"ply":ply,"node":node,"label":move_label(game,node),"reason":reason,"phase":phase});
            if middle.is_none() && end.is_none() && phase == "middlegame" {
                middle = Some(point.clone());
            }
            if end.is_none() && phase == "endgame" {
                end = Some(point);
            }
        }
    }
    let exit = middle.as_ref().or(end.as_ref());
    json!({"version":VERSION,"method":METHOD,"plies":line.len().saturating_sub(1),"middle":middle,"end":end,"opening_end":exit})
}

/// Choose the selected branch, including its continuation, never a sibling line.
pub fn selected_line(game: &Game, node: usize) -> Result<Vec<usize>, String> {
    let mut path = vec![];
    let mut current = Some(node);
    while let Some(id) = current {
        if path.contains(&id) {
            return Err("Invalid game branch".into());
        }
        let n = game.nodes.get(id).ok_or("Unknown game position")?;
        path.push(id);
        current = n.parent;
    }
    path.reverse();
    if path.first() != Some(&0) {
        return Err("The line has no starting position".into());
    }
    while let Some(&child) = game.nodes[*path.last().unwrap()].children.first() {
        if path.contains(&child)
            || game
                .nodes
                .get(child)
                .is_none_or(|n| n.parent != path.last().copied())
        {
            return Err("Invalid game continuation".into());
        }
        path.push(child);
    }
    Ok(path)
}

pub fn opening_line(game: &Game, selected: usize) -> Result<Value, String> {
    let line = selected_line(game, selected)?;
    if line.len() < 2 {
        return Err("Play or open an opening line before saving a chapter".into());
    }
    let phases = divide(game, &line);
    let endpoint = phases["opening_end"]["node"]
        .as_u64()
        .filter(|id| *id != 0)
        .map(|id| id as usize);
    // A short opening or a custom-position study can still be saved manually.
    let fallback = line[line.len().saturating_sub(1).min(30)];
    Ok(
        json!({"line":line,"suggested_node":endpoint.unwrap_or(fallback),"phases":phases,
        "reason":if endpoint.is_some(){phases["opening_end"]["reason"].as_str().unwrap_or("")}else{"No opening transition found in this line. Choose the last move to keep; the default is limited to 15 moves."}}),
    )
}

pub fn extract_line(game: &Game, endpoint: usize) -> Result<Game, String> {
    if endpoint == 0 {
        return Err("Choose at least one move for this chapter".into());
    }
    let path = selected_line(game, endpoint)?;
    let stop = path
        .iter()
        .position(|&n| n == endpoint)
        .ok_or("Unknown endpoint")?;
    let mut saved = Game::new(&game.nodes[0].fen)?;
    saved.headers = game.headers.clone();
    saved.headers.insert("Result".into(), "*".into());
    for key in ["Termination", "PlyCount", "FEN", "SetUp"] {
        saved.headers.remove(key);
    }
    if !game.nodes[endpoint].mainline {
        for key in ["Opening", "Variation", "SubVariation", "ECO", "ECOUrl"] {
            saved.headers.remove(key);
        }
    }
    saved.nodes[0].comment = game.nodes[0].comment.clone();
    for &id in &path[1..=stop] {
        let child = saved.add_move(saved.nodes.len() - 1, &game.nodes[id].uci)?;
        saved.nodes[child].comment = game.nodes[id].comment.clone();
        saved.nodes[child].starting_comment = game.nodes[id].starting_comment.clone();
        saved.nodes[child].nags = game.nodes[id].nags.clone();
    }
    Ok(saved)
}

pub fn opening_evaluation(game: &Game, moves: &[AssessedMove]) -> Value {
    let phases = divide(game, &game.mainline());
    let mut exit = phases["opening_end"].clone();
    let Some(node) = exit["node"].as_u64().map(|n| n as usize).filter(|&n| n > 0) else {
        return Value::Null;
    };
    // A custom starting position has no observed opening, and a terminal score
    // is the game result rather than evidence of a successful opening exit.
    if game.nodes[0].fen != chess::START_FEN
        || chess::board_state(&game.nodes[node].fen)
            .is_ok_and(|b| b.legal_moves.is_empty() || b.insufficient_material)
    {
        return Value::Null;
    }
    let Some(e) = moves.iter().find(|m| m.child == node).map(|m| &m.after) else {
        return Value::Null;
    };
    if e.cp_white.is_none() && e.mate_white.is_none() {
        return Value::Null;
    }
    exit["cp_white"] = json!(e.cp_white);
    exit["mate_white"] = json!(e.mate_white);
    exit["depth"] = json!(e.depth);
    exit
}

pub fn for_side(exit: &Value, side: &str) -> Value {
    if exit.is_null() || !["white", "black"].contains(&side) {
        return Value::Null;
    }
    let sign = if side == "white" { 1 } else { -1 };
    let cp = exit["cp_white"].as_i64().map(|n| n * sign);
    let mate = exit["mate_white"].as_i64().map(|n| n * sign);
    let status = if let Some(m) = mate {
        if m > 0 { "advantage" } else { "disadvantage" }
    } else if let Some(n) = cp {
        if n > 50 {
            "advantage"
        } else if n < -50 {
            "disadvantage"
        } else {
            "equal"
        }
    } else {
        return Value::Null;
    };
    let mut value = exit.clone();
    value["cp"] = json!(cp);
    value["mate"] = json!(mate);
    value["status"] = json!(status);
    value["side"] = json!(side);
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::personal_analysis::{Evaluation, assess};
    fn game(pgn: &str) -> Game {
        chess::parse_games(pgn.as_bytes()).unwrap().remove(0)
    }
    #[test]
    fn castling_and_queen_exchange_alone_do_not_force_a_transition() {
        let castled = game("1. e4 e5 2. Nf3 Nc6 3. Bc4 Bc5 4. O-O Nf6 *");
        assert!(divide(&castled, &castled.mainline())["opening_end"].is_null());
        let queenless = game("1. e4 d6 2. d4 e5 3. dxe5 dxe5 4. Qxd8+ Kxd8 *");
        assert!(divide(&queenless, &queenless.mainline())["opening_end"].is_null());
        let berlin = game(
            "1. e4 e5 2. Nf3 Nc6 3. Bb5 Nf6 4. O-O Nxe4 5. d4 Nd6 6. Bxc6 dxc6 7. dxe5 Nf5 8. Qxd8+ Kxd8 *",
        );
        let phases = divide(&berlin, &berlin.mainline());
        assert!(phases["middle"].is_object());
        assert!(phases["end"].is_null());
    }
    #[test]
    fn development_and_material_define_phases_without_move_number_cutoffs() {
        assert_eq!(phase_reason(chess::START_FEN), None);
        assert_eq!(
            phase_reason("r2q1rk1/ppp2ppp/2npbn2/2b1p3/2B1P3/2NPBN2/PPPQ1PPP/R4RK1 b - - 7 8")
                .unwrap()
                .0,
            "middlegame"
        );
        assert_eq!(
            phase_reason("r4rk1/ppp2ppp/8/8/8/8/PPP2PPP/R4RK1 w - - 0 25")
                .unwrap()
                .0,
            "endgame"
        );
        // Advanced opposing armies can meet the mixedness rule with all 14 pieces.
        assert_eq!(
            phase_reason("rnbqkbnr/8/1PpPp3/1pPpP3/1PpPp3/1pPpP3/8/RNBQKBNR w KQkq - 0 9")
                .unwrap()
                .0,
            "middlegame"
        );
    }
    #[test]
    fn chapter_extraction_keeps_only_the_selected_path_and_clears_result() {
        let source = game(
            "[Result \"1-0\"]\n[Opening \"Main line\"]\n[Termination \"resigned\"]\n\n1. e4 {idea} e5 (1... c5 2. Nf3 {Sicilian} d6) 2. Nf3 Nc6 3. Bb5 1-0",
        );
        let endpoint = source
            .nodes
            .iter()
            .position(|n| n.comment == "Sicilian")
            .unwrap();
        let saved = extract_line(&source, endpoint).unwrap();
        assert_eq!(saved.nodes.len(), 4);
        assert_eq!(saved.nodes[2].san, "c5");
        assert_eq!(saved.nodes[3].comment, "Sicilian");
        assert_eq!(saved.headers["Result"], "*");
        assert!(!saved.headers.contains_key("Opening"));
        assert!(!saved.headers.contains_key("Termination"));
        assert_eq!(source.headers["Result"], "1-0");
        let reloaded = game(&saved.to_pgn());
        assert_eq!(reloaded.nodes.len(), 4);
        assert_eq!(reloaded.nodes[3].fen, source.nodes[endpoint].fen);
        assert!(extract_line(&source, 0).is_err());
        assert!(extract_line(&source, usize::MAX).is_err());
    }
    #[test]
    fn short_lines_and_custom_starts_are_not_successful_opening_exits() {
        let short = game("1. e4 e5 2. Nf3 *");
        assert_eq!(opening_line(&short, 0).unwrap()["suggested_node"], 3);
        assert!(opening_evaluation(&short, &[]).is_null());
        let custom = game("[SetUp \"1\"]\n[FEN \"8/7k/8/8/8/8/2R5/7K w - - 0 31\"]\n\n31. Rc3 *");
        assert!(opening_evaluation(&custom, &[]).is_null());
        assert!(extract_line(&custom, 1).unwrap().to_pgn().contains("[FEN"));
    }
    #[test]
    fn exit_uses_absolute_evaluation_at_boundary_from_either_player_side() {
        let g = game(
            "1. e4 e5 2. Nf3 Nc6 3. Bb5 Nf6 4. O-O Nxe4 5. d4 Nd6 6. Bxc6 dxc6 7. dxe5 Nf5 8. Qxd8+ Kxd8 9. Nc3 Be6 *",
        );
        let node = divide(&g, &g.mainline())["opening_end"]["node"]
            .as_u64()
            .unwrap() as usize;
        let e = Evaluation {
            cp_white: Some(-75),
            mate_white: None,
            depth: 15,
            best: String::new(),
        };
        let moves = vec![assess(node - 1, node, "black", "", "", "", e.clone(), e)];
        let exit = opening_evaluation(&g, &moves);
        assert_eq!(exit["node"], node);
        assert_eq!(for_side(&exit, "black")["status"], "advantage");
        assert_eq!(for_side(&exit, "white")["status"], "disadvantage");
        for cp in [-50, 0, 50] {
            assert_eq!(
                for_side(&json!({"cp_white":cp}), "black")["status"],
                "equal"
            );
        }
        assert_eq!(
            for_side(&json!({"mate_white":-3}), "black")["status"],
            "advantage"
        );
        assert!(for_side(&json!({}), "white").is_null());
    }
}
