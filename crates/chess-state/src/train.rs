//! Toolkit-independent state machine for the **Train** hub (`Ctrl+3`):
//! - **Gym** (Tactics & Blunder Avoidance, focus mode hiding eval bar until answered,
//!   unscored replays, and background tactics discovery)
//! - **Guess the Move** (persisted via SQLite `master_sessions`, inline voice notes,
//!   optional `whisper-cli` transcription, and Stockfish reveal)
//! - **History** (saved reviews with WAV playback & annotated PGN export)

use crate::{
    board::{BoardInteraction, Orientation, parse_uci_squares},
    games::format_unix_date,
};
use chess_core::{
    chess::{self, BoardState, Game, START_FEN},
    gym,
    store::{GameSummary, MasterSessionRecord},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

/// Sub-tabs inside the Train hub.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrainTab {
    #[default]
    Gym,
    GuessMove,
    History,
}

impl TrainTab {
    pub const ALL: [Self; 3] = [Self::Gym, Self::GuessMove, Self::History];

    pub fn id(self) -> &'static str {
        match self {
            Self::Gym => "gym",
            Self::GuessMove => "guess",
            Self::History => "history",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Gym => "Gym",
            Self::GuessMove => "Guess the Move",
            Self::History => "History",
        }
    }
}

/// Attached 16 kHz mono WAV voice note + optional `whisper-cli` transcript.
/// JSON layout matches `store::update_review_transcript` pointer `/audio/recording_id`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MasterAudioNote {
    pub recording_id: String,
    #[serde(default)]
    pub duration_secs: f64,
    #[serde(default)]
    pub transcript: Option<String>,
}

/// One completed move entry inside a Guess-the-Move session / saved review.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MasterEntry {
    pub ply: usize,
    pub node: usize,
    pub move_label: String,
    pub played_uci: String,
    pub played_san: String,
    pub master_uci: String,
    pub master_san: String,
    pub matched_master: bool,
    #[serde(default)]
    pub eval_note: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub audio: Option<MasterAudioNote>,
}

/// Phase state machine for an active persisted Guess-the-Move session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MasterPhase {
    Choosing,
    Explaining {
        guess_uci: String,
        guess_san: String,
    },
    Revealed,
    Complete,
}

/// In-memory projection of a SQLite-persisted `MasterSessionRecord`.
#[derive(Clone, Debug)]
pub struct ActiveMasterSession {
    pub id: String,
    pub game_id: i64,
    pub title: String,
    pub game: Game,
    pub mainline: Vec<usize>,
    pub side: String,
    pub start_ply: usize,
    pub seconds: u64,
    /// Index inside `mainline` of the position currently awaiting a move (or just revealed).
    pub cursor: usize,
    pub phase: MasterPhase,
    pub started_at: i64,
    pub entries: Vec<MasterEntry>,
    pub pending_audio: Option<MasterAudioNote>,
    pub pending_note: String,
    pub checking_eval: bool,
    pub seconds_left: u64,
    pub board_state: BoardState,
    pub interaction: BoardInteraction,
}

impl ActiveMasterSession {
    pub fn start_new(
        id: String,
        game_id: i64,
        game: Game,
        side: &str,
        start_move: u32,
        seconds: u64,
        now: i64,
    ) -> Result<Self, String> {
        let mainline = game.mainline();
        if mainline.len() < 2 {
            return Err("Selected game has no moves to guess.".into());
        }
        let clean_side = if side.eq_ignore_ascii_case("black") {
            "black"
        } else {
            "white"
        };
        let mut start_ply =
            (start_move.saturating_sub(1) as usize) * 2 + usize::from(clean_side == "black");
        if start_ply + 1 >= mainline.len() {
            start_ply = usize::from(clean_side == "black").min(mainline.len() - 2);
        }
        let cursor = advance_to_side_turn(&game, &mainline, start_ply, clean_side);
        let phase = if cursor + 1 >= mainline.len() {
            MasterPhase::Complete
        } else {
            MasterPhase::Choosing
        };
        let title = format_game_title(&game);
        let mut s = Self {
            id,
            game_id,
            title,
            game,
            mainline,
            side: clean_side.to_string(),
            start_ply,
            seconds: seconds.max(15),
            cursor,
            phase,
            started_at: now,
            entries: Vec::new(),
            pending_audio: None,
            pending_note: String::new(),
            checking_eval: false,
            seconds_left: seconds.max(15),
            board_state: chess::board_state(START_FEN).expect("valid START_FEN"),
            interaction: BoardInteraction::default(),
        };
        s.refresh_board();
        Ok(s)
    }

    pub fn from_record(rec: MasterSessionRecord, game: Game) -> Result<Self, String> {
        let mainline = game.mainline();
        if mainline.is_empty() {
            return Err("Saved game has no nodes.".into());
        }
        let cursor = (rec.cursor as usize).min(mainline.len().saturating_sub(1));
        let entries: Vec<MasterEntry> = serde_json::from_str(&rec.review_json).unwrap_or_default();
        let pending_audio: Option<MasterAudioNote> = rec
            .audio_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok());

        let phase = if cursor + 1 >= mainline.len() {
            MasterPhase::Complete
        } else if rec.revealed {
            MasterPhase::Revealed
        } else if let Some(uci) = rec.guessed_move.filter(|s| !s.is_empty()) {
            let fen = game
                .nodes
                .get(mainline[cursor])
                .map(|n| n.fen.as_str())
                .unwrap_or(START_FEN);
            let san = chess::board_state(fen)
                .ok()
                .and_then(|bs| {
                    bs.legal_moves
                        .into_iter()
                        .find(|m| m.uci == uci)
                        .map(|m| m.san)
                })
                .unwrap_or_else(|| uci.clone());
            MasterPhase::Explaining {
                guess_uci: uci,
                guess_san: san,
            }
        } else {
            MasterPhase::Choosing
        };

        let title = format_game_title(&game);
        let mut s = Self {
            id: rec.id,
            game_id: rec.game_id,
            title,
            game,
            mainline,
            side: rec.side,
            start_ply: rec.start_ply as usize,
            seconds: rec.seconds.max(15),
            cursor,
            phase,
            started_at: rec.started_at,
            entries,
            pending_audio,
            pending_note: String::new(),
            checking_eval: false,
            seconds_left: rec.seconds.max(15),
            board_state: chess::board_state(START_FEN).expect("valid START_FEN"),
            interaction: BoardInteraction::default(),
        };
        s.refresh_board();
        Ok(s)
    }

    pub fn to_record(&self, now: i64) -> MasterSessionRecord {
        let guessed_move = match &self.phase {
            MasterPhase::Explaining { guess_uci, .. } => Some(guess_uci.clone()),
            _ => None,
        };
        let audio_json = self
            .pending_audio
            .as_ref()
            .and_then(|a| serde_json::to_string(a).ok());
        let review_json = serde_json::to_string(&self.entries).unwrap_or_else(|_| "[]".into());
        MasterSessionRecord {
            id: self.id.clone(),
            game_id: self.game_id,
            side: self.side.clone(),
            start_ply: self.start_ply as u64,
            seconds: self.seconds.max(1),
            cursor: self.cursor as u64,
            guessed_move,
            audio_json,
            revealed: matches!(self.phase, MasterPhase::Revealed),
            started_at: self.started_at,
            review_json,
            updated: now,
        }
    }

    pub fn orientation(&self) -> Orientation {
        if self.side == "black" {
            Orientation::Black
        } else {
            Orientation::White
        }
    }

    pub fn current_node_id(&self) -> usize {
        if matches!(self.phase, MasterPhase::Revealed) {
            self.mainline
                .get(self.cursor + 1)
                .or_else(|| self.mainline.get(self.cursor))
                .copied()
                .unwrap_or(0)
        } else {
            self.mainline.get(self.cursor).copied().unwrap_or(0)
        }
    }

    pub fn current_fen(&self) -> &str {
        self.game
            .nodes
            .get(self.current_node_id())
            .map(|n| n.fen.as_str())
            .unwrap_or(START_FEN)
    }

    pub fn current_move_number(&self) -> u32 {
        let node = self.mainline.get(self.cursor).copied().unwrap_or(0);
        self.game
            .nodes
            .get(node)
            .and_then(|n| n.fen.split_whitespace().nth(5))
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(1)
    }

    pub fn total_player_moves(&self) -> usize {
        let want_black = self.side == "black";
        self.mainline
            .iter()
            .enumerate()
            .skip(self.start_ply)
            .filter(|&(i, &nid)| {
                i + 1 < self.mainline.len()
                    && self.game.nodes.get(nid).is_some_and(|n| {
                        (n.fen.split_whitespace().nth(1) == Some("b")) == want_black
                    })
            })
            .count()
    }

    pub fn matched_count(&self) -> usize {
        self.entries.iter().filter(|e| e.matched_master).count()
    }

    /// Accepts a legal guess from the board during `Choosing`, transitioning into `Explaining`.
    pub fn submit_guess(&mut self, uci: &str) -> Result<String, String> {
        if !matches!(self.phase, MasterPhase::Choosing) {
            return Err("Not awaiting a guess right now.".into());
        }
        let clean = uci.trim().to_ascii_lowercase();
        let lm = self
            .board_state
            .legal_moves
            .iter()
            .find(|m| m.uci == clean)
            .ok_or_else(|| "Illegal move.".to_string())?;
        let san = lm.san.clone();
        self.phase = MasterPhase::Explaining {
            guess_uci: clean,
            guess_san: san.clone(),
        };
        self.pending_audio = None;
        self.pending_note.clear();
        self.refresh_board();
        Ok(san)
    }

    /// Commits the current `Explaining` guess, reveals the master move, and appends a `MasterEntry`.
    pub fn reveal(&mut self, eval_note: String) -> Option<&MasterEntry> {
        let MasterPhase::Explaining {
            guess_uci,
            guess_san,
        } = self.phase.clone()
        else {
            return None;
        };
        let parent_id = *self.mainline.get(self.cursor)?;
        let master_id = *self.mainline.get(self.cursor + 1)?;
        let master = self.game.nodes.get(master_id)?;
        let move_num = self.current_move_number();
        let move_label = if self.side == "black" {
            format!("{move_num}…")
        } else {
            format!("{move_num}.")
        };
        let matched = master.uci.eq_ignore_ascii_case(&guess_uci);
        self.entries.push(MasterEntry {
            ply: self.cursor + 1,
            node: parent_id,
            move_label,
            played_uci: guess_uci,
            played_san: guess_san,
            master_uci: master.uci.clone(),
            master_san: master.san.clone(),
            matched_master: matched,
            eval_note,
            note: self.pending_note.trim().to_string(),
            audio: self.pending_audio.take(),
        });
        self.pending_note.clear();
        self.checking_eval = false;
        self.phase = MasterPhase::Revealed;
        self.refresh_board();
        self.entries.last()
    }

    /// Advances past the master move + opponent's reply to the user's next turn.
    pub fn next_turn(&mut self) {
        if self.cursor + 1 >= self.mainline.len() {
            self.phase = MasterPhase::Complete;
            self.refresh_board();
            return;
        }
        let next_start = (self.cursor + 2).min(self.mainline.len());
        self.cursor = advance_to_side_turn(&self.game, &self.mainline, next_start, &self.side);
        if self.cursor + 1 >= self.mainline.len() {
            self.phase = MasterPhase::Complete;
        } else {
            self.phase = MasterPhase::Choosing;
            self.seconds_left = self.seconds;
        }
        self.refresh_board();
    }

    /// Builds the `reviews` table JSON payload (matching `update_review_transcript`'s schema).
    pub fn to_review_json(&self, finished_at: i64) -> Json {
        json!({
            "id": self.id,
            "kind": "guess_the_move",
            "game_id": self.game_id,
            "title": self.title,
            "side": self.side,
            "started_at": self.started_at,
            "finished_at": finished_at,
            "matched": self.matched_count(),
            "total": self.entries.len(),
            "pgn": self.game.to_pgn(),
            "entries": self.entries,
        })
    }

    pub fn refresh_board(&mut self) {
        let fen = self.current_fen().to_string();
        if let Ok(bs) = chess::board_state(&fen) {
            self.board_state = bs;
        }
        let cursor = self.interaction.cursor;
        let last_move = self
            .game
            .nodes
            .get(self.current_node_id())
            .and_then(|n| parse_uci_squares(&n.uci));
        self.interaction = BoardInteraction {
            cursor,
            last_move,
            ..Default::default()
        };
    }
}

/// Summary row for one persisted training session in `Train → History`.
#[derive(Clone, Debug)]
pub struct SavedReviewSummary {
    pub id: String,
    pub title: String,
    pub side: String,
    pub finished_at: i64,
    pub matched: usize,
    pub total: usize,
    pub audio_count: usize,
    pub entries: Vec<MasterEntry>,
    pub raw: Json,
}

impl SavedReviewSummary {
    pub fn date_label(&self) -> String {
        if self.finished_at > 0 {
            format_unix_date(self.finished_at)
        } else {
            "—".into()
        }
    }
}

pub fn parse_saved_reviews(rows: Vec<Json>) -> Vec<SavedReviewSummary> {
    rows.into_iter()
        .filter_map(|raw| {
            let id = raw["id"].as_str()?.to_string();
            let title = raw["title"]
                .as_str()
                .unwrap_or("Training session")
                .to_string();
            let side = raw["side"].as_str().unwrap_or("white").to_string();
            let finished_at = raw["finished_at"]
                .as_i64()
                .or_else(|| raw["started_at"].as_i64())
                .unwrap_or(0);
            let entries: Vec<MasterEntry> =
                serde_json::from_value(raw["entries"].clone()).unwrap_or_default();
            let matched = raw["matched"]
                .as_u64()
                .map(|n| n as usize)
                .unwrap_or_else(|| entries.iter().filter(|e| e.matched_master).count());
            let total = raw["total"]
                .as_u64()
                .map(|n| n as usize)
                .unwrap_or(entries.len());
            let audio_count = entries.iter().filter(|e| e.audio.is_some()).count();
            Some(SavedReviewSummary {
                id,
                title,
                side,
                finished_at,
                matched,
                total,
                audio_count,
                entries,
                raw,
            })
        })
        .collect()
}

/// Annotates a saved Guess-the-Move review's PGN with move guesses, notes, and voice transcripts.
pub fn export_review_pgn(review: &SavedReviewSummary) -> String {
    let base_pgn = review.raw["pgn"].as_str().unwrap_or("");
    let mut game = chess::parse_games(base_pgn.as_bytes())
        .ok()
        .and_then(|mut v| (!v.is_empty()).then(|| v.remove(0)))
        .unwrap_or_else(|| Game::new(START_FEN).expect("valid START_FEN"));
    let main = game.mainline();
    for entry in &review.entries {
        let Some(&target_node) = main.get(entry.ply) else {
            continue;
        };
        let mut parts = Vec::new();
        if entry.matched_master {
            parts.push(format!("Guessed {} (matched master)", entry.played_san));
        } else {
            parts.push(format!(
                "Guessed {} (master played {})",
                entry.played_san, entry.master_san
            ));
        }
        if !entry.eval_note.is_empty() {
            parts.push(entry.eval_note.clone());
        }
        if !entry.note.is_empty() {
            parts.push(format!("Note: {}", entry.note));
        }
        if let Some(ref a) = entry.audio
            && let Some(ref tr) = a.transcript
            && !tr.trim().is_empty()
        {
            parts.push(format!("Voice: {}", tr.trim()));
        }
        let joined = parts.join(" · ");
        if let Some(node) = game.nodes.get_mut(target_node) {
            if node.comment.trim().is_empty() {
                node.comment = joined;
            } else {
                node.comment = format!("{} | {joined}", node.comment.trim());
            }
        }
    }
    game.to_pgn()
}

/// Returns a safe copy of a Gym exercise game for `Open in Study`.
/// When the attempt has NOT been revealed, strips hidden solution moves so the answer never leaks.
pub fn gym_study_game(view: &gym::View) -> (Game, usize) {
    let revealed = view.feedback.as_ref().is_some_and(|f| f.revealed);
    if revealed && let Some(ref sol) = view.solution {
        let start = view.game.mainline().last().copied().unwrap_or(0);
        return (sol.clone(), start.min(sol.nodes.len().saturating_sub(1)));
    }
    let g = view.game.clone();
    let target = g.mainline().last().copied().unwrap_or(0);
    (g, target)
}

/// Complete state for the Train hub (`Ctrl+3`).
#[derive(Default)]
pub struct TrainState {
    pub active_tab: TrainTab,

    // Gym
    pub gym_owner_id: Option<i64>,
    pub gym_stats: Vec<gym::Stats>,
    pub discovery: Option<gym::discovery::Progress>,
    pub active_attempt: Option<gym::View>,
    pub gym_solution_node: Option<usize>,
    pub gym_interaction: BoardInteraction,
    pub gym_checking: bool,
    pub gym_error: Option<String>,

    // Guess the Move
    pub picker_db: Option<String>,
    pub picker_query: String,
    pub picker_games: Vec<GameSummary>,
    pub picker_side: String,
    pub picker_start_move: u32,
    pub picker_seconds: u64,
    pub resumable_session: Option<(MasterSessionRecord, String)>,
    pub active_master: Option<ActiveMasterSession>,
    pub recording_active: bool,
    pub recording_level: f32,
    pub recording_secs: f64,
    pub transcribing_id: Option<String>,

    // History
    pub reviews: Vec<SavedReviewSummary>,
    pub selected_review_id: Option<String>,
}

impl TrainState {
    pub fn new() -> Self {
        Self {
            picker_side: "white".into(),
            picker_start_move: 6,
            picker_seconds: 120,
            ..Default::default()
        }
    }

    pub fn gym_stat(&self, mode: &str) -> Option<&gym::Stats> {
        self.gym_stats.iter().find(|s| s.mode == mode)
    }

    pub fn gym_board_fen(&self) -> &str {
        let Some(ref v) = self.active_attempt else {
            return START_FEN;
        };
        if let (Some(node), Some(sol)) = (self.gym_solution_node, v.solution.as_ref())
            && let Some(n) = sol.nodes.get(node)
        {
            return &n.fen;
        }
        &v.board.fen
    }

    pub fn gym_show_eval_bar(&self) -> bool {
        self.active_attempt
            .as_ref()
            .is_some_and(|v| v.state == "complete")
    }

    pub fn selected_review(&self) -> Option<&SavedReviewSummary> {
        let id = self.selected_review_id.as_deref()?;
        self.reviews.iter().find(|r| r.id == id)
    }
}

fn advance_to_side_turn(game: &Game, mainline: &[usize], from: usize, side: &str) -> usize {
    let want_black = side == "black";
    let mut i = from;
    while i + 1 < mainline.len() {
        if let Some(node) = game.nodes.get(mainline[i])
            && (node.fen.split_whitespace().nth(1) == Some("b")) == want_black
        {
            return i;
        }
        i += 1;
    }
    mainline.len().saturating_sub(1)
}

pub fn format_game_title(game: &Game) -> String {
    let w = game
        .headers
        .get("White")
        .filter(|s| !s.is_empty() && *s != "?")
        .map(String::as_str)
        .unwrap_or("White");
    let b = game
        .headers
        .get("Black")
        .filter(|s| !s.is_empty() && *s != "?")
        .map(String::as_str)
        .unwrap_or("Black");
    format!("{w} – {b}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_session_roundtrips_record_and_exports_annotated_pgn() {
        let pgn = b"[White \"Morphy\"]\n[Black \"Duke\"]\n\n1. e4 e5 2. Nf3 d6 3. d4 Bg4 1-0";
        let g = chess::parse_games(&pgn[..]).unwrap().remove(0);
        let mut s = ActiveMasterSession::start_new(
            "sess-1".into(),
            42,
            g.clone(),
            "white",
            1,
            90,
            1_700_000_000,
        )
        .unwrap();
        assert_eq!(s.phase, MasterPhase::Choosing);
        assert_eq!(s.submit_guess("d2d4").unwrap(), "d4");
        assert!(matches!(s.phase, MasterPhase::Explaining { .. }));
        s.pending_audio = Some(MasterAudioNote {
            recording_id: "note-1.wav".into(),
            duration_secs: 4.5,
            transcript: Some("Controls the centre".into()),
        });
        s.pending_note = "Candidate queen pawn".into();

        // Persist mid-explanation & restore across restart
        let rec = s.to_record(1_700_000_010);
        let mut restored = ActiveMasterSession::from_record(rec, g).unwrap();
        assert!(matches!(restored.phase, MasterPhase::Explaining { .. }));
        assert_eq!(
            restored.pending_audio.as_ref().unwrap().recording_id,
            "note-1.wav"
        );
        restored.pending_note = "Candidate queen pawn".into();

        let entry = restored.reveal("+0.3".into()).unwrap();
        assert!(!entry.matched_master);
        assert_eq!(entry.master_san, "e4");

        let rev_json = restored.to_review_json(1_700_000_030);
        let parsed = parse_saved_reviews(vec![rev_json]);
        let exported = export_review_pgn(&parsed[0]);
        assert!(exported.contains("Guessed d4 (master played e4)"));
        assert!(exported.contains("Voice: Controls the centre"));
    }
}
