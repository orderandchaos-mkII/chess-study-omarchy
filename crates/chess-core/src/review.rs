//! Portable review PGNs are derived from saved answers and the latest transcripts.
use crate::chess::{self, Game};
use serde_json::Value;

pub fn annotated_game(review: &Value) -> Result<Game, String> {
    let mut game = chess::parse_games(
        review["pgn"]
            .as_str()
            .ok_or("Review has no PGN")?
            .as_bytes(),
    )?
    .into_iter()
    .next()
    .ok_or("Review game is empty")?;
    game.headers.insert(
        "StudySession".into(),
        review["id"].as_str().unwrap_or("").into(),
    );
    for entry in review["entries"]
        .as_array()
        .ok_or("Review has no answers")?
    {
        let node = entry["node"].as_u64().ok_or("Review position is missing")? as usize;
        let position = game
            .nodes
            .get(node)
            .ok_or("Review position is outside the game")?;
        let board = chess::board_state(&position.fen)?;
        let san = |key: &str| {
            let uci = entry[key].as_str().unwrap_or("");
            board
                .legal_moves
                .iter()
                .find(|m| m.uci == uci)
                .map(|m| m.san.as_str())
                .unwrap_or(uci)
                .to_string()
        };
        let verdict = match entry["verdict"].as_str() {
            Some("PlayedMove") => "Game move",
            Some("EngineBest") => "Engine best",
            Some("Incorrect") => "Incorrect",
            _ => {
                if entry["correct"].as_bool() == Some(true) {
                    "Correct"
                } else {
                    "Incorrect"
                }
            }
        };
        let mut note = format!(
            "Study: guessed {}; played {}. {verdict}.",
            san("guessed_move"),
            san("played_move")
        );
        if let Some(points) = entry["points"].as_f64() {
            note += &format!(" {points} points.");
        }
        if let Some(seconds) = entry["thinking_seconds"].as_u64() {
            note += &format!(" Thinking time: {seconds} seconds.");
        }
        if let Some(transcript) = entry
            .pointer("/audio/transcript")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            // Braces delimit PGN comments. Keep exact text in the saved review;
            // use readable brace variants in the portable comment.
            note += &format!(
                " Transcript: {}",
                transcript.replace('{', "⦃").replace('}', "⦄")
            );
        }
        let comment = &mut game.nodes[node].comment;
        if !comment.is_empty() {
            comment.push('\n');
        }
        comment.push_str(&note);
    }
    Ok(game)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_export_attaches_latest_transcript_to_the_position_and_preserves_the_game() {
        let source = "[Result \"*\"]\n\n1. e4 {original} e5 2. Nf3 *";
        let mut review = serde_json::json!({"id":"7","pgn":source,"entries":[{"node":1,"guessed_move":"c7c5","played_move":"e7e5","verdict":"Incorrect","points":0,"audio":{"transcript":"I considered {c5} before e5."}}]});
        let first = annotated_game(&review).unwrap();
        assert!(first.nodes[1].comment.starts_with("original"));
        assert!(first.nodes[1].comment.contains("guessed c5; played e5"));
        let roundtrip = chess::parse_games(first.to_pgn().as_bytes())
            .unwrap()
            .remove(0);
        assert_eq!(roundtrip.nodes.len(), 4);
        assert!(roundtrip.nodes[1].comment.contains("I considered ⦃c5⦄"));
        assert!(roundtrip.nodes[2].comment.is_empty());
        review["entries"][0]["audio"]["transcript"] = serde_json::json!("Updated transcript");
        assert!(
            annotated_game(&review)
                .unwrap()
                .to_pgn()
                .contains("Updated transcript")
        );
        assert!(!review["pgn"].as_str().unwrap().contains("Study:"));
    }
}
