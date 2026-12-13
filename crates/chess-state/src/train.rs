//! Toolkit-independent state machine for the **Train** hub (`Ctrl+3`):
//! - **Gym** (Tactics & Blunder Avoidance, focus mode hiding eval bar until answered,
//!   unscored replays, and background tactics discovery)
//! - **Guess the Move** (persisted via SQLite `master_sessions`, inline voice notes,
//!   optional `whisper-cli` transcription, and Stockfish reveal)
//! - **History** (saved reviews with WAV playback & annotated PGN export)

use crate::{
    board::{AnnotationColor, BoardInteraction, Highlight, Orientation, Square, parse_uci_squares},
    games::format_unix_date,
};
use chess_core::{
    chess::{self, BoardState, Game, START_FEN},
    gym, openings, puzzles,
    store::{GameSummary, MasterSessionRecord},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

/// Sub-tabs inside the Train hub.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TrainTab {
    #[default]
    Gym,
    Puzzles,
    GuessMove,
    History,
}

impl TrainTab {
    pub const ALL: [Self; 4] = [Self::Gym, Self::Puzzles, Self::GuessMove, Self::History];

    pub fn id(self) -> &'static str {
        match self {
            Self::Gym => "gym",
            Self::Puzzles => "puzzles",
            Self::GuessMove => "guess",
            Self::History => "history",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Gym => "Gym",
            Self::Puzzles => "Puzzles",
            Self::GuessMove => "Guess the Move",
            Self::History => "History",
        }
    }
}

/// Source for Lichess Puzzles inside `Train → Puzzles`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PuzzleSource {
    #[default]
    LiveApi,
    Offline,
}

/// Rating progression mode for `Train → Puzzles`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PuzzleMode {
    /// Automatically targets puzzles near your local rating and updates rating & streak.
    #[default]
    Adaptive,
    /// Manual min/max rating band (unrated practice).
    Custom,
}

/// Lifecycle phase of the currently displayed Lichess puzzle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PuzzlePhase {
    Solving,
    WaitingReply,
    Solved {
        rated: bool,
        rating_delta: i64,
    },
    Failed {
        wrong_san: String,
        rated: bool,
        rating_delta: i64,
    },
    Revealed {
        rated: bool,
        rating_delta: i64,
    },
}

/// Result returned by `ActivePuzzle::submit_move`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PuzzleStepResult {
    /// Player played a correct move; opponent reply is queued at `step + 1`.
    ContinueWaitingReply { san: String },
    /// Player completed the puzzle (either exact final move or alternate checkmate).
    Solved {
        san: String,
        record_outcome: bool,
        rated: bool,
    },
    /// Player played an incorrect move.
    Wrong {
        san: String,
        record_outcome: bool,
        rated: bool,
    },
}

/// Active Lichess puzzle board & move-stepping state machine.
#[derive(Clone, Debug)]
pub struct ActivePuzzle {
    pub puzzle: puzzles::Puzzle,
    pub is_daily: bool,
    pub rated: bool,
    pub outcome_recorded: bool,
    pub hint_used: bool,
    pub step: usize,
    pub board_state: BoardState,
    pub last_move: Option<String>,
    pub phase: PuzzlePhase,
    pub interaction: BoardInteraction,
    pub solution_line_san: Vec<String>,
    pub solution_frames: Vec<(String, Option<String>)>,
    pub solution_cursor: Option<usize>,
}

impl ActivePuzzle {
    pub fn from_puzzle(
        puzzle: puzzles::Puzzle,
        is_daily: bool,
        rated: bool,
    ) -> Result<Self, String> {
        let start_board = chess::board_state(&puzzle.fen)?;
        let initial_last = (!puzzle.last_move.trim().is_empty()).then(|| puzzle.last_move.clone());

        // Precompute solution SAN labels and board frames for instant ‹ › stepping.
        let mut solution_line_san = Vec::with_capacity(puzzle.solution.len());
        let mut solution_frames = Vec::with_capacity(puzzle.solution.len() + 1);
        solution_frames.push((start_board.fen.clone(), initial_last.clone()));
        let mut cur_board = start_board.clone();
        for uci in &puzzle.solution {
            let san = cur_board
                .legal_moves
                .iter()
                .find(|m| m.uci.eq_ignore_ascii_case(uci))
                .map(|m| m.san.clone())
                .unwrap_or_else(|| uci.clone());
            solution_line_san.push(san);
            match chess::play(&cur_board.fen, uci) {
                Ok(next) => {
                    solution_frames.push((next.fen.clone(), Some(uci.clone())));
                    cur_board = next;
                }
                Err(_) => break,
            }
        }

        let mut interaction = BoardInteraction::default();
        if let Some(ref lm) = initial_last {
            interaction.last_move = parse_uci_squares(lm);
        }

        Ok(Self {
            puzzle,
            is_daily,
            rated,
            outcome_recorded: false,
            hint_used: false,
            step: 0,
            board_state: start_board,
            last_move: initial_last,
            phase: PuzzlePhase::Solving,
            interaction,
            solution_line_san,
            solution_frames,
            solution_cursor: None,
        })
    }

    pub fn orientation(&self) -> Orientation {
        if self.puzzle.solver_side() == "black" {
            Orientation::Black
        } else {
            Orientation::White
        }
    }

    pub fn solver_side_label(&self) -> &'static str {
        if self.puzzle.solver_side() == "black" {
            "Black"
        } else {
            "White"
        }
    }

    pub fn is_complete(&self) -> bool {
        matches!(
            self.phase,
            PuzzlePhase::Solved { .. } | PuzzlePhase::Revealed { .. }
        )
    }

    /// Evaluates the player's move in UCI format.
    pub fn submit_move(&mut self, uci: &str) -> Result<PuzzleStepResult, String> {
        if self.phase != PuzzlePhase::Solving {
            return Err("Not awaiting a move.".into());
        }
        let expected = self
            .puzzle
            .solution
            .get(self.step)
            .ok_or_else(|| "Puzzle already complete.".to_string())?
            .clone();
        let legal_san = self
            .board_state
            .legal_moves
            .iter()
            .find(|m| m.uci.eq_ignore_ascii_case(uci))
            .map(|m| m.san.clone())
            .ok_or_else(|| "Illegal move.".to_string())?;

        let next_board = chess::play(&self.board_state.fen, uci)?;
        let exact_match = uci.eq_ignore_ascii_case(&expected);
        let alternate_mate = next_board.checkmate;

        if exact_match || alternate_mate {
            self.board_state = next_board;
            self.last_move = Some(uci.to_string());
            self.interaction.reset_for_position(Some(uci));
            self.step += 1;

            if alternate_mate || self.step >= self.puzzle.solution.len() {
                let record_outcome = !self.outcome_recorded;
                let rated = self.rated && !self.hint_used && record_outcome;
                self.outcome_recorded = true;
                self.phase = PuzzlePhase::Solved {
                    rated,
                    rating_delta: 0,
                };
                self.solution_cursor = Some(self.solution_frames.len().saturating_sub(1));
                Ok(PuzzleStepResult::Solved {
                    san: legal_san,
                    record_outcome,
                    rated,
                })
            } else {
                self.phase = PuzzlePhase::WaitingReply;
                Ok(PuzzleStepResult::ContinueWaitingReply { san: legal_san })
            }
        } else {
            self.interaction.selected = None;
            self.interaction.dragging = None;
            self.interaction.pending_promotion = None;
            let record_outcome = !self.outcome_recorded;
            let rated = self.rated && record_outcome;
            self.outcome_recorded = true;
            self.phase = PuzzlePhase::Failed {
                wrong_san: legal_san.clone(),
                rated,
                rating_delta: 0,
            };
            Ok(PuzzleStepResult::Wrong {
                san: legal_san,
                record_outcome,
                rated,
            })
        }
    }

    /// Plays the opponent's forced reply after a brief visual beat.
    pub fn apply_opponent_reply(&mut self) -> Result<Option<String>, String> {
        if self.phase != PuzzlePhase::WaitingReply {
            return Ok(None);
        }
        let Some(reply_uci) = self.puzzle.solution.get(self.step).cloned() else {
            self.phase = PuzzlePhase::Solved {
                rated: false,
                rating_delta: 0,
            };
            return Ok(None);
        };
        let next = chess::play(&self.board_state.fen, &reply_uci)?;
        self.board_state = next;
        self.last_move = Some(reply_uci.clone());
        self.interaction.reset_for_position(Some(&reply_uci));
        self.step += 1;
        self.phase = PuzzlePhase::Solving;
        Ok(Some(reply_uci))
    }

    /// Updates the recorded rating delta once persistence finishes.
    pub fn set_rating_delta(&mut self, delta: i64) {
        match &mut self.phase {
            PuzzlePhase::Solved { rating_delta, .. }
            | PuzzlePhase::Failed { rating_delta, .. }
            | PuzzlePhase::Revealed { rating_delta, .. } => {
                *rating_delta = delta;
            }
            _ => {}
        }
    }

    /// Highlights the piece square that should move next. Disables rating gain if unrecorded.
    pub fn use_hint(&mut self) -> Option<Square> {
        if self.phase != PuzzlePhase::Solving {
            return None;
        }
        let expected = self.puzzle.solution.get(self.step)?;
        let (from, _to) = parse_uci_squares(expected)?;
        self.hint_used = true;
        self.interaction.highlights.clear();
        self.interaction.highlights.push(Highlight {
            square: from,
            color: AnnotationColor::Yellow,
        });
        Some(from)
    }

    /// Reveals the full solution line. Returns `(record_failure, rated)` if outcome wasn't recorded yet.
    pub fn reveal(&mut self) -> (bool, bool) {
        let record_outcome = !self.outcome_recorded;
        let rated = self.rated && record_outcome;
        self.outcome_recorded = true;
        self.interaction
            .reset_for_position(self.last_move.as_deref());
        self.phase = PuzzlePhase::Revealed {
            rated,
            rating_delta: 0,
        };
        self.solution_cursor = Some(self.step.min(self.solution_frames.len().saturating_sub(1)));
        (record_outcome, rated)
    }

    /// Lets the solver keep trying after a mistake (unscored practice).
    pub fn retry_after_mistake(&mut self) {
        if matches!(self.phase, PuzzlePhase::Failed { .. }) {
            self.interaction
                .reset_for_position(self.last_move.as_deref());
            self.phase = PuzzlePhase::Solving;
        }
    }

    /// Restarts the puzzle from move 1 as unscored practice.
    pub fn replay_from_start(&mut self) {
        if let Ok(start) = chess::board_state(&self.puzzle.fen) {
            self.board_state = start;
            self.step = 0;
            self.rated = false;
            self.outcome_recorded = true;
            self.hint_used = false;
            self.solution_cursor = None;
            let initial_last =
                (!self.puzzle.last_move.trim().is_empty()).then(|| self.puzzle.last_move.clone());
            self.last_move = initial_last.clone();
            self.interaction = BoardInteraction::default();
            if let Some(ref lm) = initial_last {
                self.interaction.last_move = parse_uci_squares(lm);
            }
            self.phase = PuzzlePhase::Solving;
        }
    }

    /// Steps backward (`-1`) or forward (`+1`) through the precomputed solution frames.
    pub fn step_solution(&mut self, delta: i32) {
        if !self.is_complete() || self.solution_frames.is_empty() {
            return;
        }
        let max_idx = self.solution_frames.len().saturating_sub(1);
        let cur = self.solution_cursor.unwrap_or(max_idx);
        let next = if delta == 0 {
            0
        } else if delta < 0 {
            cur.saturating_sub((-delta) as usize)
        } else {
            (cur + delta as usize).min(max_idx)
        };
        self.solution_cursor = Some(next);
    }

    pub fn display_fen(&self) -> &str {
        if self.is_complete()
            && let Some(cur) = self.solution_cursor
            && let Some((fen, _)) = self.solution_frames.get(cur)
        {
            return fen;
        }
        &self.board_state.fen
    }

    pub fn display_last_move(&self) -> Option<&str> {
        if self.is_complete()
            && let Some(cur) = self.solution_cursor
            && let Some((_, lm)) = self.solution_frames.get(cur)
        {
            return lm.as_deref();
        }
        self.last_move.as_deref()
    }

    pub fn solution_san_text(&self) -> String {
        let mut parts = Vec::with_capacity(self.solution_line_san.len());
        let solver_white = self.puzzle.solver_side() == "white";
        let mut move_num = self
            .puzzle
            .fen
            .split_whitespace()
            .nth(5)
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(1);
        for (i, san) in self.solution_line_san.iter().enumerate() {
            let is_white = if solver_white { i % 2 == 0 } else { i % 2 == 1 };
            if is_white {
                parts.push(format!("{move_num}. {san}"));
            } else {
                if i == 0 {
                    parts.push(format!("{move_num}… {san}"));
                } else {
                    parts.push(san.clone());
                }
                move_num += 1;
            }
        }
        parts.join(" ")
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
        guess_fen: String,
    },
    Revealed,
    Complete,
}

/// Selected opening family / ECO range filter inside `Train → Guess the Move`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerOpeningFilter {
    pub name: String,
    pub eco_from: String,
    pub eco_to: String,
}

/// Interactive inline position board state for filtering `Train → Guess the Move` games.
#[derive(Clone, Debug)]
pub struct PickerPositionState {
    pub game: Game,
    pub current_node: usize,
    pub board_state: BoardState,
    pub interaction: BoardInteraction,
    pub orientation: Orientation,
}

impl Default for PickerPositionState {
    fn default() -> Self {
        Self::new()
    }
}

impl PickerPositionState {
    pub fn new() -> Self {
        let game = Game::new(START_FEN).expect("valid START_FEN");
        let board_state = chess::board_state(START_FEN).expect("valid START_FEN");
        Self {
            game,
            current_node: 0,
            board_state,
            interaction: BoardInteraction::default(),
            orientation: Orientation::White,
        }
    }

    /// Initializes the picker position by copying the mainline path from `root..=target_node`
    /// of another `Game` (e.g. from `Study → Explorer`).
    pub fn from_game_position(source: &Game, target_node: usize, orientation: Orientation) -> Self {
        let start_fen = source
            .nodes
            .first()
            .map(|n| n.fen.as_str())
            .unwrap_or(START_FEN);
        let Ok(mut game) = Game::new(start_fen) else {
            return Self::new();
        };
        let mut path = Vec::new();
        let mut cur = target_node.min(source.nodes.len().saturating_sub(1));
        while cur > 0 {
            if let Some(n) = source.nodes.get(cur) {
                path.push(n.uci.clone());
                cur = n.parent.unwrap_or(0);
            } else {
                break;
            }
        }
        path.reverse();
        let mut node = 0;
        for uci in path {
            if uci.is_empty() {
                break;
            }
            match game.add_move(node, &uci) {
                Ok(next) => node = next,
                Err(_) => break,
            }
        }
        let mut s = Self {
            game,
            current_node: node,
            board_state: chess::board_state(START_FEN).expect("valid START_FEN"),
            interaction: BoardInteraction::default(),
            orientation,
        };
        s.refresh_board();
        s
    }

    pub fn play_uci(&mut self, uci: &str) -> Result<(), String> {
        let next = self.game.add_move(self.current_node, uci)?;
        self.current_node = next;
        self.refresh_board();
        Ok(())
    }

    pub fn step_back(&mut self) -> bool {
        let Some(parent) = self
            .game
            .nodes
            .get(self.current_node)
            .and_then(|n| n.parent)
        else {
            return false;
        };
        self.current_node = parent;
        self.refresh_board();
        true
    }

    pub fn step_forward(&mut self) -> bool {
        let Some(&child) = self
            .game
            .nodes
            .get(self.current_node)
            .and_then(|n| n.children.first())
        else {
            return false;
        };
        self.current_node = child;
        self.refresh_board();
        true
    }

    pub fn flip(&mut self) {
        self.orientation = self.orientation.flip();
    }

    pub fn reset(&mut self) {
        let orient = self.orientation;
        *self = Self::new();
        self.orientation = orient;
    }

    pub fn is_filtered(&self) -> bool {
        self.current_node != 0
    }

    pub fn current_fen(&self) -> &str {
        self.game
            .nodes
            .get(self.current_node)
            .map(|n| n.fen.as_str())
            .unwrap_or(START_FEN)
    }

    pub fn can_step_back(&self) -> bool {
        self.current_node != 0
    }

    pub fn can_step_forward(&self) -> bool {
        self.game
            .nodes
            .get(self.current_node)
            .is_some_and(|n| !n.children.is_empty())
    }

    /// Number of plies from root to `current_node`.
    pub fn ply(&self) -> usize {
        let mut depth = 0;
        let mut cur = self.current_node;
        while cur > 0 {
            depth += 1;
            cur = self.game.nodes.get(cur).and_then(|n| n.parent).unwrap_or(0);
        }
        depth
    }

    /// Deepest recognized ECO + opening name along the path to `current_node`.
    pub fn opening_label(&self) -> String {
        if !self.is_filtered() {
            return "Starting position — play moves to filter games".into();
        }
        let mut cur = self.current_node;
        let mut found = None;
        while let Some(node) = self.game.nodes.get(cur) {
            if let Some(oref) = openings::lookup(&node.fen) {
                found = Some(format!("{} {}", oref.eco, oref.name));
                break;
            }
            if cur == 0 {
                break;
            }
            cur = node.parent.unwrap_or(0);
        }
        let ply = self.ply();
        let move_num = ply.div_ceil(2).max(1);
        match found {
            Some(name) => format!("{name} (move {move_num})"),
            None => format!("Custom position (move {move_num})"),
        }
    }

    /// Compact chip label for active position filter badge.
    pub fn chip_label(&self) -> String {
        format!("Position: {}", self.opening_label())
    }

    /// Compact SAN line from root to `current_node` (e.g. `1. e4 c5 2. Nf3 d6`).
    pub fn line_san(&self) -> String {
        let mut sans = Vec::new();
        let mut cur = self.current_node;
        while cur > 0 {
            if let Some(n) = self.game.nodes.get(cur) {
                sans.push(n.san.clone());
                cur = n.parent.unwrap_or(0);
            } else {
                break;
            }
        }
        sans.reverse();
        let mut parts = Vec::new();
        for (i, san) in sans.iter().enumerate() {
            if i % 2 == 0 {
                parts.push(format!("{}. {san}", i / 2 + 1));
            } else {
                parts.push(san.clone());
            }
        }
        parts.join(" ")
    }

    fn refresh_board(&mut self) {
        let fen = self.current_fen().to_string();
        if let Ok(bs) = chess::board_state(&fen) {
            self.board_state = bs;
        }
        let last_uci = self
            .game
            .nodes
            .get(self.current_node)
            .map(|n| n.uci.as_str())
            .filter(|s| !s.is_empty());
        self.interaction.reset_for_position(last_uci);
    }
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
    /// Optional label for the opponent's move auto-played before the first guess
    /// when starting from a position where it was the opponent's turn.
    pub intro_opponent_move: Option<String>,
    pub board_state: BoardState,
    pub interaction: BoardInteraction,
}

impl ActiveMasterSession {
    /// Resolves `"winner"`, `"white"`, or `"black"` into a concrete `"white"` / `"black"` side.
    pub fn resolve_side(game: &Game, side_pref: &str, fallback_side: &str) -> &'static str {
        if side_pref.eq_ignore_ascii_case("white") {
            return "white";
        }
        if side_pref.eq_ignore_ascii_case("black") {
            return "black";
        }
        if side_pref.eq_ignore_ascii_case("winner") {
            match game.headers.get("Result").map(|s| s.trim()) {
                Some("1-0") => return "white",
                Some("0-1") => return "black",
                _ => {}
            }
        }
        if fallback_side.eq_ignore_ascii_case("black") {
            "black"
        } else {
            "white"
        }
    }

    /// Locates the mainline ply index matching `target_node` or `target_fen` (by position key).
    pub fn find_position_ply(
        game: &Game,
        target_node: Option<usize>,
        target_fen: Option<&str>,
    ) -> Option<usize> {
        let mainline = game.mainline();
        if let Some(nid) = target_node
            && nid > 0
            && let Some(pos) = mainline.iter().position(|&n| n == nid)
        {
            return Some(pos);
        }
        if let Some(fen) = target_fen
            && let Ok(target_key) = chess::position_key(fen)
        {
            for (ply, &nid) in mainline.iter().enumerate() {
                if let Some(node) = game.nodes.get(nid)
                    && chess::position_key(&node.fen).ok().as_deref() == Some(target_key.as_slice())
                {
                    return Some(ply);
                }
            }
        }
        None
    }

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
        let clean_side = Self::resolve_side(&game, side, "white");
        let mut start_ply =
            (start_move.saturating_sub(1) as usize) * 2 + usize::from(clean_side == "black");
        if start_ply + 1 >= mainline.len() {
            start_ply = usize::from(clean_side == "black").min(mainline.len() - 2);
        }
        Self::start_new_at_ply(
            id, game_id, game, clean_side, "white", start_ply, seconds, now,
        )
    }

    /// Starts a Guess the Move session from an exact mainline `start_ply`.
    /// If `side_pref` is `"winner"`, plays as the winning player (falling back to
    /// `fallback_side` on draws). If it is the opponent's turn at `start_ply`,
    /// automatically plays the opponent's move first so the user guesses from there.
    #[allow(clippy::too_many_arguments)]
    pub fn start_new_at_ply(
        id: String,
        game_id: i64,
        game: Game,
        side_pref: &str,
        fallback_side: &str,
        start_ply: usize,
        seconds: u64,
        now: i64,
    ) -> Result<Self, String> {
        let mainline = game.mainline();
        if mainline.len() < 2 {
            return Err("Selected game has no moves to guess.".into());
        }
        let clean_side = Self::resolve_side(&game, side_pref, fallback_side);
        let clamped_start = start_ply.min(mainline.len().saturating_sub(1));
        let cursor = advance_to_side_turn(&game, &mainline, clamped_start, clean_side);
        if cursor + 1 >= mainline.len() {
            let side_name = if clean_side == "black" {
                "Black"
            } else {
                "White"
            };
            return Err(format!(
                "No remaining moves for {side_name} to guess after this position."
            ));
        }
        let intro_opponent_move = if cursor > clamped_start {
            game.nodes.get(mainline[cursor]).map(|n| {
                let move_num = cursor.div_ceil(2);
                if cursor % 2 == 1 {
                    format!("{move_num}. {}", n.san)
                } else {
                    format!("{move_num}… {}", n.san)
                }
            })
        } else {
            None
        };
        let title = format_game_title(&game);
        let secs = seconds.min(600);
        let mut s = Self {
            id,
            game_id,
            title,
            game,
            mainline,
            side: clean_side.to_string(),
            start_ply: cursor,
            seconds: secs,
            cursor,
            phase: MasterPhase::Choosing,
            started_at: now,
            entries: Vec::new(),
            pending_audio: None,
            pending_note: String::new(),
            checking_eval: false,
            seconds_left: secs,
            intro_opponent_move,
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
            let guess_fen = chess::play(fen, &uci)
                .map(|bs| bs.fen)
                .unwrap_or_else(|_| fen.to_string());
            MasterPhase::Explaining {
                guess_uci: uci,
                guess_san: san,
                guess_fen,
            }
        } else {
            MasterPhase::Choosing
        };

        let title = format_game_title(&game);
        let secs = rec.seconds.min(600);
        let seconds_left = if matches!(phase, MasterPhase::Choosing) {
            secs
        } else {
            0
        };
        let mut s = Self {
            id: rec.id,
            game_id: rec.game_id,
            title,
            game,
            mainline,
            side: rec.side,
            start_ply: rec.start_ply as usize,
            seconds: secs,
            cursor,
            phase,
            started_at: rec.started_at,
            entries,
            pending_audio,
            pending_note: String::new(),
            checking_eval: false,
            seconds_left,
            intro_opponent_move: None,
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
            seconds: self.seconds,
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

    /// Board FEN rendered to the user: during `Explaining`, shows the candidate move
    /// played on the board; otherwise matches `current_fen()`.
    pub fn display_fen(&self) -> &str {
        if let MasterPhase::Explaining { ref guess_fen, .. } = self.phase {
            guess_fen.as_str()
        } else {
            self.current_fen()
        }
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

    /// Returns `true` while the thinking countdown is still preventing premature moves.
    pub fn is_thinking_locked(&self) -> bool {
        matches!(self.phase, MasterPhase::Choosing) && self.seconds_left > 0
    }

    /// Resets the thinking clock to the full configured duration (`0..=600`s)
    /// when starting or resuming a `Choosing` turn.
    pub fn reset_thinking_clock(&mut self, seconds: u64) {
        let clamped = seconds.min(600);
        self.seconds = clamped;
        self.seconds_left = if matches!(self.phase, MasterPhase::Choosing) {
            clamped
        } else {
            0
        };
    }

    /// Returns `true` when the user has explained their candidate move via text or voice audio.
    pub fn has_explanation(&self) -> bool {
        !self.pending_note.trim().is_empty() || self.pending_audio.is_some()
    }

    /// Accepts a legal guess from the board during `Choosing`, transitioning into `Explaining`
    /// and showing the candidate move on the board. Preserves any draft note/audio from the
    /// current turn so the user can change moves without losing their recorded thoughts.
    pub fn submit_guess(&mut self, uci: &str) -> Result<String, String> {
        if !matches!(self.phase, MasterPhase::Choosing) {
            return Err("Not awaiting a guess right now.".into());
        }
        if self.seconds_left > 0 {
            return Err(format!(
                "Thinking timer active ({:02}:{:02} left) — calculate before moving.",
                self.seconds_left / 60,
                self.seconds_left % 60
            ));
        }
        let clean = uci.trim().to_ascii_lowercase();
        let lm = self
            .board_state
            .legal_moves
            .iter()
            .find(|m| m.uci == clean)
            .ok_or_else(|| "Illegal move.".to_string())?;
        let san = lm.san.clone();
        let played = chess::play(self.current_fen(), &clean)?;
        self.phase = MasterPhase::Explaining {
            guess_uci: clean,
            guess_san: san.clone(),
            guess_fen: played.fen,
        };
        self.refresh_board();
        Ok(san)
    }

    /// Undoes the candidate move during `Explaining`, returning to `Choosing` with the
    /// board unlocked (`seconds_left = 0`) while keeping any draft text or audio note.
    pub fn undo_guess(&mut self) -> bool {
        if !matches!(self.phase, MasterPhase::Explaining { .. }) || self.checking_eval {
            return false;
        }
        self.phase = MasterPhase::Choosing;
        self.seconds_left = 0;
        self.refresh_board();
        true
    }

    /// Commits the current `Explaining` guess, reveals the master move, and appends a `MasterEntry`.
    /// Requires either a non-empty text explanation or a recorded voice note.
    pub fn reveal(&mut self, eval_note: String) -> Option<&MasterEntry> {
        let MasterPhase::Explaining {
            guess_uci,
            guess_san,
            ..
        } = self.phase.clone()
        else {
            return None;
        };
        if !self.has_explanation() {
            return None;
        }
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
        self.pending_note.clear();
        self.pending_audio = None;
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
        let fen = self.display_fen().to_string();
        if let Ok(bs) = chess::board_state(&fen) {
            self.board_state = bs;
        }
        let cursor = self.interaction.cursor;
        let last_move = match &self.phase {
            MasterPhase::Explaining { guess_uci, .. } => parse_uci_squares(guess_uci),
            _ => self
                .game
                .nodes
                .get(self.current_node_id())
                .and_then(|n| parse_uci_squares(&n.uci)),
        };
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

    // Lichess Puzzles
    pub puzzle_source: PuzzleSource,
    pub puzzle_mode: PuzzleMode,
    pub puzzle_min_rating: i64,
    pub puzzle_max_rating: i64,
    pub puzzle_themes: Vec<String>,
    pub puzzle_profile: puzzles::PuzzleProfile,
    pub puzzle_pack: puzzles::PuzzlePackStats,
    pub active_puzzle: Option<ActivePuzzle>,
    pub puzzle_loading: bool,
    pub puzzle_error: Option<String>,
    pub puzzle_recent_ids: Vec<String>,
    pub puzzle_live_seed: usize,

    // Guess the Move
    pub picker_db: Option<String>,
    pub picker_query: String,
    pub picker_opening: Option<PickerOpeningFilter>,
    pub picker_position_open: bool,
    pub picker_position: PickerPositionState,
    pub picker_games: Vec<GameSummary>,
    pub picker_total: u64,
    pub picker_loading: bool,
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
            puzzle_min_rating: 1200,
            puzzle_max_rating: 1800,
            picker_side: "winner".into(),
            picker_start_move: 6,
            picker_seconds: 120,
            ..Default::default()
        }
    }

    pub fn has_puzzle_theme(&self, key: &str) -> bool {
        self.puzzle_themes.iter().any(|t| t == key)
    }

    pub fn toggle_puzzle_theme(&mut self, key: &str, active: bool) {
        self.puzzle_themes.retain(|t| t != key);
        if active {
            self.puzzle_themes.push(key.to_string());
        }
        self.puzzle_themes.sort_by_key(|k| {
            puzzles::PUZZLE_THEMES
                .iter()
                .position(|(tk, _, _)| *tk == k.as_str())
                .unwrap_or(puzzles::PUZZLE_THEMES.len())
        });
    }

    pub fn clear_puzzle_themes(&mut self) {
        self.puzzle_themes.clear();
    }

    pub fn puzzle_themes_button_label(&self) -> String {
        match self.puzzle_themes.as_slice() {
            [] => "All themes".into(),
            [one] => puzzles::theme_label(one),
            many => format!("{} themes", many.len()),
        }
    }

    pub fn puzzle_themes_tooltip(&self) -> String {
        if self.puzzle_themes.is_empty() {
            "Filter puzzles by tactical theme (all themes)".into()
        } else {
            let names = self
                .puzzle_themes
                .iter()
                .map(|k| puzzles::theme_label(k))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Themes: {names}")
        }
    }

    pub fn record_recent_puzzle(&mut self, id: String) {
        self.puzzle_recent_ids.retain(|x| x != &id);
        self.puzzle_recent_ids.push(id);
        if self.puzzle_recent_ids.len() > 40 {
            let drain = self.puzzle_recent_ids.len() - 40;
            self.puzzle_recent_ids.drain(..drain);
        }
    }

    pub fn puzzle_query(&self) -> puzzles::PuzzleQuery {
        let adaptive = self.puzzle_mode == PuzzleMode::Adaptive;
        let lo = self.puzzle_min_rating.min(self.puzzle_max_rating);
        let hi = self.puzzle_min_rating.max(self.puzzle_max_rating);
        puzzles::PuzzleQuery {
            adaptive,
            min_rating: (!adaptive).then_some(lo),
            max_rating: (!adaptive).then_some(hi),
            themes: self.puzzle_themes.clone(),
            exclude_ids: self.puzzle_recent_ids.clone(),
        }
    }

    pub fn puzzle_target_rating(&self) -> i64 {
        match self.puzzle_mode {
            PuzzleMode::Adaptive => self.puzzle_profile.rounded_rating(),
            PuzzleMode::Custom => (self.puzzle_min_rating + self.puzzle_max_rating) / 2,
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
        // Move submission is blocked while the thinking timer is still counting down.
        assert!(s.is_thinking_locked());
        assert!(s.submit_guess("d2d4").is_err());

        // Exiting during Choosing and resuming the same game resets the clock and re-locks the board.
        s.seconds_left = 12;
        let paused_rec = s.to_record(1_700_000_005);
        let mut resumed_choosing = ActiveMasterSession::from_record(paused_rec, g.clone()).unwrap();
        resumed_choosing.reset_thinking_clock(120);
        assert_eq!(resumed_choosing.seconds_left, 120);
        assert!(resumed_choosing.is_thinking_locked());
        assert!(resumed_choosing.submit_guess("d2d4").is_err());

        s.seconds_left = 0;
        assert!(!s.is_thinking_locked());
        let pre_fen = s.current_fen().to_string();
        assert_eq!(s.submit_guess("e2e3").unwrap(), "e3");
        assert!(matches!(s.phase, MasterPhase::Explaining { .. }));
        // Candidate move is shown on the board while explaining, while `current_fen` stays pre-move.
        assert_eq!(s.current_fen(), pre_fen);
        assert_ne!(s.display_fen(), pre_fen);
        assert_eq!(s.interaction.last_move, parse_uci_squares("e2e3"));

        // Revealing is blocked until either a written note or a voice recording is provided.
        assert!(!s.has_explanation());
        assert!(s.reveal("+0.0".into()).is_none());
        s.pending_note = "   \n\t ".into();
        assert!(!s.has_explanation());
        assert!(s.reveal("+0.0".into()).is_none());
        assert!(matches!(s.phase, MasterPhase::Explaining { .. }));
        s.pending_note.clear();
        s.pending_audio = Some(MasterAudioNote {
            recording_id: "note-1.wav".into(),
            duration_secs: 4.5,
            transcript: Some("Controls the centre".into()),
        });
        assert!(s.has_explanation());
        s.pending_note = "Candidate queen pawn".into();

        // Undoing the candidate move restores pre-move position, unlocks immediately, and keeps note/audio.
        assert!(s.undo_guess());
        assert_eq!(s.phase, MasterPhase::Choosing);
        assert_eq!(s.seconds_left, 0);
        assert!(!s.is_thinking_locked());
        assert_eq!(s.display_fen(), pre_fen);
        assert_eq!(s.pending_note, "Candidate queen pawn");
        assert!(s.pending_audio.is_some());

        // Switching to a new candidate move shows it on the board and preserves the draft explanation.
        assert_eq!(s.submit_guess("d2d4").unwrap(), "d4");
        assert_ne!(s.display_fen(), pre_fen);
        assert_eq!(s.interaction.last_move, parse_uci_squares("d2d4"));
        assert_eq!(s.pending_note, "Candidate queen pawn");
        assert!(s.pending_audio.is_some());

        // Persist mid-explanation & restore across restart
        let rec = s.to_record(1_700_000_010);
        let mut restored = ActiveMasterSession::from_record(rec, g).unwrap();
        assert!(matches!(restored.phase, MasterPhase::Explaining { .. }));
        assert_eq!(restored.seconds_left, 0);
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

    #[test]
    fn active_puzzle_handles_multi_move_solve_hint_mistake_and_alternate_mate() {
        let p = puzzles::parse_csv_puzzle_line(
            "00008,r6k/pp2r2p/4Rp1Q/3p4/8/1N1P2R1/PqP2bPP/7K b - - 0 24,f2g3 e6e7 b2b1 b3c1 b1c1 h6c1,1866,76,95,10675,crushing hangingPiece long middlegame,https://lichess.org/game/787zsVup/black#48,,",
            400,
            3000,
            0,
        )
        .unwrap();
        let mut ap = ActivePuzzle::from_puzzle(p, false, true).unwrap();
        assert_eq!(ap.orientation(), Orientation::White);
        assert_eq!(ap.phase, PuzzlePhase::Solving);

        // Wrong first move records rated failure and lets user retry unscored.
        let wrong = ap.submit_move("h2g3").unwrap();
        assert!(matches!(
            wrong,
            PuzzleStepResult::Wrong {
                record_outcome: true,
                rated: true,
                ..
            }
        ));
        assert!(matches!(ap.phase, PuzzlePhase::Failed { .. }));
        ap.retry_after_mistake();
        assert_eq!(ap.phase, PuzzlePhase::Solving);

        // Hint highlights `e6` square.
        let hint_sq = ap.use_hint().expect("hint square");
        assert_eq!(hint_sq.to_algebraic(), "e6");

        // Play full 3-move winning line with opponent auto-replies.
        assert!(matches!(
            ap.submit_move("e6e7").unwrap(),
            PuzzleStepResult::ContinueWaitingReply { .. }
        ));
        assert_eq!(ap.phase, PuzzlePhase::WaitingReply);
        assert_eq!(ap.apply_opponent_reply().unwrap().as_deref(), Some("b2b1"));
        assert_eq!(ap.phase, PuzzlePhase::Solving);

        assert!(matches!(
            ap.submit_move("b3c1").unwrap(),
            PuzzleStepResult::ContinueWaitingReply { .. }
        ));
        assert_eq!(ap.apply_opponent_reply().unwrap().as_deref(), Some("b1c1"));

        let solved = ap.submit_move("h6c1").unwrap();
        assert!(matches!(
            solved,
            PuzzleStepResult::Solved {
                record_outcome: false,
                rated: false,
                ..
            }
        ));
        assert!(ap.is_complete());
        assert!(!ap.solution_san_text().is_empty());

        // Step solution backwards and forwards cleanly.
        let end_fen = ap.display_fen().to_string();
        ap.step_solution(-1);
        assert_ne!(ap.display_fen(), end_fen);
        ap.step_solution(1);
        assert_eq!(ap.display_fen(), end_fen);

        // Alternate immediate checkmate is accepted even if UCI differs from `solution[0]`.
        let alt_mate = puzzles::Puzzle {
            id: "altmate".into(),
            fen: "6k1/5ppp/8/8/8/8/5PPP/R2R2K1 w - - 0 1".into(),
            last_move: "".into(),
            solution: vec!["a1a8".into()],
            rating: 1000,
            popularity: 100,
            plays: 10,
            themes: vec!["mateIn1".into()],
            opening_tags: vec![],
            game_url: String::new(),
            pgn: String::new(),
            daily_date: None,
        };
        let mut ap2 = ActivePuzzle::from_puzzle(alt_mate, false, true).unwrap();
        let res = ap2.submit_move("d1d8").unwrap();
        assert!(matches!(
            res,
            PuzzleStepResult::Solved {
                record_outcome: true,
                rated: true,
                ..
            }
        ));

        // Theme multi-select helper formatting.
        let mut ts = TrainState::new();
        assert_eq!(ts.puzzle_themes_button_label(), "All themes");
        ts.toggle_puzzle_theme("fork", true);
        assert_eq!(ts.puzzle_themes_button_label(), "Fork");
        ts.toggle_puzzle_theme("mateIn2", true);
        assert_eq!(ts.puzzle_themes_button_label(), "2 themes");
        ts.clear_puzzle_themes();
        assert_eq!(ts.puzzle_themes_button_label(), "All themes");
    }

    #[test]
    fn winner_side_and_exact_ply_start_plays_opponent_move_first_when_needed() {
        let white_win = b"[White \"W\"]\n[Black \"B\"]\n[Result \"1-0\"]\n\n1. e4 c5 2. Nf3 d6 3. d4 cxd4 4. Nxd4 Nf6 1-0";
        let g_w = chess::parse_games(&white_win[..]).unwrap().remove(0);

        // Position after 1. e4 (ply 1, Black/opponent to move) -> plays 1... c5 first, starts on 2. Nf3.
        let s1 = ActiveMasterSession::start_new_at_ply(
            "s1".into(),
            1,
            g_w.clone(),
            "winner",
            "white",
            1,
            120,
            0,
        )
        .unwrap();
        assert_eq!(s1.side, "white");
        assert_eq!(s1.cursor, 2);
        assert_eq!(s1.intro_opponent_move.as_deref(), Some("1… c5"));
        assert_eq!(s1.board_state.turn, "white");

        // Position after 1... c5 (ply 2, White/winner to move) -> starts directly at ply 2.
        let s2 = ActiveMasterSession::start_new_at_ply(
            "s2".into(),
            1,
            g_w.clone(),
            "winner",
            "white",
            2,
            120,
            0,
        )
        .unwrap();
        assert_eq!(s2.side, "white");
        assert_eq!(s2.cursor, 2);
        assert_eq!(s2.intro_opponent_move, None);

        // Black win (`0-1`): position after 1... c5 (ply 2, White/opponent to move) -> plays 2. Nf3 first, starts on 2... d6.
        let black_win =
            b"[White \"W\"]\n[Black \"B\"]\n[Result \"0-1\"]\n\n1. e4 c5 2. Nf3 d6 3. d4 cxd4 0-1";
        let g_b = chess::parse_games(&black_win[..]).unwrap().remove(0);
        let s3 = ActiveMasterSession::start_new_at_ply(
            "s3".into(),
            2,
            g_b.clone(),
            "winner",
            "white",
            2,
            120,
            0,
        )
        .unwrap();
        assert_eq!(s3.side, "black");
        assert_eq!(s3.cursor, 3);
        assert_eq!(s3.intro_opponent_move.as_deref(), Some("2. Nf3"));
        assert_eq!(s3.board_state.turn, "black");

        // `PickerPositionState` plays moves, detects opening, steps back/forward, and resets cleanly.
        let mut pp = PickerPositionState::new();
        assert!(!pp.is_filtered());
        for uci in [
            "e2e4", "c7c5", "g1f3", "d7d6", "d2d4", "c5d4", "f3d4", "g8f6", "b1c3", "a7a6",
        ] {
            pp.play_uci(uci).unwrap();
        }
        assert!(pp.is_filtered());
        assert_eq!(pp.ply(), 10);
        assert!(pp.opening_label().contains("Najdorf"));
        assert_eq!(
            ActiveMasterSession::find_position_ply(
                &g_w,
                None,
                Some(pp.game.nodes[pp.game.mainline()[4]].fen.as_str())
            ),
            Some(4)
        );
        assert!(pp.step_back());
        assert_eq!(pp.ply(), 9);
        assert!(pp.step_forward());
        assert_eq!(pp.ply(), 10);
        pp.reset();
        assert!(!pp.is_filtered());
    }
}
