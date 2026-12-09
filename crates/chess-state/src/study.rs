//! Unified Study hub controller (`Moves` | `Explorer` | `Engine` | `Review`)
//! with isolated monotonic generation IDs so async completions never collide.

use crate::{
    BackLink, EngineWorkerState, ExplorerScope, ExplorerSource, GenCounter, StudyTab,
    board::{BoardInteraction, Orientation, PieceColor},
    eval::{EvalScore, ReviewSummary, summarize_review},
    moves::{MoveRow, build_move_rows},
};
use chess_core::{
    chess::{self, BoardState, Game},
    engine::EngineResult,
    lichess::MasterExplorerResult,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChapterSource {
    pub id: i64,
    pub title: String,
    pub side: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StudySource {
    pub id: i64,
    pub title: String,
    pub source_game_id: Option<i64>,
    pub is_draft: bool,
}

pub struct StudyState {
    pub game: Game,
    pub game_id: Option<i64>,
    pub chapter_source: Option<ChapterSource>,
    pub study_source: Option<StudySource>,
    pub linked_study: Option<(i64, String)>,
    pub collection: Option<String>,
    pub current_node: usize,
    pub board_state: BoardState,
    pub orientation: Orientation,
    pub active_tab: StudyTab,
    pub show_eval_bar: bool,
    pub interaction: BoardInteraction,
    pub annotation_color: crate::board::AnnotationColor,
    pub draw_mode: bool,
    pub show_inline_comments: bool,
    pub back_link: Option<BackLink>,

    pub engine_enabled: bool,
    pub multipv: usize,
    pub engine_state: EngineWorkerState,
    pub engine_result: Option<EngineResult>,
    pub rail_eval: Option<EvalScore>,
    pub play_vs_engine: Option<PlayVsEngine>,

    pub explorer_source: ExplorerSource,
    pub explorer_db: Option<String>,
    pub explorer_scope: ExplorerScope,
    pub explorer_variations: bool,
    pub explorer_result: Option<SearchResult>,
    pub master_explorer_result: Option<MasterExplorerResult>,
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
            chapter_source: None,
            study_source: None,
            linked_study: None,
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
            show_inline_comments: true,
            back_link: None,
            engine_enabled: false,
            multipv: 2,
            engine_state: EngineWorkerState::Unset,
            engine_result: None,
            rail_eval: None,
            play_vs_engine: None,
            explorer_source: ExplorerSource::Local,
            explorer_db: None,
            explorer_scope: ExplorerScope::Position,
            explorer_variations: false,
            explorer_result: None,
            master_explorer_result: None,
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

    /// Toggles a move-quality NAG (`1..=6`: `! ? !! ?? !? ?!`) or positional evaluation NAG
    /// (`10, 13..=19`: `= ∞ ⩲ ⩱ ± ∓ +− −+`) on `current_node`. Each category is mutually
    /// exclusive with itself so a move can carry both (e.g. `7. Bb3! ⩲`).
    pub fn toggle_move_nag(&mut self, nag: u8) -> bool {
        if self.current_node == 0 {
            return false;
        }
        let Some(node) = self.game.nodes.get_mut(self.current_node) else {
            return false;
        };
        let is_quality = |n: u8| (1..=6).contains(&n);
        let is_positional = |n: u8| n == 10 || (13..=19).contains(&n);
        let was_present = node.nags.contains(&nag);
        if is_quality(nag) {
            node.nags.retain(|&n| !is_quality(n));
        } else if is_positional(nag) {
            node.nags.retain(|&n| !is_positional(n));
        } else {
            node.nags.retain(|&n| n != nag);
        }
        if !was_present {
            node.nags.push(nag);
            // Keep move quality (`!`, `?`, ...) printed before positional symbol (`±`, `∞`, ...).
            node.nags.sort_by_key(|&n| {
                if is_quality(n) {
                    (0u8, n)
                } else if is_positional(n) {
                    (1u8, n)
                } else {
                    (2u8, n)
                }
            });
        }
        true
    }

    /// Removes the visible human comment on any specific node while preserving PGN tags.
    pub fn clear_node_comment(&mut self, node_id: usize) -> bool {
        let Some(node) = self.game.nodes.get_mut(node_id) else {
            return false;
        };
        if crate::moves::visible_comment(&node.comment).is_empty() {
            return false;
        }
        node.comment = crate::moves::merge_comment_preserving_tags(&node.comment, "");
        true
    }

    /// Removes `[%csl]` / `[%cal]` board marks on any specific node while keeping clocks & notes.
    pub fn clear_node_board_annotations(&mut self, node_id: usize) -> bool {
        let Some(node) = self.game.nodes.get_mut(node_id) else {
            return false;
        };
        if !crate::moves::has_board_annotations(&node.comment) {
            return false;
        }
        node.comment = crate::moves::merge_board_annotations(&node.comment, &[], &[]);
        if self.current_node == node_id {
            self.interaction.highlights.clear();
            self.interaction.arrows.clear();
        }
        true
    }

    /// Recomputes `node.mainline` flags across `self.game` after tree restructuring.
    fn recompute_mainline_flags(&mut self) {
        for n in &mut self.game.nodes {
            n.mainline = false;
        }
        let len = self.game.nodes.len();
        let mut cur = 0usize;
        let mut steps = 0usize;
        while cur < len && steps < len {
            steps += 1;
            self.game.nodes[cur].mainline = true;
            match self.game.nodes[cur].children.first().copied() {
                Some(next) if next < len && !self.game.nodes[next].mainline => cur = next,
                _ => break,
            }
        }
    }

    /// Returns `true` if `node_id` lies inside a non-primary variation branch (can be promoted).
    pub fn can_promote_variation(&self, node_id: usize) -> bool {
        let len = self.game.nodes.len();
        let mut cur = node_id;
        let mut steps = 0usize;
        while cur > 0 && cur < len && steps < len {
            steps += 1;
            let Some(parent) = self.game.nodes[cur].parent else {
                break;
            };
            if parent >= len {
                break;
            }
            if self.game.nodes[parent]
                .children
                .iter()
                .position(|&c| c == cur)
                .is_some_and(|pos| pos > 0)
            {
                return true;
            }
            cur = parent;
        }
        false
    }

    /// Moves the nearest enclosing variation branch of `node_id` up one priority slot.
    /// Returns `true` when an opened saved game's played mainline should be
    /// protected from destructive structural edits (deleting mainline moves,
    /// promoting a sideline into slot 0, or replacing the mainline).
    pub fn is_mainline_locked(&self) -> bool {
        self.game_id.is_some()
    }

    pub fn promote_variation(&mut self, node_id: usize) -> bool {
        let len = self.game.nodes.len();
        let locked = self.is_mainline_locked();
        let mut cur = node_id;
        let mut steps = 0usize;
        while cur > 0 && cur < len && steps < len {
            steps += 1;
            let Some(parent) = self.game.nodes[cur].parent else {
                break;
            };
            if parent >= len {
                break;
            }
            let min_pos = if locked && self.game.nodes[parent].mainline {
                2
            } else {
                1
            };
            if let Some(pos) = self.game.nodes[parent]
                .children
                .iter()
                .position(|&c| c == cur)
                && pos >= min_pos
            {
                self.game.nodes[parent].children.swap(pos, pos - 1);
                self.recompute_mainline_flags();
                return true;
            }
            cur = parent;
        }
        false
    }

    /// Promotes every ancestor branch of `node_id` so the line becomes the game's mainline.
    pub fn make_mainline(&mut self, node_id: usize) -> bool {
        if self.is_mainline_locked() {
            return false;
        }
        let len = self.game.nodes.len();
        let mut cur = node_id;
        let mut steps = 0usize;
        let mut changed = false;
        while cur > 0 && cur < len && steps < len {
            steps += 1;
            let Some(parent) = self.game.nodes[cur].parent else {
                break;
            };
            if parent >= len {
                break;
            }
            if let Some(pos) = self.game.nodes[parent]
                .children
                .iter()
                .position(|&c| c == cur)
                && pos > 0
            {
                let moved = self.game.nodes[parent].children.remove(pos);
                self.game.nodes[parent].children.insert(0, moved);
                changed = true;
            }
            cur = parent;
        }
        if changed {
            self.recompute_mainline_flags();
        }
        changed
    }

    /// Detaches `node_id` and its descendants from its parent without shifting existing
    /// node IDs (preserving review grade indexes). Moves `current_node` to `parent` if it
    /// fell inside the removed subtree.
    pub fn delete_from_node(&mut self, node_id: usize) -> bool {
        let len = self.game.nodes.len();
        if node_id == 0 || node_id >= len {
            return false;
        }
        if self.is_mainline_locked() && self.game.nodes[node_id].mainline {
            return false;
        }
        let Some(parent) = self.game.nodes[node_id].parent else {
            return false;
        };
        if parent >= len {
            return false;
        }
        // Check if current_node is node_id or a descendant of node_id.
        let mut in_deleted = false;
        let mut cur = self.current_node;
        let mut steps = 0usize;
        while cur < len && steps < len {
            steps += 1;
            if cur == node_id {
                in_deleted = true;
                break;
            }
            match self.game.nodes[cur].parent {
                Some(p) if cur > 0 => cur = p,
                _ => break,
            }
        }
        let before = self.game.nodes[parent].children.len();
        self.game.nodes[parent].children.retain(|&c| c != node_id);
        if self.game.nodes[parent].children.len() == before {
            return false;
        }
        self.game.nodes[node_id].parent = None;
        self.recompute_mainline_flags();
        if in_deleted {
            self.current_node = parent;
            self.refresh_board();
        }
        true
    }

    /// Returns the FEN string for any valid `node_id`.
    pub fn node_fen(&self, node_id: usize) -> Option<&str> {
        self.game.nodes.get(node_id).map(|n| n.fen.as_str())
    }

    /// `Shift+→`: enters the first side variation at `current_node`, or cycles to the next
    /// sibling variation if already at a branch move.
    pub fn enter_variation(&mut self) -> bool {
        if let Some(&alt) = self
            .game
            .nodes
            .get(self.current_node)
            .and_then(|n| n.children.get(1))
        {
            return self.select_node(alt);
        }
        self.cycle_variation(1)
    }

    /// `Shift+←`: exits the nearest enclosing variation back to its branch parent.
    pub fn exit_variation(&mut self) -> bool {
        let len = self.game.nodes.len();
        let mut cur = self.current_node;
        let mut steps = 0usize;
        while cur > 0 && cur < len && steps < len {
            steps += 1;
            let Some(parent) = self.game.nodes[cur].parent else {
                break;
            };
            if parent >= len {
                break;
            }
            if self.game.nodes[parent]
                .children
                .iter()
                .position(|&c| c == cur)
                .is_some_and(|pos| pos > 0)
            {
                return self.select_node(parent);
            }
            cur = parent;
        }
        false
    }

    /// Captures and classical material imbalance at `current_node`.
    pub fn material_balance(&self) -> crate::board::MaterialBalance {
        crate::board::MaterialBalance::from_fen(self.current_fen())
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

    /// Resolves already-present node IDs along `pv` starting from `pre_node` without
    /// mutating the game tree.
    pub fn existing_pv_nodes(
        &self,
        pre_node: usize,
        pv: &[String],
        max_plies: usize,
    ) -> Vec<usize> {
        let mut cursor = pre_node;
        let mut ids = Vec::new();
        for uci in pv.iter().take(max_plies) {
            let Some(node) = self.game.nodes.get(cursor) else {
                break;
            };
            let Some(&next) = node.children.iter().find(|&&cid| {
                self.game
                    .nodes
                    .get(cid)
                    .is_some_and(|child| child.uci.eq_ignore_ascii_case(uci))
            }) else {
                break;
            };
            ids.push(next);
            cursor = next;
        }
        ids
    }

    /// Steps through a Review Key Moment on repeated clicks:
    /// - When `start_in_pv` is `false` (clicking the main card): first click jumps to
    ///   `moment_node`; subsequent clicks step through `pv[0]`, `pv[1]`, ... from
    ///   `pv_root`, then wrap back to `moment_node`.
    /// - When `start_in_pv` is `true` (clicking a continuation line directly): jumps
    ///   straight into `pv[0]` (or `pv[1]` if `current_node == pv[0]`) and steps
    ///   forward through the continuation on each click, wrapping back to `pv[0]`.
    ///
    /// Returns `true` if new variation nodes were added to `self.game`.
    pub fn step_review_moment(
        &mut self,
        moment_node: usize,
        pv_root: usize,
        pv: &[String],
        max_plies: usize,
        start_in_pv: bool,
    ) -> bool {
        let before_len = self.game.nodes.len();
        let existing = self.existing_pv_nodes(pv_root, pv, max_plies);
        let cur_pv_idx = existing.iter().position(|&id| id == self.current_node);

        if !start_in_pv && self.current_node != moment_node && cur_pv_idx.is_none() {
            self.select_node(moment_node);
            return false;
        }

        if pv.is_empty() {
            self.select_node(moment_node);
            return false;
        }

        let mut cursor = pv_root;
        let mut pv_nodes = Vec::new();
        for uci in pv.iter().take(max_plies) {
            let Ok(next) = self.game.add_move(cursor, uci) else {
                break;
            };
            pv_nodes.push(next);
            cursor = next;
        }
        let added = self.game.nodes.len() > before_len;

        let target = if pv_nodes.is_empty() {
            moment_node
        } else if let Some(idx) = pv_nodes.iter().position(|&id| id == self.current_node) {
            if idx + 1 < pv_nodes.len() {
                pv_nodes[idx + 1]
            } else if start_in_pv {
                pv_nodes[0]
            } else {
                moment_node
            }
        } else {
            pv_nodes[0]
        };

        self.select_node(target);
        added
    }

    pub fn new_board(&mut self) {
        self.game = Game::new(chess::START_FEN).expect("valid start FEN");
        self.game_id = None;
        self.chapter_source = None;
        self.study_source = None;
        self.linked_study = None;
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
        self.chapter_source = None;
        self.study_source = None;
        self.linked_study = None;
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
        self.chapter_source = None;
        self.study_source = None;
        self.linked_study = None;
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

    pub fn load_study(
        &mut self,
        source: StudySource,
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
        self.game_id = None;
        self.chapter_source = None;
        self.study_source = Some(source);
        self.linked_study = None;
        self.collection = None;
        self.current_node = clamped;
        self.personal_record = None;
        self.explorer_error = None;
        self.play_vs_engine = None;
        self.back_link = back_link;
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

    pub fn apply_master_explorer_result(
        &mut self,
        generation: u64,
        result: Result<MasterExplorerResult, String>,
    ) -> bool {
        if !self.explorer_gen.is_current(generation) {
            return false;
        }
        match result {
            Ok(data) => {
                self.master_explorer_result = Some(data);
                self.explorer_error = None;
            }
            Err(err) => {
                self.master_explorer_result = None;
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
    fn step_review_moment_advances_through_best_pv_and_wraps() {
        let mut st = StudyState::default();
        let e4 = st.play_uci("e2e4").unwrap();
        let e5 = st.play_uci("e7e5").unwrap();
        let a3 = st.play_uci("a2a3").unwrap(); // blunder from e5
        st.select_node(e4);

        let pv = vec![
            "g1f3".to_string(),
            "b8c6".to_string(),
            "f1b5".to_string(),
        ];

        // Click 1 on card: jumps to the blunder move without adding variation yet.
        assert!(!st.step_review_moment(a3, e5, &pv, 6, false));
        assert_eq!(st.current_node, a3);

        // Click 2 on card: adds PV variation from e5 and shows pv[0] (Nf3).
        assert!(st.step_review_moment(a3, e5, &pv, 6, false));
        let nodes = st.existing_pv_nodes(e5, &pv, 6);
        assert_eq!(nodes.len(), 3);
        assert_eq!(st.current_node, nodes[0]);

        // Click 3 & 4: steps through pv[1] (Nc6) and pv[2] (Bb5).
        assert!(!st.step_review_moment(a3, e5, &pv, 6, false));
        assert_eq!(st.current_node, nodes[1]);
        assert!(!st.step_review_moment(a3, e5, &pv, 6, false));
        assert_eq!(st.current_node, nodes[2]);

        // Click 5: wraps cleanly back to the blunder (a3).
        assert!(!st.step_review_moment(a3, e5, &pv, 6, false));
        assert_eq!(st.current_node, a3);

        // Direct click on PV line jumps straight to pv[0] and wraps to pv[0] at end.
        assert!(!st.step_review_moment(a3, e5, &pv, 6, true));
        assert_eq!(st.current_node, nodes[0]);
    }

    #[test]
    fn opened_game_locks_mainline_while_allowing_variation_edits() {
        let mut st = StudyState::default();
        let e4 = st.play_uci("e2e4").unwrap();
        let e5 = st.play_uci("e7e5").unwrap();
        st.select_node(e4);
        let c5 = st.play_uci("c7c5").unwrap();
        st.select_node(e4);
        let e6 = st.play_uci("e7e6").unwrap();

        // Simulate an opened saved game.
        st.game_id = Some(42);
        assert!(st.is_mainline_locked());

        // Mainline deletion and replacement are blocked.
        assert!(!st.delete_from_node(e5));
        assert!(!st.make_mainline(c5));
        assert!(!st.promote_variation(c5)); // slot 1 cannot displace mainline slot 0
        assert_eq!(st.game.nodes[e4].children, vec![e5, c5, e6]);

        // Reordering among sidelines (slot 2 -> slot 1) and deleting sidelines still work.
        assert!(st.promote_variation(e6));
        assert_eq!(st.game.nodes[e4].children, vec![e5, e6, c5]);
        assert!(st.delete_from_node(c5));
        assert_eq!(st.game.nodes[e4].children, vec![e5, e6]);

        // Blank board / scratch study has no mainline lock.
        st.game_id = None;
        assert!(!st.is_mainline_locked());
        assert!(st.make_mainline(e6));
        assert_eq!(st.game.nodes[e4].children[0], e6);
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

    #[test]
    fn variation_promote_mainline_delete_and_positional_nags() {
        let g = chess::parse_games(&b"1. e4 e5 (1... c5 2. Nf3) (1... e6 2. d4) 2. Nf3 *"[..])
            .unwrap()
            .remove(0);
        let mut st = StudyState::default();
        st.load_game(None, None, g, 0, None, None);

        // Find 1... e6 branch (index 2 in 1. e4's children) and its child 2. d4.
        let e4_id = st.game.nodes[0].children[0];
        let e6_id = st.game.nodes[e4_id].children[2];
        let d4_id = st.game.nodes[e6_id].children[0];
        assert!(st.can_promote_variation(d4_id));
        assert!(!st.can_promote_variation(e4_id));

        // Promote from deep inside (2. d4) moves 1... e6 up from slot 2 to slot 1.
        assert!(st.promote_variation(d4_id));
        assert_eq!(st.game.nodes[e4_id].children[1], e6_id);

        // Make mainline moves 1... e6 to slot 0 and updates `mainline` flags.
        assert!(st.make_mainline(d4_id));
        assert_eq!(st.game.nodes[e4_id].children[0], e6_id);
        assert!(st.game.nodes[e6_id].mainline);
        assert!(st.game.nodes[d4_id].mainline);

        // Enter / exit variation jumps cleanly via Shift+Right / Shift+Left helpers.
        assert!(st.select_node(e4_id));
        assert!(st.enter_variation());
        assert_ne!(st.current_node, e6_id);
        assert!(st.exit_variation());
        assert_eq!(st.current_node, e4_id);

        // Quality + positional NAGs coexist and stay ordered (`!⩲`).
        assert!(st.toggle_move_nag(14)); // ⩲
        assert!(st.toggle_move_nag(1)); // !
        assert_eq!(st.current_nags(), &[1, 14]);
        assert!(st.toggle_move_nag(16)); // replaces ⩲ with ±
        assert_eq!(st.current_nags(), &[1, 16]);
        assert!(st.toggle_move_nag(16)); // toggles ± off
        assert_eq!(st.current_nags(), &[1]);

        // Deleting an active subtree retreats current_node to parent safely.
        assert!(st.select_node(d4_id));
        assert!(st.delete_from_node(e6_id));
        assert_eq!(st.current_node, e4_id);
        assert!(!st.game.nodes[e4_id].children.contains(&e6_id));
    }
}
