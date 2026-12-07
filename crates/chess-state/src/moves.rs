//! Variation-aware two-column mainline move list layout builder.

use crate::{
    board::{AnnotationColor, Arrow, Highlight, Square},
    eval::MoveGrade,
};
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
    /// True only when the move has a visible human comment (ignoring `[%clk ...]` etc.).
    pub has_comment: bool,
    /// Trimmed visible human comment text (empty when only `[%clk ...]` / `[%csl ...]` exist).
    pub comment: String,
    /// True when the move carries saved `[%csl ...]` highlights or `[%cal ...]` arrows.
    pub has_board_marks: bool,
    /// True when the move lies along the game's primary mainline (`children[0]` from root).
    pub is_mainline: bool,
    /// Remaining clock after this move, in tenths of a second (`deciseconds`).
    pub clock_ds: Option<u32>,
    /// Time spent thinking on this move (accounting for increment), in deciseconds.
    pub spent_ds: Option<u32>,
    /// Normalized think-time ratio (`0..=1000`, mild sqrt curve) for move-list time bars.
    pub spent_permille: u16,
}

/// Snapshot of both players' clocks at a specific node in a game.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeClocks {
    pub white_secs: Option<f64>,
    pub black_secs: Option<f64>,
    pub white_last_spent: Option<f64>,
    pub black_last_spent: Option<f64>,
    pub time_control_label: Option<String>,
}

/// Splits PGN command annotations (`[%clk ...]`, `[%eval ...]`, `[%cal ...]`, etc.)
/// out of a raw comment while preserving ordinary user brackets like `[note]`.
/// Returns `(tags_joined, visible_human_text)`.
pub fn split_comment_tags(raw: &str) -> (String, String) {
    let mut tags = Vec::new();
    let mut visible = String::with_capacity(raw.len());
    let mut rest = raw;

    while let Some(start) = rest.find("[%") {
        visible.push_str(&rest[..start]);
        let after = &rest[start..];
        if let Some(end) = after.find(']') {
            let tag = after[..=end].trim();
            if !tag.is_empty() {
                tags.push(tag.to_string());
            }
            rest = &after[end + 1..];
        } else {
            visible.push_str(after);
            rest = "";
            break;
        }
    }
    visible.push_str(rest);

    let cleaned = collapse_outer_whitespace(&visible);
    (tags.join(" "), cleaned)
}

fn collapse_outer_whitespace(s: &str) -> String {
    let mut out = String::new();
    for line in s.trim().lines() {
        if !out.is_empty() {
            out.push('\n');
        }
        let mut prev_space = false;
        for ch in line.trim().chars() {
            if ch.is_whitespace() {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            } else {
                out.push(ch);
                prev_space = false;
            }
        }
    }
    out
}

/// Returns only the human-readable portion of a PGN node comment (without `[%...]` tags).
pub fn visible_comment(raw: &str) -> String {
    split_comment_tags(raw).1
}

/// Updates the visible human portion of a node comment while keeping any hidden
/// PGN command tags (`[%clk ...]`, `[%csl ...]`, `[%cal ...]`, etc.) intact for analytics and export.
pub fn merge_comment_preserving_tags(existing_raw: &str, new_visible: &str) -> String {
    let (tags, _) = split_comment_tags(existing_raw);
    let note = new_visible.trim();
    match (tags.is_empty(), note.is_empty()) {
        (true, true) => String::new(),
        (true, false) => note.to_string(),
        (false, true) => tags,
        (false, false) => format!("{tags} {note}"),
    }
}

fn extract_tag_list(raw: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let mut rest = raw;
    while let Some(start) = rest.find("[%") {
        let after = &rest[start..];
        if let Some(end) = after.find(']') {
            let tag = after[..=end].trim();
            if !tag.is_empty() {
                tags.push(tag.to_string());
            }
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    tags
}

/// Parses standard PGN `[%csl Ge4,Rd5]` highlights and `[%cal Ge2e4,Rc4f7]` arrows.
pub fn parse_board_annotations(raw: &str) -> (Vec<Highlight>, Vec<Arrow>) {
    let mut highlights: Vec<Highlight> = Vec::new();
    let mut arrows: Vec<Arrow> = Vec::new();

    for tag in extract_tag_list(raw) {
        let inner = tag
            .strip_prefix("[%")
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or("")
            .trim();
        if let Some(body) = inner.strip_prefix("csl").map(str::trim)
            && !body.is_empty()
        {
            for item in body.split(',').map(str::trim) {
                let mut chars = item.chars();
                let Some(color_ch) = chars.next() else {
                    continue;
                };
                let Some(color) = AnnotationColor::from_code(color_ch) else {
                    continue;
                };
                if let Some(square) = Square::from_algebraic(chars.as_str()) {
                    if let Some(existing) = highlights.iter_mut().find(|h| h.square == square) {
                        existing.color = color;
                    } else {
                        highlights.push(Highlight { square, color });
                    }
                }
            }
        } else if let Some(body) = inner.strip_prefix("cal").map(str::trim)
            && !body.is_empty()
        {
            for item in body.split(',').map(str::trim) {
                let mut chars = item.chars();
                let Some(color_ch) = chars.next() else {
                    continue;
                };
                let Some(color) = AnnotationColor::from_code(color_ch) else {
                    continue;
                };
                let coords = chars.as_str();
                if coords.len() == 4
                    && let (Some(from), Some(to)) = (
                        Square::from_algebraic(&coords[0..2]),
                        Square::from_algebraic(&coords[2..4]),
                    )
                    && from != to
                {
                    if let Some(existing) = arrows.iter_mut().find(|a| a.from == from && a.to == to)
                    {
                        existing.color = color;
                    } else {
                        arrows.push(Arrow { from, to, color });
                    }
                }
            }
        }
    }
    (highlights, arrows)
}

/// Replaces `[%csl ...]` / `[%cal ...]` tags inside `existing_raw` while preserving
/// `[%clk ...]`, `[%eval ...]`, and any human comment text.
pub fn merge_board_annotations(
    existing_raw: &str,
    highlights: &[Highlight],
    arrows: &[Arrow],
) -> String {
    let (_, note) = split_comment_tags(existing_raw);
    let mut kept_tags: Vec<String> = extract_tag_list(existing_raw)
        .into_iter()
        .filter(|t| {
            let inner = t
                .strip_prefix("[%")
                .and_then(|s| s.strip_suffix(']'))
                .unwrap_or("")
                .trim();
            let is_csl = inner == "csl"
                || inner
                    .strip_prefix("csl")
                    .is_some_and(|r| r.starts_with(char::is_whitespace));
            let is_cal = inner == "cal"
                || inner
                    .strip_prefix("cal")
                    .is_some_and(|r| r.starts_with(char::is_whitespace));
            !is_csl && !is_cal
        })
        .collect();

    if !highlights.is_empty() {
        let items: Vec<String> = highlights
            .iter()
            .map(|h| format!("{}{}", h.color.code(), h.square.to_algebraic()))
            .collect();
        kept_tags.push(format!("[%csl {}]", items.join(",")));
    }
    if !arrows.is_empty() {
        let items: Vec<String> = arrows
            .iter()
            .map(|a| {
                format!(
                    "{}{}{}",
                    a.color.code(),
                    a.from.to_algebraic(),
                    a.to.to_algebraic()
                )
            })
            .collect();
        kept_tags.push(format!("[%cal {}]", items.join(",")));
    }

    let tags_str = kept_tags.join(" ");
    match (tags_str.is_empty(), note.is_empty()) {
        (true, true) => String::new(),
        (true, false) => note,
        (false, true) => tags_str,
        (false, false) => format!("{tags_str} {note}"),
    }
}

/// Returns `true` if `raw` contains at least one valid `[%csl ...]` or `[%cal ...]` mark.
pub fn has_board_annotations(raw: &str) -> bool {
    let (h, a) = parse_board_annotations(raw);
    !h.is_empty() || !a.is_empty()
}

/// Parses a `[%clk H:MM:SS(.d)]` (or `[%clk MM:SS(.d)]`) tag into seconds.
pub fn parse_clock_secs(comment: &str) -> Option<f64> {
    let inner = comment.split("[%clk").nth(1)?.split(']').next()?.trim();
    let parts: Vec<f64> = inner
        .split(':')
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if !parts.iter().all(|n| n.is_finite() && *n >= 0.0) {
        return None;
    }
    match parts.as_slice() {
        [h, m, s] if *m < 60.0 && *s < 60.0 => Some(h * 3600.0 + m * 60.0 + s),
        [m, s] if *s < 60.0 => Some(m * 60.0 + s),
        _ => None,
    }
}

/// Parses standard PGN `[TimeControl "base"]` or `[TimeControl "base+inc"]` in seconds.
pub fn parse_time_control(game: &Game) -> Option<(f64, f64)> {
    let raw = game.headers.get("TimeControl")?.trim();
    if raw.is_empty() || raw == "-" || raw == "?" || raw.contains('/') {
        return None;
    }
    let mut parts = raw.split('+');
    let base: f64 = parts.next()?.trim().parse().ok()?;
    let inc: f64 = match parts.next() {
        Some(s) => s.trim().parse().ok()?,
        None => 0.0,
    };
    if parts.next().is_some() || !base.is_finite() || !inc.is_finite() || base <= 0.0 || inc < 0.0 {
        return None;
    }
    Some((base, inc))
}

/// Formats `[TimeControl]` concisely for clock tooltips (e.g. `10+0`, `3+2`, `30s+1`).
pub fn format_time_control_label(base: f64, inc: f64) -> String {
    let b = base.round() as u64;
    let i = inc.round() as u64;
    if b >= 60 && b.is_multiple_of(60) {
        format!("{}+{i}", b / 60)
    } else if b >= 60 {
        format!("{}m{}s+{i}", b / 60, b % 60)
    } else {
        format!("{b}s+{i}")
    }
}

/// Formats a remaining clock value in Chess.com digital style:
/// - `>= 1h`: `H:MM:SS`
/// - `20s..1h`: `M:SS`
/// - `< 20s`: `0:SS.d` (tenths for low-time scrambles)
pub fn format_clock_pill(secs: f64) -> String {
    let clamped = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
    if clamped < 20.0 {
        let ds = (clamped * 10.0).floor() as u64;
        let whole = ds / 10;
        let tenth = ds % 10;
        return format!("0:{whole:02}.{tenth}");
    }
    let total = clamped.floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Formats an exact remaining clock value for tooltips (`9:55.6`, `1:05:12`).
pub fn format_clock_exact(secs: f64) -> String {
    let clamped = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
    let ds = (clamped * 10.0).round() as u64;
    let total = ds / 10;
    let tenth = ds % 10;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        if tenth > 0 {
            format!("{h}:{m:02}:{s:02}.{tenth}")
        } else {
            format!("{h}:{m:02}:{s:02}")
        }
    } else if tenth > 0 {
        format!("{m}:{s:02}.{tenth}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Formats per-move think duration for move-list timestamps (`0.1s`, `4.4s`, `14s`, `1m 12s`).
pub fn format_think_time(secs: f64) -> String {
    let clamped = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
    if clamped < 10.0 {
        format!("{clamped:.1}s")
    } else if clamped < 60.0 {
        format!("{:.0}s", clamped)
    } else if clamped < 3600.0 {
        let total = clamped.round() as u64;
        let m = total / 60;
        let s = total % 60;
        if s == 0 {
            format!("{m}m")
        } else {
            format!("{m}m{s:02}s")
        }
    } else {
        let total = clamped.round() as u64;
        format!("{}h{}m", total / 3600, (total % 3600) / 60)
    }
}

/// Returns true if any move in `game` carries a valid `[%clk ...]` tag.
pub fn game_has_clocks(game: &Game) -> bool {
    game.nodes
        .iter()
        .any(|n| parse_clock_secs(&n.comment).is_some())
}

fn compute_spent(
    prev: Option<f64>,
    cur: f64,
    inc: f64,
    from_base_header: bool,
    base: Option<f64>,
) -> Option<f64> {
    let prev = prev?;
    let effective_inc = if from_base_header {
        // Chess.com does not always credit increment on move 1 unless reported above base.
        if base.is_some_and(|b| cur > b) {
            inc
        } else {
            0.0
        }
    } else {
        inc
    };
    Some((prev + effective_inc - cur).max(0.0))
}

fn secs_to_ds(secs: f64) -> u32 {
    (secs.max(0.0) * 10.0).round().min(u32::MAX as f64) as u32
}

/// Computes both players' remaining clocks and last move think times at `node_id`.
/// Returns `None` when the game contains no `[%clk ...]` timestamps.
pub fn clocks_at_node(game: &Game, node_id: usize) -> Option<NodeClocks> {
    if !game_has_clocks(game) || node_id >= game.nodes.len() {
        return None;
    }
    let tc = parse_time_control(game);
    let base = tc.map(|(b, _)| b);
    let inc = tc.map(|(_, i)| i).unwrap_or(0.0);

    // Cycle-safe walk from node_id back to root.
    let mut path = Vec::new();
    let mut cur = node_id;
    let limit = game.nodes.len();
    while cur > 0 && cur < limit && path.len() < limit {
        path.push(cur);
        match game.nodes[cur].parent {
            Some(p) if p < limit => cur = p,
            _ => break,
        }
    }
    path.reverse();

    let mut white_secs = base;
    let mut black_secs = base;
    let mut white_from_base = base.is_some();
    let mut black_from_base = base.is_some();
    let mut white_last_spent = None;
    let mut black_last_spent = None;

    for nid in path {
        let node = &game.nodes[nid];
        let parent_fen = node
            .parent
            .and_then(|p| game.nodes.get(p))
            .map(|p| p.fen.as_str())
            .unwrap_or(&node.fen);
        let (is_black, _) = turn_and_number(parent_fen);
        if let Some(clk) = parse_clock_secs(&node.comment) {
            if is_black {
                black_last_spent = compute_spent(black_secs, clk, inc, black_from_base, base);
                black_secs = Some(clk);
                black_from_base = false;
            } else {
                white_last_spent = compute_spent(white_secs, clk, inc, white_from_base, base);
                white_secs = Some(clk);
                white_from_base = false;
            }
        }
    }

    Some(NodeClocks {
        white_secs,
        black_secs,
        white_last_spent,
        black_last_spent,
        time_control_label: tc.map(|(b, i)| format_time_control_label(b, i)),
    })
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

fn make_token(
    game: &Game,
    node_id: usize,
    grades: &HashMap<usize, MoveGrade>,
    clock_info: &HashMap<usize, (u32, Option<u32>, u16)>,
) -> MoveToken {
    let node = &game.nodes[node_id];
    let parent_fen = node
        .parent
        .and_then(|p| game.nodes.get(p))
        .map(|p| p.fen.as_str())
        .unwrap_or(&node.fen);
    let (is_black, move_number) = turn_and_number(parent_fen);
    let (clock_ds, spent_ds, spent_permille) = match clock_info.get(&node_id).copied() {
        Some((c, s, p)) => (Some(c), s, p),
        None => (None, None, 0),
    };
    let comment = visible_comment(&node.comment);
    MoveToken {
        node_id,
        move_number,
        is_black,
        san: node.san.clone(),
        nags: format_nags(&node.nags),
        grade: grades.get(&node_id).copied(),
        has_comment: !comment.is_empty(),
        comment,
        has_board_marks: has_board_annotations(&node.comment),
        is_mainline: node.mainline,
        clock_ds,
        spent_ds,
        spent_permille,
    }
}

fn compute_mainline_clock_info(game: &Game) -> HashMap<usize, (u32, Option<u32>, u16)> {
    let mut raw: Vec<(usize, u32, Option<f64>)> = Vec::new();
    let tc = parse_time_control(game);
    let base = tc.map(|(b, _)| b);
    let inc = tc.map(|(_, i)| i).unwrap_or(0.0);

    let mut white_prev = base;
    let mut black_prev = base;
    let mut white_from_base = base.is_some();
    let mut black_from_base = base.is_some();
    let mut visited = vec![false; game.nodes.len()];
    if !visited.is_empty() {
        visited[0] = true;
    }
    let mut parent = 0usize;
    let mut max_spent = 0.0_f64;

    while let Some(&child) = game.nodes.get(parent).and_then(|n| n.children.first()) {
        if child >= game.nodes.len() || visited[child] {
            break;
        }
        visited[child] = true;
        let node = &game.nodes[child];
        let parent_fen = game
            .nodes
            .get(parent)
            .map(|p| p.fen.as_str())
            .unwrap_or(&node.fen);
        let (is_black, _) = turn_and_number(parent_fen);
        if let Some(clk) = parse_clock_secs(&node.comment) {
            let spent = if is_black {
                let s = compute_spent(black_prev, clk, inc, black_from_base, base);
                black_prev = Some(clk);
                black_from_base = false;
                s
            } else {
                let s = compute_spent(white_prev, clk, inc, white_from_base, base);
                white_prev = Some(clk);
                white_from_base = false;
                s
            };
            if let Some(s) = spent
                && s > max_spent
            {
                max_spent = s;
            }
            raw.push((child, secs_to_ds(clk), spent));
        }
        parent = child;
    }

    let scale_max = max_spent.max(10.0);
    let mut out = HashMap::with_capacity(raw.len());
    for (nid, clk_ds, spent) in raw {
        let spent_ds = spent.map(secs_to_ds);
        let permille = spent
            .map(|s| ((s / scale_max).clamp(0.0, 1.0).sqrt() * 1000.0).round() as u16)
            .unwrap_or(0);
        out.insert(nid, (clk_ds, spent_ds, permille));
    }
    out
}

/// One mainline move entry for the clickable **Time per move** chart in `Study → Review`.
#[derive(Clone, Debug, PartialEq)]
pub struct MoveTimePoint {
    pub node_id: usize,
    pub move_number: u32,
    pub is_black: bool,
    pub san: String,
    pub spent_secs: f64,
    pub clock_secs: f64,
}

/// Extracts per-move mainline think times (accounting for increment) when `[%clk ...]` tags exist.
pub fn extract_move_times(game: &Game) -> Vec<MoveTimePoint> {
    let info = compute_mainline_clock_info(game);
    if info.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut visited = vec![false; game.nodes.len()];
    if !visited.is_empty() {
        visited[0] = true;
    }
    let mut parent = 0usize;
    while let Some(&child) = game.nodes.get(parent).and_then(|n| n.children.first()) {
        if child >= game.nodes.len() || visited[child] {
            break;
        }
        visited[child] = true;
        if let Some((clk_ds, Some(spent_ds), _)) = info.get(&child).copied() {
            let parent_fen = game
                .nodes
                .get(parent)
                .map(|p| p.fen.as_str())
                .unwrap_or(&game.nodes[child].fen);
            let (is_black, move_number) = turn_and_number(parent_fen);
            out.push(MoveTimePoint {
                node_id: child,
                move_number,
                is_black,
                san: game.nodes[child].san.clone(),
                spent_secs: f64::from(spent_ds) / 10.0,
                clock_secs: f64::from(clk_ds) / 10.0,
            });
        }
        parent = child;
    }
    out
}

fn collect_variation(
    game: &Game,
    start: usize,
    depth: usize,
    grades: &HashMap<usize, MoveGrade>,
    clock_info: &HashMap<usize, (u32, Option<u32>, u16)>,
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
        tokens.push(make_token(game, cur, grades, clock_info));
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
        collect_variation(game, alt, depth + 1, grades, clock_info, visited, out);
    }
}

/// Builds a compact two-column mainline move list with indented side variations.
pub fn build_move_rows(game: &Game, grades: &HashMap<usize, MoveGrade>) -> Vec<MoveRow> {
    if game.nodes.is_empty() {
        return Vec::new();
    }
    let clock_info = compute_mainline_clock_info(game);
    let mut visited = vec![false; game.nodes.len()];
    visited[0] = true;
    let mut rows = Vec::new();
    let mut parent = 0usize;

    while let Some(&first_child) = game.nodes[parent].children.first() {
        if first_child >= game.nodes.len() || visited[first_child] {
            break;
        }
        visited[first_child] = true;
        let first_tok = make_token(game, first_child, grades, &clock_info);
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
                collect_variation(game, alt, 1, grades, &clock_info, &mut visited, &mut rows);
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
                collect_variation(game, alt, 1, grades, &clock_info, &mut visited, &mut rows);
            }
            parent = first_child;
            continue;
        }

        if let Some(&black_child) = game.nodes[first_child].children.first()
            && black_child < game.nodes.len()
            && !visited[black_child]
        {
            visited[black_child] = true;
            let black_tok = make_token(game, black_child, grades, &clock_info);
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
                collect_variation(game, alt, 1, grades, &clock_info, &mut visited, &mut rows);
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

    #[test]
    fn parses_clocks_strips_command_tags_and_preserves_roundtrip() {
        assert_eq!(visible_comment("[%clk 0:09:55.6]"), "");
        assert_eq!(
            visible_comment("[%clk 0:09:55.6] Solid central control [see model]"),
            "Solid central control [see model]"
        );
        assert_eq!(
            merge_comment_preserving_tags("[%clk 0:09:55.6]", "Missed Bxb2"),
            "[%clk 0:09:55.6] Missed Bxb2"
        );
        assert_eq!(
            merge_comment_preserving_tags("[%clk 0:09:55.6] Old note", ""),
            "[%clk 0:09:55.6]"
        );
        assert_eq!(format_clock_pill(595.6), "9:55");
        assert_eq!(format_clock_pill(14.37), "0:14.3");
        assert_eq!(format_clock_pill(3725.0), "1:02:05");
        assert_eq!(format_think_time(4.4), "4.4s");
        assert_eq!(format_think_time(18.2), "18s");
        assert_eq!(format_think_time(72.0), "1m12s");

        let pgn = "[TimeControl \"600\"]\n\n1. e4 {[%clk 0:09:55.6]} 1... e5 {[%clk 0:09:58.0]} 2. Nf3 {[%clk 0:09:30.6] Strong move} *\n";
        let g = chess::parse_games(pgn.as_bytes()).unwrap().remove(0);
        let rows = build_move_rows(&g, &HashMap::new());
        let MoveRow::MainlinePair {
            white: Some(w1),
            black: Some(b1),
            ..
        } = &rows[0]
        else {
            panic!("expected move 1 pair");
        };
        assert!(!w1.has_comment);
        assert!(!b1.has_comment);
        assert_eq!(w1.clock_ds, Some(5956));
        assert_eq!(w1.spent_ds, Some(44));
        assert_eq!(b1.spent_ds, Some(20));

        let MoveRow::MainlinePair {
            white: Some(w2), ..
        } = &rows[1]
        else {
            panic!("expected move 2 pair");
        };
        assert!(w2.has_comment);
        assert_eq!(w2.spent_ds, Some(250));
        assert_eq!(w2.spent_permille, 1000);

        let c_start = clocks_at_node(&g, 0).unwrap();
        assert_eq!(c_start.white_secs, Some(600.0));
        assert_eq!(c_start.black_secs, Some(600.0));
        assert_eq!(c_start.time_control_label.as_deref(), Some("10+0"));

        let c_after = clocks_at_node(&g, 3).unwrap();
        assert!((c_after.white_secs.unwrap() - 570.6).abs() < 1e-6);
        assert!((c_after.white_last_spent.unwrap() - 25.0).abs() < 1e-6);
        assert!((c_after.black_secs.unwrap() - 598.0).abs() < 1e-6);

        // Board annotations `[%csl]` / `[%cal]` round-trip without disturbing `[%clk]` or human notes.
        let e4 = Square::from_algebraic("e4").unwrap();
        let f7 = Square::from_algebraic("f7").unwrap();
        let c4 = Square::from_algebraic("c4").unwrap();
        let merged = merge_board_annotations(
            "[%clk 0:09:55.6] Keep tension",
            &[Highlight {
                square: f7,
                color: AnnotationColor::Red,
            }],
            &[Arrow {
                from: c4,
                to: f7,
                color: AnnotationColor::Green,
            }],
        );
        assert_eq!(
            merged,
            "[%clk 0:09:55.6] [%csl Rf7] [%cal Gc4f7] Keep tension"
        );
        assert_eq!(visible_comment(&merged), "Keep tension");
        let (hls, arrs) = parse_board_annotations(&merged);
        assert_eq!(hls.len(), 1);
        assert_eq!(hls[0].square, f7);
        assert_eq!(hls[0].color, AnnotationColor::Red);
        assert_eq!(arrs.len(), 1);
        assert_eq!(
            (arrs[0].from, arrs[0].to, arrs[0].color),
            (c4, f7, AnnotationColor::Green)
        );
        assert!(has_board_annotations(&merged));

        // Clearing board marks preserves `[%clk]` and human comment.
        let cleared = merge_board_annotations(&merged, &[], &[]);
        assert_eq!(cleared, "[%clk 0:09:55.6] Keep tension");
        assert!(!has_board_annotations(&cleared));
        let _ = e4;
    }
}
