//! Toolkit-independent state machine for the **Repertoire** hub (`Ctrl+4`):
//! White/Black grouped chapter mastery, interactive line tree browsing, and
//! cross-run spaced drilling persisted via `repertoire_progress`.

use crate::{
    board::{BoardInteraction, Orientation, Square, parse_uci_squares},
    moves::{MoveRow, build_move_rows},
};
use chess_core::{
    chess::{self, BoardState, Game, START_FEN},
    store::{RepertoireNodeProgress, SavedChapter},
};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Consecutive correct recalls needed before a repertoire node counts as mastered.
pub const MASTERY_STREAK: u64 = 2;

/// Summary metrics for one saved repertoire chapter at its current revision.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChapterMastery {
    pub line_count: usize,
    pub total_prompts: usize,
    pub mastered: usize,
    pub seen: usize,
    pub due: usize,
    pub attempts: u64,
    pub correct: u64,
}

impl ChapterMastery {
    pub fn mastery_fraction(&self) -> f64 {
        if self.total_prompts == 0 {
            return 0.0;
        }
        (self.mastered as f64 / self.total_prompts as f64).clamp(0.0, 1.0)
    }

    pub fn accuracy_pct(&self) -> Option<f64> {
        (self.attempts > 0).then(|| (self.correct as f64 * 100.0) / self.attempts as f64)
    }
}

/// One decision point inside a repertoire chapter where the repertoire owner must move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrillPrompt {
    pub line_index: usize,
    pub line_id: String,
    pub line_title: String,
    pub parent_node: usize,
    pub fen: String,
    pub move_number: u32,
    pub side: String,
    pub last_move: Option<(Square, Square)>,
    pub incoming_san: String,
    pub expected_ucis: Vec<String>,
    pub expected_sans: Vec<String>,
    pub expected_after: Vec<(String, Option<(Square, Square)>)>,
    pub primary_child: usize,
    pub comment: String,
    pub after_fen: String,
    pub after_last_move: Option<(Square, Square)>,
}

/// Feedback banner after submitting or revealing a drill move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrillFeedback {
    pub correct: bool,
    pub revealed: bool,
    pub headline: String,
    pub detail: String,
    pub comment: String,
}

/// Active drilling outcome returned so callers persist SQLite progress & play sound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrillStepOutcome {
    Correct {
        chapter_id: i64,
        line_id: String,
        revision: u64,
        node: u64,
        first_try: bool,
        is_capture: bool,
    },
    Wrong {
        chapter_id: i64,
        line_id: String,
        revision: u64,
        node: u64,
        first_miss: bool,
    },
    Ignored,
}

/// Active cross-run line drilling session inside the Repertoire hub.
#[derive(Clone, Debug)]
pub struct DrillSession {
    pub chapter_id: i64,
    pub chapter_title: String,
    pub revision: u64,
    pub side: String,
    pub due_only: bool,
    pub prompts: Vec<DrillPrompt>,
    pub cursor: usize,
    pub missed_current: bool,
    pub answered_current: bool,
    pub hint_shown: bool,
    pub revealed_current: bool,
    pub played_idx: Option<usize>,
    pub feedback: Option<DrillFeedback>,
    pub session_attempts: usize,
    pub session_correct: usize,
    pub showing_after: bool,
}

impl DrillSession {
    pub fn current(&self) -> Option<&DrillPrompt> {
        self.prompts.get(self.cursor)
    }

    pub fn is_complete(&self) -> bool {
        self.cursor >= self.prompts.len()
    }

    pub fn active_fen(&self) -> &str {
        if let Some(p) = self.current() {
            if self.showing_after {
                self.played_idx
                    .and_then(|i| p.expected_after.get(i))
                    .map(|(f, _)| f.as_str())
                    .unwrap_or(&p.after_fen)
            } else {
                &p.fen
            }
        } else if let Some(last) = self.prompts.last() {
            &last.after_fen
        } else {
            START_FEN
        }
    }

    pub fn active_last_move(&self) -> Option<(Square, Square)> {
        if let Some(p) = self.current() {
            if self.showing_after {
                self.played_idx
                    .and_then(|i| p.expected_after.get(i))
                    .map(|(_, lm)| *lm)
                    .unwrap_or(p.after_last_move)
            } else {
                p.last_move
            }
        } else {
            self.prompts.last().and_then(|last| last.after_last_move)
        }
    }

    pub fn hint_square(&self) -> Option<Square> {
        if !self.hint_shown || self.answered_current || self.revealed_current {
            return None;
        }
        let p = self.current()?;
        p.expected_ucis
            .first()
            .and_then(|u| parse_uci_squares(u))
            .map(|(from, _)| from)
    }

    pub fn revealed_arrow(&self) -> Option<(Square, Square)> {
        if !self.revealed_current || self.answered_current {
            return None;
        }
        let p = self.current()?;
        p.expected_ucis.first().and_then(|u| parse_uci_squares(u))
    }

    pub fn submit_move(&mut self, uci: &str) -> DrillStepOutcome {
        let Some(p) = self.prompts.get(self.cursor).cloned() else {
            return DrillStepOutcome::Ignored;
        };
        if self.answered_current {
            return DrillStepOutcome::Ignored;
        }
        let clean = uci.trim().to_ascii_lowercase();
        if let Some(idx) = p.expected_ucis.iter().position(|e| e == &clean) {
            let san = p
                .expected_sans
                .get(idx)
                .cloned()
                .unwrap_or_else(|| clean.clone());
            let first_try = !self.missed_current;
            self.answered_current = true;
            self.revealed_current = false;
            self.played_idx = Some(idx);
            self.showing_after = true;
            if first_try {
                self.session_attempts += 1;
                self.session_correct += 1;
            }
            let alts = if p.expected_sans.len() > 1 {
                format!("Accepted lines: {}", p.expected_sans.join(", "))
            } else if first_try {
                "Streak incremented and saved.".into()
            } else {
                "Solved after retry — will resurface until recalled cleanly.".into()
            };
            self.feedback = Some(DrillFeedback {
                correct: true,
                revealed: false,
                headline: format!("Correct · {san}"),
                detail: alts,
                comment: p.comment.clone(),
            });
            DrillStepOutcome::Correct {
                chapter_id: self.chapter_id,
                line_id: p.line_id,
                revision: self.revision,
                node: p.parent_node as u64,
                first_try,
                is_capture: san.contains('x'),
            }
        } else {
            let first_miss = !self.missed_current;
            self.missed_current = true;
            self.hint_shown = true;
            if first_miss {
                self.session_attempts += 1;
            }
            let piece_hint = p
                .expected_ucis
                .first()
                .and_then(|u| u.get(0..2))
                .map(|sq| format!("Try moving the piece on {sq}, or press Reveal."))
                .unwrap_or_else(|| "Try another move, or press Reveal.".into());
            self.feedback = Some(DrillFeedback {
                correct: false,
                revealed: false,
                headline: "Not in your repertoire line".into(),
                detail: piece_hint,
                comment: String::new(),
            });
            DrillStepOutcome::Wrong {
                chapter_id: self.chapter_id,
                line_id: p.line_id,
                revision: self.revision,
                node: p.parent_node as u64,
                first_miss,
            }
        }
    }

    pub fn reveal(&mut self) -> Option<(i64, String, u64, u64, bool)> {
        let p = self.prompts.get(self.cursor).cloned()?;
        if self.answered_current || self.revealed_current {
            return None;
        }
        let first_miss = !self.missed_current;
        self.missed_current = true;
        self.hint_shown = true;
        self.revealed_current = true;
        if first_miss {
            self.session_attempts += 1;
        }
        let answer = p.expected_sans.join(" / ");
        self.feedback = Some(DrillFeedback {
            correct: false,
            revealed: true,
            headline: format!("Repertoire move: {answer}"),
            detail: "Play it on the board to continue (marked for review).".into(),
            comment: p.comment.clone(),
        });
        Some((
            self.chapter_id,
            p.line_id,
            self.revision,
            p.parent_node as u64,
            first_miss,
        ))
    }

    pub fn advance(&mut self) {
        self.advance_keeping_feedback();
        self.feedback = None;
    }

    /// Advances immediately to the next prompt while keeping the last feedback card
    /// visible (so confirmation and any PGN comment remain readable without a
    /// blocking "Next move" button). Returns `Some(is_capture)` when the next prompt
    /// enters via an opponent repertoire move.
    pub fn advance_keeping_feedback(&mut self) -> Option<bool> {
        if self.cursor < self.prompts.len() {
            self.cursor += 1;
        }
        self.missed_current = false;
        self.answered_current = false;
        self.hint_shown = false;
        self.revealed_current = false;
        self.played_idx = None;
        self.showing_after = false;
        self.current()
            .filter(|p| !p.incoming_san.is_empty())
            .map(|p| p.incoming_san.contains('x'))
    }
}

/// Complete state for the Repertoire hub (`Ctrl+4`).
#[derive(Clone, Debug)]
pub struct RepertoireState {
    pub chapters: Vec<SavedChapter>,
    pub progress_by_chapter: BTreeMap<i64, Vec<RepertoireNodeProgress>>,
    pub mastery: BTreeMap<i64, ChapterMastery>,
    pub selected_id: Option<i64>,
    pub selected_line_idx: usize,
    pub parsed_lines: Vec<Game>,
    pub current_node: usize,
    pub board_state: BoardState,
    pub interaction: BoardInteraction,
    pub orientation: Orientation,
    pub drill: Option<DrillSession>,
}

impl Default for RepertoireState {
    fn default() -> Self {
        let board_state = chess::board_state(START_FEN).expect("valid START_FEN");
        Self {
            chapters: Vec::new(),
            progress_by_chapter: BTreeMap::new(),
            mastery: BTreeMap::new(),
            selected_id: None,
            selected_line_idx: 0,
            parsed_lines: Vec::new(),
            current_node: 0,
            board_state,
            interaction: BoardInteraction::default(),
            orientation: Orientation::White,
            drill: None,
        }
    }
}

impl RepertoireState {
    pub fn load_all(
        &mut self,
        chapters: Vec<SavedChapter>,
        progress_by_chapter: BTreeMap<i64, Vec<RepertoireNodeProgress>>,
    ) {
        self.mastery.clear();
        for ch in &chapters {
            let games = chess::parse_games(ch.pgn.as_bytes()).unwrap_or_default();
            let prompts = extract_drill_prompts(&games, &ch.side);
            let prog = progress_by_chapter
                .get(&ch.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            self.mastery.insert(
                ch.id,
                compute_mastery(games.len(), &prompts, ch.revision.max(0) as u64, prog),
            );
        }
        self.chapters = chapters;
        self.progress_by_chapter = progress_by_chapter;

        let target = self
            .selected_id
            .filter(|id| self.chapters.iter().any(|c| c.id == *id))
            .or_else(|| self.chapters.first().map(|c| c.id));
        if let Some(id) = target {
            if self.drill.as_ref().is_some_and(|d| d.chapter_id != id) {
                self.drill = None;
            }
            if self.selected_id != Some(id) || self.parsed_lines.is_empty() {
                self.select_chapter(id);
            } else {
                // Re-parse in case the active chapter was edited/updated.
                self.reload_selected_chapter_lines();
            }
        } else {
            self.selected_id = None;
            self.parsed_lines.clear();
            self.current_node = 0;
            self.drill = None;
            self.refresh_board();
        }
    }

    pub fn selected_chapter(&self) -> Option<&SavedChapter> {
        let id = self.selected_id?;
        self.chapters.iter().find(|c| c.id == id)
    }

    pub fn active_game(&self) -> Option<&Game> {
        self.parsed_lines.get(self.selected_line_idx)
    }

    pub fn select_chapter(&mut self, id: i64) {
        self.selected_id = Some(id);
        self.selected_line_idx = 0;
        self.current_node = 0;
        self.drill = None;
        self.reload_selected_chapter_lines();
    }

    fn reload_selected_chapter_lines(&mut self) {
        let Some(ch) = self.selected_chapter().cloned() else {
            self.parsed_lines.clear();
            self.current_node = 0;
            self.refresh_board();
            return;
        };
        self.parsed_lines = chess::parse_games(ch.pgn.as_bytes()).unwrap_or_default();
        if self.selected_line_idx >= self.parsed_lines.len() {
            self.selected_line_idx = 0;
        }
        self.orientation = if ch.side == "black" {
            Orientation::Black
        } else {
            Orientation::White
        };
        if let Some(g) = self.parsed_lines.get(self.selected_line_idx) {
            if self.current_node >= g.nodes.len() {
                self.current_node = 0;
            }
        } else {
            self.current_node = 0;
        }
        self.refresh_board();
    }

    pub fn select_line(&mut self, idx: usize) {
        if idx < self.parsed_lines.len() {
            self.selected_line_idx = idx;
            self.current_node = 0;
            self.drill = None;
            self.refresh_board();
        }
    }

    pub fn select_node(&mut self, node: usize) {
        if let Some(g) = self.active_game()
            && node < g.nodes.len()
        {
            self.current_node = node;
            self.refresh_board();
        }
    }

    pub fn step_prev(&mut self) {
        if let Some(g) = self.active_game()
            && let Some(parent) = g.nodes.get(self.current_node).and_then(|n| n.parent)
        {
            self.current_node = parent;
            self.refresh_board();
        }
    }

    pub fn step_next(&mut self) {
        if let Some(g) = self.active_game()
            && let Some(&child) = g
                .nodes
                .get(self.current_node)
                .and_then(|n| n.children.first())
        {
            self.current_node = child;
            self.refresh_board();
        }
    }

    pub fn step_first(&mut self) {
        self.current_node = 0;
        self.refresh_board();
    }

    pub fn step_last(&mut self) {
        if let Some(g) = self.active_game() {
            let mut cur = self.current_node;
            let mut seen = 0;
            while let Some(&child) = g.nodes.get(cur).and_then(|n| n.children.first()) {
                if child >= g.nodes.len() || seen > g.nodes.len() {
                    break;
                }
                cur = child;
                seen += 1;
            }
            self.current_node = cur;
            self.refresh_board();
        }
    }

    pub fn move_rows(&self) -> Vec<MoveRow> {
        let Some(g) = self.active_game() else {
            return Vec::new();
        };
        build_move_rows(g, &HashMap::new())
    }

    pub fn current_comment(&self) -> String {
        self.active_game()
            .and_then(|g| g.nodes.get(self.current_node))
            .map(|n| crate::moves::visible_comment(&n.comment))
            .unwrap_or_default()
    }

    pub fn current_fen(&self) -> &str {
        if let Some(ref d) = self.drill {
            return d.active_fen();
        }
        self.active_game()
            .and_then(|g| g.nodes.get(self.current_node))
            .map(|n| n.fen.as_str())
            .unwrap_or(START_FEN)
    }

    pub fn start_drill(&mut self, due_only: bool) -> Result<usize, String> {
        let ch = self
            .selected_chapter()
            .cloned()
            .ok_or_else(|| "Select a chapter first.".to_string())?;
        let rev = ch.revision.max(0) as u64;
        let all_prompts = extract_drill_prompts(&self.parsed_lines, &ch.side);
        if all_prompts.is_empty() {
            return Err(format!(
                "No {} moves found to practise in \"{}\".",
                ch.side, ch.title
            ));
        }
        let prog = self
            .progress_by_chapter
            .get(&ch.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let prog_map: HashMap<(&str, u64), &RepertoireNodeProgress> = prog
            .iter()
            .filter(|r| r.revision == rev)
            .map(|r| ((r.line_id.as_str(), r.node), r))
            .collect();

        let mut ranked: Vec<((u8, u64, i64, usize), DrillPrompt)> = all_prompts
            .into_iter()
            .enumerate()
            .filter_map(|(idx, p)| {
                let rec = prog_map.get(&(p.line_id.as_str(), p.parent_node as u64));
                let streak = rec.map(|r| r.consecutive_correct).unwrap_or(0);
                if due_only && streak >= MASTERY_STREAK {
                    return None;
                }
                // Priority: (0 = previously missed / streak 0 with attempts, 1 = unseen, 2 = streak 1, 3 = mastered)
                let bucket = match rec {
                    Some(r) if r.consecutive_correct == 0 && r.attempts > 0 => 0,
                    None => 1,
                    Some(r) if r.consecutive_correct < MASTERY_STREAK => 2,
                    _ => 3,
                };
                let last_ts = rec.map(|r| r.last_practiced).unwrap_or(0);
                Some(((bucket, streak, last_ts, idx), p))
            })
            .collect();

        if ranked.is_empty() {
            return Err(
                "Every move in this chapter is mastered! Use Practise all to review.".into(),
            );
        }
        ranked.sort_by_key(|(k, _)| *k);
        let prompts: Vec<DrillPrompt> = ranked.into_iter().map(|(_, p)| p).collect();
        let count = prompts.len();
        self.orientation = if ch.side == "black" {
            Orientation::Black
        } else {
            Orientation::White
        };
        self.drill = Some(DrillSession {
            chapter_id: ch.id,
            chapter_title: ch.title,
            revision: rev,
            side: ch.side,
            due_only,
            prompts,
            cursor: 0,
            missed_current: false,
            answered_current: false,
            hint_shown: false,
            revealed_current: false,
            played_idx: None,
            feedback: None,
            session_attempts: 0,
            session_correct: 0,
            showing_after: false,
        });
        self.refresh_board();
        Ok(count)
    }

    pub fn stop_drill(&mut self) {
        self.drill = None;
        self.refresh_board();
    }

    pub fn apply_progress_update(&mut self, updated: RepertoireNodeProgress) {
        let entry = self
            .progress_by_chapter
            .entry(updated.chapter_id)
            .or_default();
        if let Some(slot) = entry.iter_mut().find(|r| {
            r.line_id == updated.line_id && r.revision == updated.revision && r.node == updated.node
        }) {
            *slot = updated.clone();
        } else {
            entry.push(updated.clone());
        }
        if let Some(ch) = self.chapters.iter().find(|c| c.id == updated.chapter_id) {
            let games = if self.selected_id == Some(ch.id) {
                self.parsed_lines.clone()
            } else {
                chess::parse_games(ch.pgn.as_bytes()).unwrap_or_default()
            };
            let prompts = extract_drill_prompts(&games, &ch.side);
            let prog = self
                .progress_by_chapter
                .get(&ch.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            self.mastery.insert(
                ch.id,
                compute_mastery(games.len(), &prompts, ch.revision.max(0) as u64, prog),
            );
        }
    }

    pub fn refresh_board(&mut self) {
        let fen = self.current_fen().to_string();
        if let Ok(bs) = chess::board_state(&fen) {
            self.board_state = bs;
        }
        let cursor = self.interaction.cursor;
        self.interaction = BoardInteraction {
            cursor,
            last_move: if let Some(ref d) = self.drill {
                d.active_last_move()
            } else {
                self.active_game()
                    .and_then(|g| g.nodes.get(self.current_node))
                    .and_then(|n| parse_uci_squares(&n.uci))
            },
            ..Default::default()
        };
        if let Some(hint) = self.drill.as_ref().and_then(DrillSession::hint_square) {
            self.interaction.highlights.push(crate::board::Highlight {
                square: hint,
                color: crate::board::AnnotationColor::Yellow,
            });
        }
    }
}

/// Walks all lines and sub-variations iteratively (cycle-safe) to collect every
/// decision node where `side` ("white" | "black") has ≥ 1 repertoire move.
pub fn extract_drill_prompts(games: &[Game], side: &str) -> Vec<DrillPrompt> {
    let want_black = side.eq_ignore_ascii_case("black");
    let mut prompts = Vec::new();
    for (line_index, game) in games.iter().enumerate() {
        if game.nodes.is_empty() {
            continue;
        }
        let line_id = format!("line-{line_index}");
        let line_title = game
            .headers
            .get("Opening")
            .or_else(|| game.headers.get("Event"))
            .filter(|s| !s.is_empty() && *s != "?")
            .cloned()
            .unwrap_or_else(|| format!("Line {}", line_index + 1));
        let mut stack = vec![0usize];
        let mut visited = HashSet::new();
        while let Some(node_id) = stack.pop() {
            if !visited.insert(node_id) {
                continue;
            }
            let Some(node) = game.nodes.get(node_id) else {
                continue;
            };
            let turn_is_black = node.fen.split_whitespace().nth(1) == Some("b");
            let move_number = node
                .fen
                .split_whitespace()
                .nth(5)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1);

            let valid_children: Vec<usize> = node
                .children
                .iter()
                .copied()
                .filter(|&cid| {
                    game.nodes
                        .get(cid)
                        .is_some_and(|c| !c.uci.is_empty() && c.uci != "0000")
                })
                .collect();

            if turn_is_black == want_black && !valid_children.is_empty() {
                let mut expected_ucis = Vec::new();
                let mut expected_sans = Vec::new();
                let mut expected_after = Vec::new();
                for &cid in &valid_children {
                    let c = &game.nodes[cid];
                    let u = c.uci.to_ascii_lowercase();
                    if !expected_ucis.contains(&u) {
                        expected_ucis.push(u);
                        expected_sans.push(c.san.clone());
                        expected_after.push((c.fen.clone(), parse_uci_squares(&c.uci)));
                    }
                }
                let primary_child = valid_children[0];
                let primary = &game.nodes[primary_child];
                prompts.push(DrillPrompt {
                    line_index,
                    line_id: line_id.clone(),
                    line_title: line_title.clone(),
                    parent_node: node_id,
                    fen: node.fen.clone(),
                    move_number,
                    side: if want_black {
                        "black".into()
                    } else {
                        "white".into()
                    },
                    last_move: parse_uci_squares(&node.uci),
                    incoming_san: node.san.clone(),
                    expected_ucis,
                    expected_sans,
                    expected_after,
                    primary_child,
                    comment: crate::moves::visible_comment(&primary.comment),
                    after_fen: primary.fen.clone(),
                    after_last_move: parse_uci_squares(&primary.uci),
                });
            }

            for &cid in valid_children.iter().rev() {
                stack.push(cid);
            }
        }
    }
    prompts
}

pub fn compute_mastery(
    line_count: usize,
    prompts: &[DrillPrompt],
    revision: u64,
    progress: &[RepertoireNodeProgress],
) -> ChapterMastery {
    let map: HashMap<(&str, u64), &RepertoireNodeProgress> = progress
        .iter()
        .filter(|r| r.revision == revision)
        .map(|r| ((r.line_id.as_str(), r.node), r))
        .collect();
    let mut m = ChapterMastery {
        line_count,
        total_prompts: prompts.len(),
        ..Default::default()
    };
    for p in prompts {
        if let Some(rec) = map.get(&(p.line_id.as_str(), p.parent_node as u64)) {
            if rec.attempts > 0 {
                m.seen += 1;
                m.attempts = m.attempts.saturating_add(rec.attempts);
                m.correct = m.correct.saturating_add(rec.correct);
            }
            if rec.consecutive_correct >= MASTERY_STREAK {
                m.mastered += 1;
            }
        }
    }
    m.due = m.total_prompts.saturating_sub(m.mastered);
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_variation_prompts_and_drills_with_cross_run_mastery() {
        let pgn = "1. e4 e5 2. Nf3 Nc6 3. Bb5 (3. Bc4 Bc5) 3... a6 *";
        let ch = SavedChapter {
            id: 1,
            title: "Ruy / Italian".into(),
            side: "white".into(),
            revision: 1,
            pgn: pgn.into(),
        };
        let mut st = RepertoireState::default();
        let mut prog = BTreeMap::new();
        // Node 0 (1. e4) already mastered across prior runs (streak = 2).
        prog.insert(
            1,
            vec![RepertoireNodeProgress {
                chapter_id: 1,
                line_id: "line-0".into(),
                revision: 1,
                node: 0,
                attempts: 2,
                correct: 2,
                consecutive_correct: 2,
                last_practiced: 1_700_000_000,
            }],
        );
        st.load_all(vec![ch], prog);
        let m = st.mastery.get(&1).unwrap();
        assert_eq!(m.total_prompts, 3); // 1. e4, 2. Nf3, 3. Bb5/Bc4
        assert_eq!(m.mastered, 1);
        assert_eq!(m.due, 2);

        // `due_only = true` skips already-mastered 1. e4.
        let count = st.start_drill(true).unwrap();
        assert_eq!(count, 2);

        // Wrong move keeps prompt open & shows hint square.
        let wrong = st.drill.as_mut().unwrap().submit_move("a2a3");
        assert!(matches!(
            wrong,
            DrillStepOutcome::Wrong {
                first_miss: true,
                ..
            }
        ));
        assert!(st.drill.as_ref().unwrap().hint_square().is_some());

        // Solving move completes prompt; auto-advancing preserves feedback & reports opponent reply.
        let ok = st.drill.as_mut().unwrap().submit_move("g1f3");
        assert!(matches!(
            ok,
            DrillStepOutcome::Correct {
                first_try: false,
                ..
            }
        ));
        let opp_reply = st.drill.as_mut().unwrap().advance_keeping_feedback();
        assert_eq!(opp_reply, Some(false)); // 2... Nc6
        assert!(st.drill.as_ref().unwrap().feedback.is_some());

        // Reveal keeps the board playable with an arrow so no Next button is required.
        let rev = st.drill.as_mut().unwrap().reveal();
        assert!(matches!(rev, Some((1, _, 1, _, true))));
        assert!(st.drill.as_ref().unwrap().revealed_arrow().is_some());
        assert!(!st.drill.as_ref().unwrap().answered_current);

        // Both variation choices (Bb5 and Bc4) are accepted, showing the played move's after-FEN.
        let alt = st.drill.as_mut().unwrap().submit_move("f1c4");
        assert!(matches!(
            alt,
            DrillStepOutcome::Correct {
                first_try: false,
                ..
            }
        ));
        assert!(st.drill.as_ref().unwrap().active_fen().contains("2B"));
    }
}
