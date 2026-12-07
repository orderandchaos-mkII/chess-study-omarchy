//! Board coordinates, FEN piece decoding, hit-testing, drag state, arrows,
//! promotion prompts, and single-Tab-stop roving keyboard focus.

use chess_core::chess::LegalMove;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PieceColor {
    White,
    Black,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PieceRole {
    Pawn,
    Knight,
    Bishop,
    Rook,
    Queen,
    King,
}

impl PieceRole {
    pub const PROMOTIONS: [Self; 4] = [Self::Queen, Self::Rook, Self::Bishop, Self::Knight];

    pub fn uci_suffix(self) -> char {
        match self {
            Self::Queen => 'q',
            Self::Rook => 'r',
            Self::Bishop => 'b',
            Self::Knight => 'n',
            Self::Pawn => 'p',
            Self::King => 'k',
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Piece {
    pub color: PieceColor,
    pub role: PieceRole,
}

impl Piece {
    pub fn asset_code(self) -> &'static str {
        match (self.color, self.role) {
            (PieceColor::White, PieceRole::Pawn) => "wP",
            (PieceColor::White, PieceRole::Knight) => "wN",
            (PieceColor::White, PieceRole::Bishop) => "wB",
            (PieceColor::White, PieceRole::Rook) => "wR",
            (PieceColor::White, PieceRole::Queen) => "wQ",
            (PieceColor::White, PieceRole::King) => "wK",
            (PieceColor::Black, PieceRole::Pawn) => "bP",
            (PieceColor::Black, PieceRole::Knight) => "bN",
            (PieceColor::Black, PieceRole::Bishop) => "bB",
            (PieceColor::Black, PieceRole::Rook) => "bR",
            (PieceColor::Black, PieceRole::Queen) => "bQ",
            (PieceColor::Black, PieceRole::King) => "bK",
        }
    }

    pub fn from_fen_char(ch: char) -> Option<Self> {
        let color = if ch.is_ascii_uppercase() {
            PieceColor::White
        } else {
            PieceColor::Black
        };
        let role = match ch.to_ascii_lowercase() {
            'p' => PieceRole::Pawn,
            'n' => PieceRole::Knight,
            'b' => PieceRole::Bishop,
            'r' => PieceRole::Rook,
            'q' => PieceRole::Queen,
            'k' => PieceRole::King,
            _ => return None,
        };
        Some(Self { color, role })
    }
}

/// Zero-based chess square (`rank * 8 + file`, where `a1 = 0`, `h8 = 63`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Square(u8);

impl Square {
    pub const E2: Self = Self(12);

    pub fn from_coords(file: u8, rank: u8) -> Option<Self> {
        if file < 8 && rank < 8 {
            Some(Self(rank * 8 + file))
        } else {
            None
        }
    }

    pub fn from_index(idx: usize) -> Option<Self> {
        if idx < 64 {
            Some(Self(idx as u8))
        } else {
            None
        }
    }

    pub fn index(self) -> usize {
        usize::from(self.0)
    }

    pub fn file(self) -> u8 {
        self.0 % 8
    }

    pub fn rank(self) -> u8 {
        self.0 / 8
    }

    pub fn is_light(self) -> bool {
        (self.file() + self.rank()) % 2 == 1
    }

    pub fn file_char(self) -> char {
        (b'a' + self.file()) as char
    }

    pub fn rank_char(self) -> char {
        (b'1' + self.rank()) as char
    }

    pub fn from_algebraic(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        if b.len() != 2 || !(b'a'..=b'h').contains(&b[0]) || !(b'1'..=b'8').contains(&b[1]) {
            return None;
        }
        Self::from_coords(b[0] - b'a', b[1] - b'1')
    }

    pub fn to_algebraic(self) -> String {
        format!("{}{}", self.file_char(), self.rank_char())
    }
}

/// Parses the piece placement field of a FEN string into 64 squares (`a1 = 0`).
pub fn parse_fen_pieces(fen: &str) -> [Option<Piece>; 64] {
    let mut board = [None; 64];
    let Some(placement) = fen.split_whitespace().next() else {
        return board;
    };
    for (rank_from_top, row) in placement.split('/').enumerate() {
        if rank_from_top >= 8 {
            break;
        }
        let rank = 7 - rank_from_top;
        let mut file = 0usize;
        for ch in row.chars() {
            if let Some(empty) = ch.to_digit(10) {
                file += empty as usize;
            } else if let Some(piece) = Piece::from_fen_char(ch) {
                if file < 8 {
                    board[rank * 8 + file] = Some(piece);
                }
                file += 1;
            }
        }
    }
    board
}

pub fn parse_uci_squares(uci: &str) -> Option<(Square, Square)> {
    if !uci.is_ascii() || !(4..=5).contains(&uci.len()) {
        return None;
    }
    Some((
        Square::from_algebraic(&uci[0..2])?,
        Square::from_algebraic(&uci[2..4])?,
    ))
}

pub fn king_square(pieces: &[Option<Piece>; 64], color: PieceColor) -> Option<Square> {
    pieces.iter().enumerate().find_map(|(idx, slot)| {
        (*slot
            == Some(Piece {
                color,
                role: PieceRole::King,
            }))
        .then_some(Square(idx as u8))
    })
}

/// Captured pieces (derived from standard starting material) and true net classical
/// imbalance computed from live board pieces (`Q=9, R=5, B=3, N=3, P=1`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MaterialBalance {
    /// Black pieces captured by White, ordered `[Q, R, B, N, P]`.
    pub white_captured: Vec<PieceRole>,
    /// White pieces captured by Black, ordered `[Q, R, B, N, P]`.
    pub black_captured: Vec<PieceRole>,
    /// Positive when White leads in material; negative when Black leads.
    pub white_advantage: i32,
}

impl MaterialBalance {
    pub fn from_fen(fen: &str) -> Self {
        let pieces = parse_fen_pieces(fen);
        let mut w = [0u8; 5]; // Q, R, B, N, P
        let mut b = [0u8; 5];
        for p in pieces.into_iter().flatten() {
            let idx = match p.role {
                PieceRole::Queen => 0,
                PieceRole::Rook => 1,
                PieceRole::Bishop => 2,
                PieceRole::Knight => 3,
                PieceRole::Pawn => 4,
                PieceRole::King => continue,
            };
            match p.color {
                PieceColor::White => w[idx] = w[idx].saturating_add(1),
                PieceColor::Black => b[idx] = b[idx].saturating_add(1),
            }
        }
        const START: [u8; 5] = [1, 2, 2, 2, 8];
        const ROLES: [PieceRole; 5] = [
            PieceRole::Queen,
            PieceRole::Rook,
            PieceRole::Bishop,
            PieceRole::Knight,
            PieceRole::Pawn,
        ];
        const VALUES: [i32; 5] = [9, 5, 3, 3, 1];

        let mut white_captured = Vec::new();
        let mut black_captured = Vec::new();
        let mut w_score = 0i32;
        let mut b_score = 0i32;
        for i in 0..5 {
            w_score += i32::from(w[i]) * VALUES[i];
            b_score += i32::from(b[i]) * VALUES[i];
            for _ in 0..START[i].saturating_sub(b[i]) {
                white_captured.push(ROLES[i]);
            }
            for _ in 0..START[i].saturating_sub(w[i]) {
                black_captured.push(ROLES[i]);
            }
        }
        Self {
            white_captured,
            black_captured,
            white_advantage: w_score - b_score,
        }
    }

    pub fn captured_for(&self, side: PieceColor) -> &[PieceRole] {
        match side {
            PieceColor::White => &self.white_captured,
            PieceColor::Black => &self.black_captured,
        }
    }

    pub fn advantage_for(&self, side: PieceColor) -> i32 {
        match side {
            PieceColor::White => self.white_advantage.max(0),
            PieceColor::Black => (-self.white_advantage).max(0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Orientation {
    #[default]
    White,
    Black,
}

impl Orientation {
    pub fn flip(self) -> Self {
        match self {
            Self::White => Self::Black,
            Self::Black => Self::White,
        }
    }

    /// Maps a board square to visual `(col, row)` where `(0, 0)` is top-left.
    pub fn square_to_grid(self, sq: Square) -> (u8, u8) {
        match self {
            Self::White => (sq.file(), 7 - sq.rank()),
            Self::Black => (7 - sq.file(), sq.rank()),
        }
    }

    /// Maps visual `(col, row)` (`0..8`, top-left origin) to a board square.
    pub fn grid_to_square(self, col: u8, row: u8) -> Option<Square> {
        if col >= 8 || row >= 8 {
            return None;
        }
        match self {
            Self::White => Square::from_coords(col, 7 - row),
            Self::Black => Square::from_coords(7 - col, row),
        }
    }
}

/// Square board viewport rectangle inside a widget allocation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardGeometry {
    pub origin_x: f64,
    pub origin_y: f64,
    pub size: f64,
    pub square_size: f64,
}

impl BoardGeometry {
    pub fn fit(width: f64, height: f64, margin: f64) -> Self {
        let usable_w = (width - margin * 2.0).max(0.0);
        let usable_h = (height - margin * 2.0).max(0.0);
        let size = usable_w.min(usable_h);
        let origin_x = ((width - size) * 0.5).floor();
        let origin_y = ((height - size) * 0.5).floor();
        Self {
            origin_x,
            origin_y,
            size,
            square_size: size / 8.0,
        }
    }

    pub fn point_to_square(self, x: f64, y: f64, orientation: Orientation) -> Option<Square> {
        if !x.is_finite()
            || !y.is_finite()
            || !self.origin_x.is_finite()
            || !self.origin_y.is_finite()
            || !self.size.is_finite()
            || !self.square_size.is_finite()
            || self.square_size <= 0.0
        {
            return None;
        }
        let rel_x = x - self.origin_x;
        let rel_y = y - self.origin_y;
        if rel_x < 0.0 || rel_y < 0.0 || rel_x >= self.size || rel_y >= self.size {
            return None;
        }
        let col = (rel_x / self.square_size).floor().clamp(0.0, 7.0) as u8;
        let row = (rel_y / self.square_size).floor().clamp(0.0, 7.0) as u8;
        orientation.grid_to_square(col, row)
    }

    pub fn square_rect(self, sq: Square, orientation: Orientation) -> (f64, f64, f64) {
        let (col, row) = orientation.square_to_grid(sq);
        (
            self.origin_x + f64::from(col) * self.square_size,
            self.origin_y + f64::from(row) * self.square_size,
            self.square_size,
        )
    }
}

/// Standard 4-color PGN board annotation palette (`[%csl ...]` / `[%cal ...]`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AnnotationColor {
    #[default]
    Green,
    Red,
    Yellow,
    Blue,
}

impl AnnotationColor {
    pub const ALL: [Self; 4] = [Self::Green, Self::Red, Self::Yellow, Self::Blue];

    pub fn code(self) -> char {
        match self {
            Self::Green => 'G',
            Self::Red => 'R',
            Self::Yellow => 'Y',
            Self::Blue => 'B',
        }
    }

    pub fn from_code(ch: char) -> Option<Self> {
        match ch.to_ascii_uppercase() {
            'G' => Some(Self::Green),
            'R' => Some(Self::Red),
            'Y' => Some(Self::Yellow),
            'B' => Some(Self::Blue),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Green => "Green",
            Self::Red => "Red",
            Self::Yellow => "Yellow",
            Self::Blue => "Blue",
        }
    }

    /// Crisp translucent RGBA base triple `(r, g, b)` harmonized across dark & light themes.
    pub fn rgb(self) -> (f64, f64, f64) {
        match self {
            Self::Green => (0.31, 0.72, 0.42),
            Self::Red => (0.86, 0.31, 0.30),
            Self::Yellow => (0.90, 0.67, 0.21),
            Self::Blue => (0.28, 0.56, 0.87),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Highlight {
    pub square: Square,
    pub color: AnnotationColor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Arrow {
    pub from: Square,
    pub to: Square,
    pub color: AnnotationColor,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragState {
    pub from: Square,
    pub piece: Piece,
    pub pointer_x: f64,
    pub pointer_y: f64,
    pub hover: Option<Square>,
    pub moved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardAction {
    None,
    PlayMove(String),
    PromptPromotion { from: Square, to: Square },
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoardInteraction {
    pub selected: Option<Square>,
    pub cursor: Square,
    pub keyboard_focus: bool,
    pub dragging: Option<DragState>,
    pub pending_promotion: Option<(Square, Square)>,
    pub last_move: Option<(Square, Square)>,
    pub highlights: Vec<Highlight>,
    pub arrows: Vec<Arrow>,
    /// When `true`, left-clicking/moving pieces does NOT wipe `highlights` & `arrows`
    /// (used in `Study`, where annotations persist per move in `[%csl]` / `[%cal]`).
    pub preserve_annotations: bool,
    pub right_drag_start: Option<Square>,
}

impl Default for BoardInteraction {
    fn default() -> Self {
        Self {
            selected: None,
            cursor: Square::E2,
            keyboard_focus: false,
            dragging: None,
            pending_promotion: None,
            last_move: None,
            highlights: Vec::new(),
            arrows: Vec::new(),
            preserve_annotations: false,
            right_drag_start: None,
        }
    }
}

impl BoardInteraction {
    pub fn reset_for_position(&mut self, last_move_uci: Option<&str>) {
        self.selected = None;
        self.dragging = None;
        self.pending_promotion = None;
        self.highlights.clear();
        self.arrows.clear();
        self.right_drag_start = None;
        self.last_move = last_move_uci.and_then(parse_uci_squares);
    }

    pub fn legal_targets_from(&self, from: Square, legal_moves: &[LegalMove]) -> Vec<Square> {
        let prefix = from.to_algebraic();
        let mut out = Vec::new();
        for m in legal_moves {
            if m.uci.starts_with(&prefix)
                && let Some((_, to)) = parse_uci_squares(&m.uci)
                && !out.contains(&to)
            {
                out.push(to);
            }
        }
        out
    }

    fn resolve_move(from: Square, to: Square, legal_moves: &[LegalMove]) -> BoardAction {
        let prefix = format!("{}{}", from.to_algebraic(), to.to_algebraic());
        let matches: Vec<&LegalMove> = legal_moves
            .iter()
            .filter(|m| m.uci.starts_with(&prefix))
            .collect();
        match matches.len() {
            0 => BoardAction::None,
            1 => BoardAction::PlayMove(matches[0].uci.clone()),
            _ if matches.iter().any(|m| m.uci.len() == 5) => {
                BoardAction::PromptPromotion { from, to }
            }
            _ => BoardAction::PlayMove(matches[0].uci.clone()),
        }
    }

    /// Handles a left click (or keyboard activation) on `sq`.
    pub fn select_or_move(&mut self, sq: Square, legal_moves: &[LegalMove]) -> BoardAction {
        if !self.preserve_annotations {
            self.highlights.clear();
            self.arrows.clear();
        }
        self.pending_promotion = None;
        self.cursor = sq;

        if let Some(from) = self.selected {
            if from == sq {
                self.selected = None;
                return BoardAction::None;
            }
            match Self::resolve_move(from, sq, legal_moves) {
                BoardAction::PlayMove(uci) => {
                    self.selected = None;
                    return BoardAction::PlayMove(uci);
                }
                BoardAction::PromptPromotion { from, to } => {
                    self.pending_promotion = Some((from, to));
                    return BoardAction::PromptPromotion { from, to };
                }
                BoardAction::None => {}
            }
        }

        if !self.legal_targets_from(sq, legal_moves).is_empty() {
            self.selected = Some(sq);
        } else {
            self.selected = None;
        }
        BoardAction::None
    }

    pub fn cancel_drag(&mut self) -> bool {
        let had_left = self.dragging.take().is_some();
        let had_right = self.right_drag_start.take().is_some();
        had_left || had_right
    }

    pub fn cancel_left_drag(&mut self) -> bool {
        self.dragging.take().is_some()
    }

    pub fn cancel_right_drag(&mut self) -> bool {
        self.right_drag_start.take().is_some()
    }

    /// Completes a drag-and-drop release on `target`.
    pub fn finish_drag(
        &mut self,
        target: Option<Square>,
        legal_moves: &[LegalMove],
    ) -> BoardAction {
        let Some(drag) = self.dragging.take() else {
            return BoardAction::None;
        };
        if !drag.moved {
            return self.select_or_move(drag.from, legal_moves);
        }
        if !self.preserve_annotations {
            self.highlights.clear();
            self.arrows.clear();
        }
        self.pending_promotion = None;
        let Some(to) = target else {
            self.selected = None;
            return BoardAction::None;
        };
        self.cursor = to;
        if to == drag.from {
            self.selected = Some(drag.from);
            return BoardAction::None;
        }
        match Self::resolve_move(drag.from, to, legal_moves) {
            BoardAction::PlayMove(uci) => {
                self.selected = None;
                BoardAction::PlayMove(uci)
            }
            BoardAction::PromptPromotion { from, to } => {
                self.selected = Some(from);
                self.pending_promotion = Some((from, to));
                BoardAction::PromptPromotion { from, to }
            }
            BoardAction::None => {
                self.selected = None;
                BoardAction::None
            }
        }
    }

    pub fn choose_promotion(&mut self, role: PieceRole) -> Option<String> {
        if !PieceRole::PROMOTIONS.contains(&role) {
            return None;
        }
        let (from, to) = self.pending_promotion.take()?;
        self.selected = None;
        Some(format!(
            "{}{}{}",
            from.to_algebraic(),
            to.to_algebraic(),
            role.uci_suffix()
        ))
    }

    /// Toggles (or recolors) a square highlight or arrow between `start` and `end`.
    /// Returns `true` if `highlights` or `arrows` changed.
    pub fn toggle_annotation(
        &mut self,
        start: Square,
        end: Square,
        color: AnnotationColor,
    ) -> bool {
        if start == end {
            if let Some(pos) = self.highlights.iter().position(|h| h.square == start) {
                if self.highlights[pos].color == color {
                    self.highlights.remove(pos);
                } else {
                    self.highlights[pos].color = color;
                }
            } else {
                self.highlights.push(Highlight {
                    square: start,
                    color,
                });
            }
        } else if let Some(pos) = self
            .arrows
            .iter()
            .position(|a| a.from == start && a.to == end)
        {
            if self.arrows[pos].color == color {
                self.arrows.remove(pos);
            } else {
                self.arrows[pos].color = color;
            }
        } else {
            self.arrows.push(Arrow {
                from: start,
                to: end,
                color,
            });
        }
        true
    }

    pub fn finish_right_drag(&mut self, end: Square, color: AnnotationColor) -> bool {
        let Some(start) = self.right_drag_start.take() else {
            return false;
        };
        self.toggle_annotation(start, end, color)
    }

    /// Moves the single-Tab-stop roving keyboard focus by visual `(dcol, drow)`.
    pub fn move_cursor(&mut self, dcol: i8, drow: i8, orientation: Orientation) {
        let (col, row) = orientation.square_to_grid(self.cursor);
        let next_col = (i16::from(col) + i16::from(dcol)).clamp(0, 7) as u8;
        let next_row = (i16::from(row) + i16::from(drow)).clamp(0, 7) as u8;
        if let Some(sq) = orientation.grid_to_square(next_col, next_row) {
            self.cursor = sq;
        }
    }

    /// Dismisses one active transient UI layer per `Escape` press.
    pub fn escape_layer(&mut self) -> bool {
        if self.pending_promotion.take().is_some() {
            return true;
        }
        if self.dragging.take().is_some() || self.right_drag_start.take().is_some() {
            return true;
        }
        if self.selected.take().is_some() {
            return true;
        }
        if !self.preserve_annotations && (!self.highlights.is_empty() || !self.arrows.is_empty()) {
            self.highlights.clear();
            self.arrows.clear();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chess_core::chess;

    #[test]
    fn orientation_and_geometry_round_trip_all_64_squares() {
        let geo = BoardGeometry::fit(500.0, 440.0, 20.0);
        assert_eq!(geo.size, 400.0);
        assert_eq!(geo.square_size, 50.0);
        for orient in [Orientation::White, Orientation::Black] {
            for idx in 0..64 {
                let sq = Square::from_index(idx).unwrap();
                let (x, y, s) = geo.square_rect(sq, orient);
                let hit = geo.point_to_square(x + s * 0.5, y + s * 0.5, orient);
                assert_eq!(hit, Some(sq));
            }
        }
        assert_eq!(geo.point_to_square(0.0, 0.0, Orientation::White), None);
    }

    #[test]
    fn click_to_move_promotion_and_layered_escape() {
        let promo_fen = "7k/P7/8/8/8/8/8/K7 w - - 0 1";
        let state = chess::board_state(promo_fen).unwrap();
        let mut bi = BoardInteraction::default();
        let a7 = Square::from_algebraic("a7").unwrap();
        let a8 = Square::from_algebraic("a8").unwrap();
        assert_eq!(bi.select_or_move(a7, &state.legal_moves), BoardAction::None);
        assert_eq!(bi.selected, Some(a7));
        assert_eq!(
            bi.select_or_move(a8, &state.legal_moves),
            BoardAction::PromptPromotion { from: a7, to: a8 }
        );
        // Escape dismisses promotion first, keeping selection intact.
        assert!(bi.escape_layer());
        assert!(bi.pending_promotion.is_none());
        assert_eq!(bi.selected, Some(a7));
        // Second escape clears selection.
        assert!(bi.escape_layer());
        assert!(bi.selected.is_none());
        assert!(!bi.escape_layer());

        // Choosing queen produces canonical a7a8q.
        bi.select_or_move(a7, &state.legal_moves);
        bi.select_or_move(a8, &state.legal_moves);
        assert_eq!(bi.choose_promotion(PieceRole::Queen), Some("a7a8q".into()));
    }

    #[test]
    fn roving_keyboard_cursor_respects_flipped_orientation() {
        let mut bi = BoardInteraction {
            cursor: Square::from_algebraic("e4").unwrap(),
            ..Default::default()
        };
        bi.move_cursor(0, -1, Orientation::White); // Up = toward rank 8
        assert_eq!(bi.cursor.to_algebraic(), "e5");
        bi.move_cursor(0, -1, Orientation::Black); // Up when flipped = toward rank 1
        assert_eq!(bi.cursor.to_algebraic(), "e4");
    }

    #[test]
    fn right_click_toggles_highlights_and_arrows() {
        let mut bi = BoardInteraction::default();
        let e4 = Square::from_algebraic("e4").unwrap();
        let d5 = Square::from_algebraic("d5").unwrap();
        bi.right_drag_start = Some(e4);
        assert!(bi.finish_right_drag(e4, AnnotationColor::Green));
        assert_eq!(
            bi.highlights,
            vec![Highlight {
                square: e4,
                color: AnnotationColor::Green
            }]
        );
        // Re-marking with a different color recolors; same color removes.
        bi.right_drag_start = Some(e4);
        bi.finish_right_drag(e4, AnnotationColor::Red);
        assert_eq!(bi.highlights[0].color, AnnotationColor::Red);
        bi.right_drag_start = Some(e4);
        bi.finish_right_drag(e4, AnnotationColor::Red);
        assert!(bi.highlights.is_empty());

        bi.right_drag_start = Some(e4);
        bi.finish_right_drag(d5, AnnotationColor::Blue);
        assert_eq!(bi.arrows.len(), 1);
        assert_eq!(bi.arrows[0].color, AnnotationColor::Blue);
        bi.right_drag_start = Some(e4);
        bi.finish_right_drag(d5, AnnotationColor::Blue);
        assert!(bi.arrows.is_empty());

        let start = MaterialBalance::from_fen(chess::START_FEN);
        assert!(start.white_captured.is_empty());
        assert!(start.black_captured.is_empty());
        assert_eq!(start.white_advantage, 0);

        let promo = MaterialBalance::from_fen("4k3/8/8/8/8/8/8/QQ2K3 w - - 0 1");
        assert_eq!(promo.advantage_for(PieceColor::White), 18);
        assert_eq!(promo.advantage_for(PieceColor::Black), 0);
        assert_eq!(promo.white_captured.len(), 15);
    }

    #[test]
    fn drag_and_drop_covers_click_move_snapback_and_promotion() {
        let start = chess::board_state(chess::START_FEN).unwrap();
        let e2 = Square::from_algebraic("e2").unwrap();
        let e4 = Square::from_algebraic("e4").unwrap();
        let e5 = Square::from_algebraic("e5").unwrap();
        let wp = Piece {
            color: PieceColor::White,
            role: PieceRole::Pawn,
        };

        // Sub-threshold press behaves like click-to-select.
        let mut bi = BoardInteraction {
            dragging: Some(DragState {
                from: e2,
                piece: wp,
                pointer_x: 0.0,
                pointer_y: 0.0,
                hover: Some(e2),
                moved: false,
            }),
            ..Default::default()
        };
        assert_eq!(
            bi.finish_drag(Some(e2), &start.legal_moves),
            BoardAction::None
        );
        assert_eq!(bi.selected, Some(e2));

        // Dragging onto origin keeps selection.
        bi.dragging = Some(DragState {
            from: e2,
            piece: wp,
            pointer_x: 10.0,
            pointer_y: 10.0,
            hover: Some(e2),
            moved: true,
        });
        assert_eq!(
            bi.finish_drag(Some(e2), &start.legal_moves),
            BoardAction::None
        );
        assert_eq!(bi.selected, Some(e2));

        // Legal drag-drop plays the move.
        bi.dragging = Some(DragState {
            from: e2,
            piece: wp,
            pointer_x: 10.0,
            pointer_y: 90.0,
            hover: Some(e4),
            moved: true,
        });
        assert_eq!(
            bi.finish_drag(Some(e4), &start.legal_moves),
            BoardAction::PlayMove("e2e4".into())
        );
        assert_eq!(bi.selected, None);

        // Illegal or off-board drop snaps back cleanly.
        bi.dragging = Some(DragState {
            from: e2,
            piece: wp,
            pointer_x: 10.0,
            pointer_y: 140.0,
            hover: Some(e5),
            moved: true,
        });
        assert_eq!(
            bi.finish_drag(Some(e5), &start.legal_moves),
            BoardAction::None
        );
        assert_eq!(bi.selected, None);
        bi.dragging = Some(DragState {
            from: e2,
            piece: wp,
            pointer_x: -20.0,
            pointer_y: -20.0,
            hover: None,
            moved: true,
        });
        assert_eq!(bi.finish_drag(None, &start.legal_moves), BoardAction::None);

        // Interrupted gesture clears drag safely.
        bi.dragging = Some(DragState {
            from: e2,
            piece: wp,
            pointer_x: 20.0,
            pointer_y: 20.0,
            hover: Some(e4),
            moved: true,
        });
        assert!(bi.cancel_drag());
        assert!(bi.dragging.is_none());

        // Dragging pawn onto last rank prompts for promotion.
        let promo = chess::board_state("7k/P7/8/8/8/8/8/K7 w - - 0 1").unwrap();
        let a7 = Square::from_algebraic("a7").unwrap();
        let a8 = Square::from_algebraic("a8").unwrap();
        bi.dragging = Some(DragState {
            from: a7,
            piece: wp,
            pointer_x: 0.0,
            pointer_y: 0.0,
            hover: Some(a8),
            moved: true,
        });
        assert_eq!(
            bi.finish_drag(Some(a8), &promo.legal_moves),
            BoardAction::PromptPromotion { from: a7, to: a8 }
        );
    }

    #[test]
    fn parse_uci_multibyte_safe_and_promotion_rejects_pawn_or_king() {
        assert_eq!(parse_uci_squares("€€"), None);
        assert_eq!(parse_uci_squares("e2€4"), None);
        let promo = chess::board_state("7k/P7/8/8/8/8/8/K7 w - - 0 1").unwrap();
        let a7 = Square::from_algebraic("a7").unwrap();
        let a8 = Square::from_algebraic("a8").unwrap();
        let mut bi = BoardInteraction::default();
        bi.select_or_move(a7, &promo.legal_moves);
        bi.select_or_move(a8, &promo.legal_moves);
        assert_eq!(bi.choose_promotion(PieceRole::Pawn), None);
        assert_eq!(bi.choose_promotion(PieceRole::King), None);
        assert_eq!(bi.choose_promotion(PieceRole::Knight), Some("a7a8n".into()));

        let geo = BoardGeometry::fit(400.0, 400.0, 0.0);
        assert_eq!(
            geo.point_to_square(f64::NAN, 100.0, Orientation::White),
            None
        );
    }
}
