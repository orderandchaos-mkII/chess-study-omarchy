//! Unified Study hub controller (`Moves` | `Explorer` | `Engine` | `Review`)
//! with isolated monotonic generation IDs so async completions never collide.

use crate::{
    BackLink, EngineWorkerState, ExplorerScope, GenCounter, StudyTab,
    board::{BoardInteraction, Orientation, PieceColor},
    eval::{EvalScore, ReviewSummary, summarize_review},
    moves::{MoveRow, build_move_rows},
};
use chess_core::{
    chess::{self, BoardState, Game},
    engine::EngineResult,
    openings::{self, OpeningRef},
    store::SearchResult,
};
use serde_json::Value as Json;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayVsEngine {
    pub human_side: PieceColor,
    pub elo: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerBanner {
    pub name: String,
    pub elo: Option<String>,
    pub side: PieceColor,
}

pub struct StudyState {
    pub game: Game,
    pub game_id: Option<i64>,
    pub collection: Option<String>,
    pub current_node: usize,
    pub board_state: BoardState,
    pub orientation: Orientation,
    pub active_tab: StudyTab,
    pub show_eval_bar: bool,
    pub interaction: BoardInteraction,
    pub annotation_color: crate::board::AnnotationColor,
    pub draw_mode: bool,
    pub back_link: Option<BackLink>,

    pub engine_enabled: bool,
    pub multipv: usize,
    pub engine_state: EngineWorkerState,
    pub engine_result: Option<EngineResult>,
    pub rail_eval: Option<EvalScore>,
    pub play_vs_engine: Option<PlayVsEngine>,

    pub explorer_db: Option<String>,
    pub explorer_scope: ExplorerScope,
    pub explorer_variations: bool,
    pub explorer_result: Option<SearchResult>,
    pub explorer_error: Option<String>,

    pub review_json: Option<Json>,
    pub review_summary: Option<ReviewSummary>,
    pub personal_record: Option<String>,

    pub engine_gen: GenCounter,
    pub eval_gen: GenCounter,
    pub explorer_gen: GenCounter,
    pub play_gen: GenCounter,
}

impl Default for StudyState {
    fn default() -> Self {
        let game = Game::new(chess::START_FEN).expect("valid start FEN");
        let board_state = chess::board_state(chess::START_FEN).expect("valid start board");
        Self {
            game,
            game_id: None,
            collection: None,
            current_node: 0,
            board_state,
            orientation: Orientation::White,
            active_tab: StudyTab::Moves,
            show_eval_bar: true,
            interaction: BoardInteraction {
                preserve_annotations: true,
                ..BoardInteraction::default()
            },
            annotation_color: crate::board::AnnotationColor::Green,
            draw_mode: false,
            back_link: None,
            engine_enabled: false,
            multipv: 2,
            engine_state: EngineWorkerState::Unset,
            engine_result: None,
            rail_eval: None,
            play_vs_engine: None,
            explorer_db: None,
            explorer_scope: ExplorerScope::Position,
            explorer_variations: false,
            explorer_result: None,
            explorer_error: None,
            review_json: None,
            review_summary: None,
            personal_record: None,
            engine_gen: GenCounter::default(),
            eval_gen: GenCounter::default(),
            explorer_gen: GenCounter::default(),
            play_gen: GenCounter::default(),
        }
    }
}

impl StudyState {
    pub fn current_fen(&self) -> &str {
        self.game
            .nodes
            .get(self.current_node)
            .map(|n| n.fen.as_str())
            .unwrap_or(chess::START_FEN)
    }

    pub fn current_comment(&self) -> String {
        self.game
            .nodes
            .get(self.current_node)
            .map(|n| crate::moves::visible_comment(&n.comment))
            .unwrap_or_default()
    }

    pub fn set_current_comment(&mut self, text: String) {
        if let Some(node) = self.game.nodes.get_mut(self.current_node) {
            node.comment = crate::moves::merge_comment_preserving_tags(&node.comment, &text);
        }
    }

    pub fn clear_current_comment(&mut self) -> bool {
        if self.current_comment().trim().is_empty() {
            return false;
        }
        self.set_current_comment(String::new());
        true
    }

    pub fn set_current_board_annotations(
        &mut self,
        highlights: Vec<crate::board::Highlight>,
        arrows: Vec<crate::board::Arrow>,
    ) {
        if let Some(node) = self.game.nodes.get_mut(self.current_node) {
            node.comment =
                crate::moves::merge_board_annotations(&node.comment, &highlights, &arrows);
        }
        self.interaction.highlights = highlights;
        self.interaction.arrows = arrows;
    }

    pub fn clear_current_board_annotations(&mut self) -> bool {
        if self.interaction.highlights.is_empty() && self.interaction.arrows.is_empty() {
            return false;
        }
        self.set_current_board_annotations(Vec::new(), Vec::new());
        true
    }

    pub fn current_board_mark_count(&self) -> usize {
        self.interaction.highlights.len() + self.interaction.arrows.len()
    }

    pub fn current_nags(&self) -> &[u8] {
        self.game
            .nodes
            .get(self.current_node)
            .map(|n| n.nags.as_slice())
            .unwrap_or(&[])
    }

    /// Toggles a standard move quality NAG (`1..=6`: `! ? !! ?? !? ?!`) on `current_node`.
    /// Replaces any mutually exclusive move-quality glyph; clicking the active glyph removes it.
    pub fn toggle_move_nag(&mut self, nag: u8) -> bool {
        if self.current_node == 0 {
            return false;
        }
        let Some(node) = self.game.nodes.get_mut(self.current_node) else {
            return false;
        };
        let was_present = node.nags.contains(&nag);
        if (1..=6).contains(&nag) {
            node.nags.retain(|n| !(1..=6).contains(n));
        } else {
            node.nags.retain(|&n| n != nag);
        }
        if !was_present {
            node.nags.push(nag);
        }
        true
    }

    /// Human label for the active node (e.g. `"7. Bb3"`, `"10… Re8"`, or `"Start"`).
    pub fn current_move_label(&self) -> String {
        if self.current_node == 0 {
            return "Start".into();
        }
        chess_core::game_phase::move_label(&self.game, self.current_node)
    }

    /// Returns both players' clocks at `current_node` if the game carries `[%clk ...]` tags.
    pub fn current_clocks(&self) -> Option<crate::moves::NodeClocks> {
        crate::moves::clocks_at_node(&self.game, self.current_node)
    }

    /// Returns `(top, bottom)` player headers honoring the current board flip.
    pub fn player_banners(&self) -> (PlayerBanner, PlayerBanner) {
        let header = |k: &str, fallback: &str| {
            self.game
                .headers
                .get(k)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && *s != "?")
                .unwrap_or(fallback)
                .to_string()
        };
        let elo = |k: &str| {
            self.game
                .headers
                .get(k)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && *s != "?")
                .map(ToOwned::to_owned)
        };
        let white = PlayerBanner {
            name: header("White", "White"),
            elo: elo("WhiteElo"),
            side: PieceColor::White,
        };
        let black = PlayerBanner {
            name: header("Black", "Black"),
            elo: elo("BlackElo"),
            side: PieceColor::Black,
        };
        match self.orientation {
            Orientation::White => (black, white),
            Orientation::Black => (white, black),
        }
    }

    pub fn result_tag(&self) -> &str {
        self.game
            .headers
            .get("Result")
            .map(String::as_str)
            .filter(|r| !r.is_empty())
            .unwrap_or("*")
    }

    /// Walks from the current node back to root looking for the most specific
    /// opening reference match in the embedded ECO table.
    pub fn current_opening(&self) -> Option<OpeningRef> {
        let mut cur = Some(self.current_node);
        let mut steps = 0usize;
        while let Some(id) = cur
            && steps < self.game.nodes.len()
        {
            steps += 1;
            let node = self.game.nodes.get(id)?;
            if let Some(found) = openings::lookup(&node.fen) {
                return Some(found);
            }
            cur = node.parent;
        }
        None
    }

    pub fn header_opening_label(&self) -> Option<String> {
        if let Some(found) = self.current_opening() {
            return Some(if found.eco.is_empty() {
                found.name.to_string()
            } else {
                format!("{} {}", found.eco, found.name)
            });
        }
        let eco = self
            .game
            .headers
            .get("ECO")
            .map(String::as_str)
            .unwrap_or("")
            .trim();
        let eco = if eco == "?" { "" } else { eco };
        let name = self
            .game
            .headers
            .get("Opening")
            .map(String::as_str)
            .unwrap_or("")
            .trim();
        let name = if name == "?" { "" } else { name };
        match (eco.is_empty(), name.is_empty()) {
            (false, false) => Some(format!("{eco} {name}")),
            (true, false) => Some(name.to_string()),
            (false, true) => Some(eco.to_string()),
            (true, true) => None,
        }
    }

    /// Returns `(initial_fen, moves_uci)` from root `0` down to `current_node`
    /// so UCI engines see accurate repetition & 50-move history.
    pub fn uci_history(&self) -> (String, Vec<String>) {
        let initial = self
            .game
            .nodes
            .first()
            .map(|n| n.fen.clone())
            .unwrap_or_else(|| chess::START_FEN.to_string());
        let mut rev = Vec::new();
        let mut cur = self.current_node;
        let mut visited = 0usize;
        while cur != 0 && visited < self.game.nodes.len() {
            visited += 1;
            let Some(node) = self.game.nodes.get(cur) else {
                break;
            };
            if !node.uci.is_empty() {
                rev.push(node.uci.clone());
            }
            match node.parent {
                Some(parent) => cur = parent,
                None => break,
            }
        }
        rev.reverse();
        (initial, rev)
    }

    pub fn move_rows(&self) -> Vec<MoveRow> {
        if let Some(summary) = &self.review_summary {
            build_move_rows(&self.game, &summary.grades_by_node)
        } else {
            build_move_rows(&self.game, &HashMap::new())
        }
    }

    pub fn displayed_eval(&self) -> Option<EvalScore> {
        if let Some(ref res) = self.engine_result {
            return Some(EvalScore::from_turn_score(
                res.score_cp,
                res.mate,
                &self.board_state.turn,
            ));
        }
        if let Some(eval) = self.rail_eval {
            return Some(eval);
        }
        self.review_summary
            .as_ref()
            .and_then(|s| s.evals_by_node.get(&self.current_node).copied())
    }

    fn refresh_board(&mut self) {
        let fen = self.current_fen().to_string();
        if let Ok(state) = chess::board_state(&fen) {
            self.board_state = state;
        }
        let last_uci = self
            .game
            .nodes
            .get(self.current_node)
            .filter(|n| !n.uci.is_empty())
            .map(|n| n.uci.clone());
        self.interaction.reset_for_position(last_uci.as_deref());
        self.interaction.preserve_annotations = true;
        if let Some(node) = self.game.nodes.get(self.current_node) {
            let (highlights, arrows) = crate::moves::parse_board_annotations(&node.comment);
            self.interaction.highlights = highlights;
            self.interaction.arrows = arrows;
        }
        self.engine_gen.bump();
        self.eval_gen.bump();
        self.explorer_gen.bump();
        self.play_gen.bump();
        self.engine_result = None;
        self.engine_state = EngineWorkerState::Idle;
        self.rail_eval = None;
    }

    pub fn select_node(&mut self, node_id: usize) -> bool {
        if node_id >= self.game.nodes.len() || node_id == self.current_node {
            return false;
        }
        self.current_node = node_id;
        self.refresh_board();
        true
    }

    pub fn step_prev(&mut self) -> bool {
        if let Some(parent) = self
            .game
            .nodes
            .get(self.current_node)
            .and_then(|n| n.parent)
        {
            self.select_node(parent)
        } else {
            false
        }
    }

    pub fn step_next(&mut self) -> bool {
        if let Some(&child) = self
            .game
            .nodes
            .get(self.current_node)
            .and_then(|n| n.children.first())
        {
            self.select_node(child)
        } else {
            false
        }
    }

    pub fn step_first(&mut self) -> bool {
        self.select_node(0)
    }

    pub fn step_last(&mut self) -> bool {
        let mut cur = self.current_node;
        let mut steps = 0usize;
        while let Some(&child) = self.game.nodes.get(cur).and_then(|n| n.children.first())
            && child < self.game.nodes.len()
            && steps < self.game.nodes.len()
        {
            steps += 1;
            cur = child;
        }
        self.select_node(cur)
    }

    /// Cycles among sibling variations at the current node's parent when a branch exists.
    pub fn cycle_variation(&mut self, delta: isize) -> bool {
        let Some(parent) = self
            .game
            .nodes
            .get(self.current_node)
            .and_then(|n| n.parent)
        else {
            return false;
        };
        let Some(siblings) = self.game.nodes.get(parent).map(|n| &n.children) else {
            return false;
        };
        if siblings.len() < 2 {
            return false;
        }
        let Some(idx) = siblings.iter().position(|&id| id == self.current_node) else {
            return false;
        };
        let len = siblings.len() as isize;
        let next_idx = ((idx as isize) + delta.rem_euclid(len)).rem_euclid(len) as usize;
        self.select_node(siblings[next_idx])
    }

    pub fn play_uci(&mut self, uci: &str) -> Result<usize, String> {
        let child = self.game.add_move(self.current_node, uci)?;
        self.current_node = child;
        self.refresh_board();
        Ok(child)
    }

    /// Appends up to `max_plies` legal UCI moves from a PV line starting at `current_node`,
    /// advancing to the first PV move so the user can step through smoothly.
    pub fn append_pv(&mut self, pv: &[String], max_plies: usize) -> Result<Option<usize>, String> {
        let mut cursor = self.current_node;
        let mut first_added = None;
        for uci in pv.iter().take(max_plies) {
            let Ok(next) = self.game.add_move(cursor, uci) else {
                break;
            };
            if first_added.is_none() {
                first_added = Some(next);
            }
            cursor = next;
        }
        if let Some(first) = first_added {
            self.current_node = first;
            self.refresh_board();
        }
        Ok(first_added)
    }

    pub fn new_board(&mut self) {
        self.game = Game::new(chess::START_FEN).expect("valid start FEN");
        self.game_id = None;
        self.collection = None;
        self.current_node = 0;
        self.review_json = None;
        self.review_summary = None;
        self.personal_record = None;
        self.play_vs_engine = None;
        self.back_link = None;
        self.refresh_board();
    }

    pub fn set_fen(&mut self, fen: &str) -> Result<(), String> {
        let game = Game::new(fen.trim())?;
        self.game = game;
        self.game_id = None;
        self.collection = None;
        self.current_node = 0;
        self.review_json = None;
        self.review_summary = None;
        self.personal_record = None;
        self.play_vs_engine = None;
        self.back_link = None;
        self.explorer_error = None;
        self.refresh_board();
        Ok(())
    }

    pub fn load_game(
        &mut self,
        game_id: Option<i64>,
        collection: Option<String>,
        game: Game,
        target_node: usize,
        saved_review: Option<Json>,
        back_link: Option<BackLink>,
    ) {
        self.review_summary = saved_review
            .as_ref()
            .map(|rev| summarize_review(&game, rev));
        self.review_json = saved_review;
        let clamped = target_node.min(game.nodes.len().saturating_sub(1));
        self.game = game;
        self.game_id = game_id;
        self.collection = collection;
        self.current_node = clamped;
        self.personal_record = None;
        self.explorer_error = None;
        self.play_vs_engine = None;
        self.back_link = back_link;
        if self.review_summary.is_some() {
            self.active_tab = StudyTab::Review;
        }
        self.refresh_board();
    }

    pub fn apply_review(&mut self, game_id: i64, review: Json) -> bool {
        if self.game_id != Some(game_id) {
            return false;
        }
        self.review_summary = Some(summarize_review(&self.game, &review));
        self.review_json = Some(review);
        true
    }

    pub fn apply_engine_result(&mut self, generation: u64, result: EngineResult) -> bool {
        if !self.engine_gen.is_current(generation) {
            return false;
        }
        self.engine_result = Some(result);
        self.engine_state = EngineWorkerState::Idle;
        true
    }

    pub fn apply_rail_eval(&mut self, generation: u64, score: EvalScore) -> bool {
        if !self.eval_gen.is_current(generation) {
            return false;
        }
        self.rail_eval = Some(score);
        true
    }

    pub fn apply_explorer_result(
        &mut self,
        generation: u64,
        result: Result<SearchResult, String>,
    ) -> bool {
        if !self.explorer_gen.is_current(generation) {
            return false;
        }
        match result {
            Ok(data) => {
                self.explorer_result = Some(data);
                self.explorer_error = None;
            }
            Err(err) => {
                self.explorer_result = None;
                self.explorer_error = Some(err);
            }
        }
        true
    }

    pub fn is_engine_turn_to_play(&self) -> bool {
        let Some(mode) = self.play_vs_engine else {
            return false;
        };
        if self.board_state.legal_moves.is_empty() {
            return false;
        }
        let turn_color = if self.board_state.turn == "white" {
            PieceColor::White
        } else {
            PieceColor::Black
        };
        turn_color != mode.human_side
    }

    /// Formats a PV sequence (`["e2e4", "e7e5", ...]`) into readable SAN moves
    /// relative to the current board position.
    pub fn format_pv_san(&self, pv: &[String], max_plies: usize) -> String {
        let Ok(mut scratch) = Game::new(self.current_fen()) else {
            return pv
                .iter()
                .take(max_plies)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
        };
        let mut cursor = 0usize;
        let mut out = Vec::new();
        for uci in pv.iter().take(max_plies) {
            let Ok(next) = scratch.add_move(cursor, uci) else {
                break;
            };
            out.push(chess_core::game_phase::move_label(&scratch, next));
            cursor = next;
        }
        out.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_variations_and_history_stay_consistent() {
        let mut st = StudyState::default();
        let e4 = st.play_uci("e2e4").unwrap();
        let e5 = st.play_uci("e7e5").unwrap();
        assert!(st.step_prev());
        assert_eq!(st.current_node, e4);
        let c5 = st.play_uci("c7c5").unwrap();
        assert_eq!(st.uci_history().1, vec!["e2e4", "c7c5"]);
        assert!(st.cycle_variation(1));
        assert_eq!(st.current_node, e5);
        assert!(st.cycle_variation(-1));
        assert_eq!(st.current_node, c5);
        assert!(st.step_first());
        assert_eq!(st.current_node, 0);
        assert!(st.step_last());
        assert_eq!(st.current_node, e5);
    }

    #[test]
    fn generation_counters_drop_stale_engine_and_rail_updates() {
        let mut st = StudyState::default();
        let g1 = st.engine_gen.bump();
        let g2 = st.engine_gen.bump();
        let dummy = EngineResult {
            best_move: "e2e4".into(),
            san: "e4".into(),
            depth: 12,
            score_cp: Some(35),
            mate: None,
            pv: vec!["e2e4".into()],
            elapsed_ms: 10,
            effective_elo: None,
            variations: vec![],
        };
        assert!(!st.apply_engine_result(g1, dummy.clone()));
        assert!(st.engine_result.is_none());
        assert!(st.apply_engine_result(g2, dummy));
        assert_eq!(st.displayed_eval().unwrap().cp_white, Some(35));

        let r1 = st.eval_gen.bump();
        let r2 = st.eval_gen.bump();
        assert!(!st.apply_rail_eval(
            r1,
            EvalScore {
                cp_white: Some(-100),
                mate_white: None
            }
        ));
        assert!(st.apply_rail_eval(
            r2,
            EvalScore {
                cp_white: Some(80),
                mate_white: None
            }
        ));
    }

    #[test]
    fn opening_lookup_detects_ruy_lopez_classical() {
        let mut st = StudyState::default();
        for uci in ["e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "f8c5"] {
            st.play_uci(uci).unwrap();
        }
        let label = st.header_opening_label().expect("opening detected");
        assert!(label.contains("C64"), "got {label}");
        assert!(label.contains("Ruy Lopez"), "got {label}");
    }
}
