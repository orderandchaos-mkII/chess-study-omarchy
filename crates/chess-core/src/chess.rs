use pgn_reader::shakmaty::{
    CastlingMode, Chess, EnPassantMode, Position, Role, fen::Fen, san::San, uci::UciMove,
};
use pgn_reader::{RawComment, RawTag, Reader, SanPlus, Skip, Visitor};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Read, ops::ControlFlow};

pub const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

/// Standard classical material values (King returns 0 for material balance).
pub(crate) fn piece_value(role: Role) -> i32 {
    match role {
        Role::Pawn => 1,
        Role::Knight | Role::Bishop => 3,
        Role::Rook => 5,
        Role::Queen => 9,
        Role::King => 0,
    }
}

pub fn position(fen: &str) -> Result<Chess, String> {
    fen.parse::<Fen>()
        .map_err(|e| e.to_string())?
        .into_position(CastlingMode::Standard)
        .map_err(|e| e.to_string())
}

pub fn fen(pos: &Chess) -> String {
    Fen::from_position(pos, EnPassantMode::Legal).to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LegalMove {
    pub uci: String,
    pub san: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BoardState {
    pub fen: String,
    pub turn: String,
    pub legal_moves: Vec<LegalMove>,
    pub check: bool,
    pub checkmate: bool,
    pub stalemate: bool,
    pub insufficient_material: bool,
}

pub fn board_state(fen_text: &str) -> Result<BoardState, String> {
    let pos = position(fen_text)?;
    let legal_moves = pos
        .legal_moves()
        .iter()
        .map(|m| LegalMove {
            uci: UciMove::from_standard(*m).to_string(),
            san: SanPlus::from_move(pos.clone(), *m).to_string(),
        })
        .collect();
    Ok(BoardState {
        fen: fen(&pos),
        turn: if pos.turn().is_white() {
            "white"
        } else {
            "black"
        }
        .into(),
        legal_moves,
        check: pos.is_check(),
        checkmate: pos.is_checkmate(),
        stalemate: pos.is_stalemate(),
        insufficient_material: pos.is_insufficient_material(),
    })
}

pub fn play(fen_text: &str, uci: &str) -> Result<BoardState, String> {
    let mut pos = position(fen_text)?;
    let movement = uci
        .parse::<UciMove>()
        .map_err(|e| e.to_string())?
        .to_move(&pos)
        .map_err(|e| e.to_string())?;
    if !pos.is_legal(movement) {
        return Err("Illegal move".into());
    }
    pos.play_unchecked(movement);
    board_state(&fen(&pos))
}

/// Compatible with the independently checked Python experiment's direct encoding.
pub fn position_key(fen_text: &str) -> Result<Vec<u8>, String> {
    let canonical = fen(&position(fen_text)?);
    let fields: Vec<_> = canonical.split_whitespace().collect();
    let mut key = vec![0; 35];
    for (rank_index, rank) in fields[0].split('/').enumerate() {
        let mut file = 0usize;
        for c in rank.chars() {
            if let Some(n) = c.to_digit(10) {
                file += n as usize;
                continue;
            }
            let code = match c.to_ascii_lowercase() {
                'p' => 1,
                'n' => 2,
                'b' => 3,
                'r' => 4,
                'q' => 5,
                'k' => 6,
                _ => return Err("Invalid piece".into()),
            } + if c.is_ascii_uppercase() { 0 } else { 6 };
            let square = (7 - rank_index) * 8 + file;
            key[square / 2] |= code << ((square % 2) * 4);
            file += 1;
        }
    }
    key[32] = u8::from(fields[1] == "w");
    for (i, c) in ['K', 'Q', 'k', 'q'].iter().enumerate() {
        if fields[2].contains(*c) {
            key[33] |= 1 << i;
        }
    }
    if fields[3] != "-" {
        let b = fields[3].as_bytes();
        key[34] = (b[1] - b'1') * 8 + b[0] - b'a' + 1;
    }
    Ok(key)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Node {
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub fen: String,
    pub uci: String,
    pub san: String,
    pub comment: String,
    pub starting_comment: String,
    pub nags: Vec<u8>,
    pub mainline: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Game {
    pub headers: BTreeMap<String, String>,
    pub nodes: Vec<Node>,
}

impl Game {
    pub fn new(fen_text: &str) -> Result<Self, String> {
        Ok(Self {
            headers: BTreeMap::new(),
            nodes: vec![Node {
                parent: None,
                children: Vec::new(),
                fen: fen(&position(fen_text)?),
                uci: String::new(),
                san: String::new(),
                comment: String::new(),
                starting_comment: String::new(),
                nags: Vec::new(),
                mainline: true,
            }],
        })
    }

    pub fn mainline(&self) -> Vec<usize> {
        if self.nodes.is_empty() {
            return Vec::new();
        }
        let mut visited = vec![false; self.nodes.len()];
        let mut result = Vec::new();
        let mut current = 0usize;
        while current < self.nodes.len() && !visited[current] {
            visited[current] = true;
            result.push(current);
            match self.nodes[current].children.first().copied() {
                Some(child) => current = child,
                None => break,
            }
        }
        result
    }

    pub fn add_move(&mut self, parent: usize, uci: &str) -> Result<usize, String> {
        let node = self.nodes.get(parent).ok_or("Unknown game position")?;
        let pos = position(&node.fen)?;
        let movement = uci
            .parse::<UciMove>()
            .map_err(|e| e.to_string())?
            .to_move(&pos)
            .map_err(|e| e.to_string())?;
        let canonical = UciMove::from_standard(movement).to_string();
        if let Some(existing) = node.children.iter().find(|id| {
            self.nodes
                .get(**id)
                .is_some_and(|child| child.uci == canonical)
        }) {
            return Ok(*existing);
        }
        let san = SanPlus::from_move(pos.clone(), movement).to_string();
        let after = play(&node.fen, &canonical)?;
        let mainline = node.mainline && node.children.is_empty();
        let id = self.nodes.len();
        self.nodes.push(Node {
            parent: Some(parent),
            children: vec![],
            fen: after.fen,
            uci: canonical,
            san,
            comment: String::new(),
            starting_comment: String::new(),
            nags: vec![],
            mainline,
        });
        self.nodes[parent].children.push(id);
        Ok(id)
    }

    pub fn to_pgn(&self) -> String {
        let mut headers = self.headers.clone();
        headers.entry("Result".into()).or_insert("*".into());
        let Some(root) = self.nodes.first() else {
            return "[Result \"*\"]\n\n*\n".into();
        };
        if root.fen != START_FEN {
            headers.insert("SetUp".into(), "1".into());
            headers.insert("FEN".into(), root.fen.clone());
        }
        let mut text = String::new();
        for (name, value) in &headers {
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                continue;
            }
            let escaped = value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace(['\r', '\n'], " ");
            text.push_str(&format!("[{name} \"{escaped}\"]\n"));
        }
        text.push('\n');
        let safe_comment = |c: &str| c.replace('{', "(").replace('}', ")");
        if !root.comment.is_empty() {
            text.push_str(&format!("{{{}}} ", safe_comment(&root.comment)));
        }
        if let Some(&first) = root.children.first() {
            let mut visited = vec![false; self.nodes.len()];
            visited[0] = true;
            self.write_line(first, &mut visited, &mut text);
        }
        let termination = headers
            .get("Result")
            .map(String::as_str)
            .filter(|r| matches!(*r, "1-0" | "0-1" | "1/2-1/2" | "*"))
            .unwrap_or("*");
        text.push_str(termination);
        text.push('\n');
        text
    }

    fn write_line(&self, start: usize, visited: &mut [bool], out: &mut String) {
        enum Frame {
            Node(usize),
            OpenParen,
            CloseParen,
        }
        let safe_comment = |c: &str| c.replace('{', "(").replace('}', ")");
        let mut stack = vec![Frame::Node(start)];
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::OpenParen => out.push('('),
                Frame::CloseParen => out.push_str(") "),
                Frame::Node(current) => {
                    if current >= self.nodes.len() || visited[current] {
                        continue;
                    }
                    visited[current] = true;
                    let node = &self.nodes[current];
                    let Some(parent) = node.parent.and_then(|id| self.nodes.get(id)) else {
                        continue;
                    };
                    let mut fields = parent.fen.split_whitespace();
                    let turn = fields.nth(1).unwrap_or("w");
                    let move_no = fields.nth(3).unwrap_or("1");
                    if !node.starting_comment.is_empty() {
                        out.push_str(&format!("{{{}}} ", safe_comment(&node.starting_comment)));
                    }
                    out.push_str(&format!(
                        "{move_no}{} {} ",
                        if turn == "w" { "." } else { "..." },
                        node.san
                    ));
                    for nag in &node.nags {
                        out.push_str(&format!("${nag} "));
                    }
                    if !node.comment.is_empty() {
                        out.push_str(&format!("{{{}}} ", safe_comment(&node.comment)));
                    }
                    // Push continuation first so sibling variations print before it (LIFO).
                    if let Some(&next) = node.children.first() {
                        stack.push(Frame::Node(next));
                    }
                    if parent.children.first() == Some(&current) {
                        for &alternative in parent.children.iter().skip(1).rev() {
                            if alternative < self.nodes.len() && !visited[alternative] {
                                stack.push(Frame::CloseParen);
                                stack.push(Frame::Node(alternative));
                                stack.push(Frame::OpenParen);
                            }
                        }
                    }
                }
            }
        }
    }
}

const MAX_PGN_TAGS: usize = 256;
const MAX_PGN_TAG_BYTES: usize = 16 * 1024;
const MAX_PGN_NODES: usize = 200_000;
const MAX_PGN_VARIATION_DEPTH: usize = 256;
const MAX_PGN_COMMENT_BYTES: usize = 256 * 1024;

pub struct GameReader;
pub struct ReadingGame {
    game: Game,
    cursor: usize,
    stack: Vec<(usize, String)>,
    pending_comment: String,
    partial_comment: Vec<u8>,
    variation_start: bool,
}

impl Visitor for GameReader {
    type Tags = BTreeMap<String, String>;
    type Movetext = ReadingGame;
    type Output = Result<Game, String>;
    fn begin_tags(&mut self) -> ControlFlow<Self::Output, Self::Tags> {
        ControlFlow::Continue(BTreeMap::new())
    }
    fn tag(
        &mut self,
        tags: &mut Self::Tags,
        name: &[u8],
        value: RawTag<'_>,
    ) -> ControlFlow<Self::Output> {
        if tags.len() >= MAX_PGN_TAGS {
            return ControlFlow::Break(Err("PGN game exceeds maximum tag count".into()));
        }
        if name.len() + value.as_bytes().len() > MAX_PGN_TAG_BYTES {
            return ControlFlow::Break(Err("PGN tag exceeds maximum length".into()));
        }
        let value = match value.decode_utf8() {
            Ok(v) => v.into_owned(),
            Err(e) => return ControlFlow::Break(Err(e.to_string())),
        };
        tags.insert(String::from_utf8_lossy(name).into_owned(), value);
        ControlFlow::Continue(())
    }
    fn begin_movetext(&mut self, tags: Self::Tags) -> ControlFlow<Self::Output, Self::Movetext> {
        if tags
            .get("Variant")
            .is_some_and(|v| v != "Standard" && v != "Chess")
        {
            return ControlFlow::Break(Err("Only orthodox chess is supported".into()));
        }
        let mut game = match Game::new(tags.get("FEN").map(String::as_str).unwrap_or(START_FEN)) {
            Ok(g) => g,
            Err(e) => return ControlFlow::Break(Err(e)),
        };
        game.headers = tags;
        ControlFlow::Continue(ReadingGame {
            game,
            cursor: 0,
            stack: vec![],
            pending_comment: String::new(),
            partial_comment: Vec::new(),
            variation_start: false,
        })
    }
    fn san(&mut self, reading: &mut Self::Movetext, san: SanPlus) -> ControlFlow<Self::Output> {
        if reading.game.nodes.len() >= MAX_PGN_NODES {
            return ControlFlow::Break(Err("PGN game exceeds maximum node count".into()));
        }
        let parent = reading.cursor;
        let parent_node = &reading.game.nodes[parent];
        let mut pos = match position(&parent_node.fen) {
            Ok(p) => p,
            Err(e) => return ControlFlow::Break(Err(e)),
        };
        let (uci, after) = if san.san == San::Null {
            if pos.is_check() {
                return ControlFlow::Break(Err("Null move in check".into()));
            }
            let old = fen(&pos);
            let mut fields: Vec<String> = old.split_whitespace().map(str::to_owned).collect();
            let black = fields[1] == "b";
            fields[1] = if black { "w" } else { "b" }.into();
            fields[3] = "-".into();
            fields[4] = fields[4]
                .parse::<u32>()
                .unwrap_or(0)
                .saturating_add(1)
                .to_string();
            if black {
                fields[5] = fields[5]
                    .parse::<u32>()
                    .unwrap_or(1)
                    .saturating_add(1)
                    .to_string();
            }
            ("0000".into(), fields.join(" "))
        } else {
            let movement = match san.san.to_move(&pos) {
                Ok(m) => m,
                Err(e) => return ControlFlow::Break(Err(e.to_string())),
            };
            let uci = UciMove::from_standard(movement).to_string();
            pos.play_unchecked(movement);
            (uci, fen(&pos))
        };
        let mainline = parent_node.mainline && parent_node.children.is_empty();
        let id = reading.game.nodes.len();
        reading.game.nodes.push(Node {
            parent: Some(parent),
            children: vec![],
            fen: after,
            uci,
            san: san.to_string(),
            comment: String::new(),
            starting_comment: std::mem::take(&mut reading.pending_comment),
            nags: vec![],
            mainline,
        });
        reading.game.nodes[parent].children.push(id);
        reading.cursor = id;
        reading.variation_start = false;
        ControlFlow::Continue(())
    }
    fn begin_variation(&mut self, reading: &mut Self::Movetext) -> ControlFlow<Self::Output, Skip> {
        if reading.stack.len() >= MAX_PGN_VARIATION_DEPTH {
            return ControlFlow::Break(Err("PGN variation nesting exceeds maximum depth".into()));
        }
        let saved_pending = std::mem::take(&mut reading.pending_comment);
        reading.stack.push((reading.cursor, saved_pending));
        reading.cursor = match reading.game.nodes[reading.cursor].parent {
            Some(p) => p,
            None => return ControlFlow::Break(Err("Variation before a move".into())),
        };
        reading.variation_start = true;
        ControlFlow::Continue(Skip(false))
    }
    fn end_variation(&mut self, reading: &mut Self::Movetext) -> ControlFlow<Self::Output> {
        let (cursor, saved_pending) = match reading.stack.pop() {
            Some(entry) => entry,
            None => return ControlFlow::Break(Err("Unmatched variation end".into())),
        };
        reading.cursor = cursor;
        reading.pending_comment = saved_pending;
        reading.variation_start = false;
        ControlFlow::Continue(())
    }
    fn nag(
        &mut self,
        reading: &mut Self::Movetext,
        nag: pgn_reader::Nag,
    ) -> ControlFlow<Self::Output> {
        reading.game.nodes[reading.cursor].nags.push(nag.0);
        ControlFlow::Continue(())
    }
    fn partial_comment(
        &mut self,
        reading: &mut Self::Movetext,
        comment: RawComment<'_>,
    ) -> ControlFlow<Self::Output> {
        if reading
            .partial_comment
            .len()
            .saturating_add(comment.as_bytes().len())
            > MAX_PGN_COMMENT_BYTES
        {
            return ControlFlow::Break(Err("PGN comment exceeds maximum length".into()));
        }
        reading
            .partial_comment
            .extend_from_slice(comment.as_bytes());
        ControlFlow::Continue(())
    }
    fn comment(
        &mut self,
        reading: &mut Self::Movetext,
        comment: RawComment<'_>,
    ) -> ControlFlow<Self::Output> {
        if reading
            .partial_comment
            .len()
            .saturating_add(comment.as_bytes().len())
            > MAX_PGN_COMMENT_BYTES
        {
            return ControlFlow::Break(Err("PGN comment exceeds maximum length".into()));
        }
        reading
            .partial_comment
            .extend_from_slice(comment.as_bytes());
        let bytes = std::mem::take(&mut reading.partial_comment);
        let text = String::from_utf8_lossy(&bytes);
        let dest = if reading.variation_start {
            &mut reading.pending_comment
        } else {
            &mut reading.game.nodes[reading.cursor].comment
        };
        if dest.len().saturating_add(text.len()).saturating_add(1) > MAX_PGN_COMMENT_BYTES {
            return ControlFlow::Break(Err("PGN comment exceeds maximum length".into()));
        }
        if !dest.is_empty() {
            dest.push(' ');
        }
        dest.push_str(&text);
        ControlFlow::Continue(())
    }
    fn end_game(&mut self, reading: Self::Movetext) -> Self::Output {
        if reading.stack.is_empty() {
            Ok(reading.game)
        } else {
            Err("Unclosed variation".into())
        }
    }
    fn outcome(
        &mut self,
        reading: &mut Self::Movetext,
        outcome: pgn_reader::Outcome,
    ) -> ControlFlow<Self::Output> {
        reading
            .game
            .headers
            .insert("Result".into(), outcome.to_string());
        ControlFlow::Continue(())
    }
}

pub fn parse_games(input: impl Read) -> Result<Vec<Game>, String> {
    let mut reader = Reader::new(input);
    let mut games = vec![];
    while let Some(game) = reader
        .read_game(&mut GameReader)
        .map_err(|e| e.to_string())?
    {
        games.push(game?);
    }
    Ok(games)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legal_board_and_special_moves() {
        assert_eq!(board_state(START_FEN).unwrap().legal_moves.len(), 20);
        assert!(play(START_FEN, "e2e5").is_err());
        assert!(play("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1", "e1g1").is_ok());
        assert!(play("4k3/P7/8/8/8/8/8/4K3 w - - 0 1", "a7a8n").is_ok());
    }
    #[test]
    fn parse_export_preserves_nested_variations() {
        let pgn = "[Event \"Branches\"]\n\n1. e4 {Main} (1. d4 d5 (1... Nf6 $1)) e5 2. Nf3 *";
        let first = parse_games(pgn.as_bytes()).unwrap().remove(0);
        let second = parse_games(first.to_pgn().as_bytes()).unwrap().remove(0);
        assert_eq!(
            serde_json::to_value(first).unwrap(),
            serde_json::to_value(second).unwrap()
        );
    }
    #[test]
    fn position_key_keeps_rule_state() {
        assert_eq!(position_key(START_FEN).unwrap().len(), 35);
        assert_ne!(
            position_key("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap(),
            position_key("r3k2r/8/8/8/8/8/8/R3K2R w - - 0 1").unwrap()
        );
    }
    #[test]
    fn malformed_games_do_not_panic_or_loop() {
        let empty = Game {
            headers: BTreeMap::new(),
            nodes: vec![],
        };
        assert!(empty.mainline().is_empty());
        assert_eq!(empty.to_pgn(), "[Result \"*\"]\n\n*\n");
        let mut cyclic = Game::new(START_FEN).unwrap();
        let child = cyclic.add_move(0, "e2e4").unwrap();
        cyclic.nodes[child].children.push(0);
        cyclic.nodes[child].children.push(999);
        cyclic.nodes[child].comment = "nested {brace}".into();
        assert_eq!(cyclic.mainline(), vec![0, 1]);
        let exported = cyclic.to_pgn();
        assert!(exported.contains("{nested (brace)}"));
        assert!(cyclic.add_move(child, "e7e5").is_ok());
    }
    #[test]
    fn iterative_pgn_export_and_canonical_uci_and_comment_isolation() {
        // Canonical UCI deduplication (uppercase promotion / duplicate child).
        let mut promo = Game::new("7k/P7/8/8/8/8/8/K7 w - - 0 1").unwrap();
        let a = promo.add_move(0, "a7a8q").unwrap();
        let b = promo.add_move(0, "a7a8Q").unwrap();
        assert_eq!(a, b);
        assert_eq!(promo.nodes[a].uci, "a7a8q");

        // Termination token is strictly whitelisted on export.
        promo
            .headers
            .insert("Result".into(), "1-0\n[Injected \"x\"]".into());
        assert!(promo.to_pgn().ends_with("*\n"));

        // Variation comment must not leak onto the enclosing mainline move.
        let pgn = b"1. e4 ({var lead} 1. d4 d5) e5 *";
        let parsed = parse_games(&pgn[..]).unwrap().remove(0);
        let main = parsed.mainline();
        assert_eq!(parsed.nodes[main[2]].san, "e5");
        assert!(parsed.nodes[main[2]].comment.is_empty());

        // Deeply nested single-line export (1,000 plies) completes without stack overflow.
        let mut deep = Game::new(START_FEN).unwrap();
        let mut cur = 0;
        let cycle = ["g1f3", "g8f6", "f3g1", "f6g8"];
        for i in 0..1000 {
            cur = deep.add_move(cur, cycle[i % cycle.len()]).unwrap();
        }
        let exported = deep.to_pgn();
        assert!(exported.contains("499. Nf3"));
        assert!(exported.contains("500. Ng1"));
    }
}
