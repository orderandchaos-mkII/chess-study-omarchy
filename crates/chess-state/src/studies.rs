//! Dedicated Studies library state (separate from played `games` and Repertoire `chapters`).

use chess_core::{
    chess::{self, Game},
    store::SavedStudy,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StudiesFilter {
    #[default]
    All,
    FromGames,
    Drafts,
}

impl StudiesFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::FromGames, Self::Drafts];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::FromGames => "From games",
            Self::Drafts => "Drafts",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StudyListItem {
    pub id: i64,
    pub title: String,
    pub source_game_id: Option<i64>,
    pub is_draft: bool,
    pub updated: i64,
    pub move_count: usize,
    pub preview: String,
    pub has_notes: bool,
    pub has_variations: bool,
}

impl StudyListItem {
    pub fn from_saved(saved: &SavedStudy) -> Self {
        let parsed = chess::parse_games(saved.pgn.as_bytes())
            .ok()
            .and_then(|mut gs| gs.drain(..).next());
        let (move_count, preview, has_notes, has_variations) = match parsed {
            Some(ref game) => {
                let main = game.mainline();
                let plies = main.len().saturating_sub(1);
                let move_count = plies.div_ceil(2);
                let preview = mainline_preview(game, 6);
                let has_notes = game
                    .nodes
                    .iter()
                    .any(|n| !n.comment.trim().is_empty() || !n.starting_comment.trim().is_empty());
                let has_variations = game.nodes.iter().any(|n| n.children.len() > 1);
                (move_count, preview, has_notes, has_variations)
            }
            None => (0, String::new(), false, false),
        };
        Self {
            id: saved.id,
            title: saved.title.clone(),
            source_game_id: saved.source_game_id,
            is_draft: saved.is_draft,
            updated: saved.updated,
            move_count,
            preview,
            has_notes,
            has_variations,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct StudiesState {
    pub items: Vec<StudyListItem>,
    pub filter: StudiesFilter,
    pub search: String,
}

impl StudiesState {
    pub fn set_studies(&mut self, saved: &[SavedStudy]) {
        self.items = saved.iter().map(StudyListItem::from_saved).collect();
    }

    pub fn filtered(&self) -> Vec<&StudyListItem> {
        let q = self.search.trim().to_lowercase();
        self.items
            .iter()
            .filter(|item| match self.filter {
                StudiesFilter::All => true,
                StudiesFilter::FromGames => item.source_game_id.is_some(),
                StudiesFilter::Drafts => item.is_draft,
            })
            .filter(|item| {
                q.is_empty()
                    || item.title.to_lowercase().contains(&q)
                    || item.preview.to_lowercase().contains(&q)
            })
            .collect()
    }
}

/// Formats the first `max_plies` of a game's mainline as a compact PGN snippet.
pub fn mainline_preview(game: &Game, max_plies: usize) -> String {
    let main = game.mainline();
    let mut parts = Vec::new();
    for (idx, &nid) in main.iter().skip(1).take(max_plies).enumerate() {
        let Some(node) = game.nodes.get(nid) else {
            break;
        };
        let Some(parent) = node.parent.and_then(|p| game.nodes.get(p)) else {
            break;
        };
        let mut fields = parent.fen.split_whitespace();
        let _board = fields.next();
        let turn = fields.next().unwrap_or("w");
        let fullmove = fields.nth(3).unwrap_or("1");
        if turn == "w" {
            parts.push(format!("{fullmove}. {}", node.san));
        } else if idx == 0 {
            parts.push(format!("{fullmove}... {}", node.san));
        } else {
            parts.push(node.san.clone());
        }
    }
    parts.join(" ")
}

/// Builds a default study title when forking an opened game into `studies`.
pub fn default_study_title_for_game(game: &Game) -> String {
    let w = game
        .headers
        .get("White")
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    let b = game
        .headers
        .get("Black")
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    let w_ok = !w.is_empty() && w != "?" && !w.eq_ignore_ascii_case("white");
    let b_ok = !b.is_empty() && b != "?" && !b.eq_ignore_ascii_case("black");
    if w_ok && b_ok {
        return format!("{w} – {b}");
    }
    let preview = mainline_preview(game, 4);
    if !preview.is_empty() {
        return format!("Study · {preview}");
    }
    "Untitled study".into()
}

/// Builds an automatic draft title from the first few moves or custom FEN.
pub fn default_draft_title(game: &Game) -> String {
    let preview = mainline_preview(game, 4);
    if !preview.is_empty() {
        format!("Draft · {preview}")
    } else if game
        .nodes
        .first()
        .is_some_and(|n| n.fen != chess::START_FEN)
    {
        "Draft · Custom position".into()
    } else {
        "Draft".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studies_state_filters_and_formats_titles() {
        let mut g = chess::parse_games(
            &b"[White \"ordernchaos\"]\n[Black \"threedou\"]\n\n1. e4 e5 2. Nf3 Nc6 *"[..],
        )
        .unwrap()
        .remove(0);
        assert_eq!(default_study_title_for_game(&g), "ordernchaos – threedou");
        assert_eq!(default_draft_title(&g), "Draft · 1. e4 e5 2. Nf3 Nc6");

        g.headers.clear();
        assert_eq!(
            default_study_title_for_game(&g),
            "Study · 1. e4 e5 2. Nf3 Nc6"
        );

        let saved = vec![
            SavedStudy {
                id: 1,
                title: "ordernchaos – threedou".into(),
                source_game_id: Some(7189),
                is_draft: false,
                pgn: "1. e4 e5 (1... c5) {Sharp line} 2. Nf3 *".into(),
                updated: 200,
            },
            SavedStudy {
                id: 2,
                title: "Draft · 1. d4 d5".into(),
                source_game_id: None,
                is_draft: true,
                pgn: "1. d4 d5 *".into(),
                updated: 100,
            },
        ];
        let mut st = StudiesState::default();
        st.set_studies(&saved);
        assert_eq!(st.filtered().len(), 2);
        assert!(st.items[0].has_notes);
        assert!(st.items[0].has_variations);

        st.filter = StudiesFilter::FromGames;
        assert_eq!(st.filtered().len(), 1);
        assert_eq!(st.filtered()[0].id, 1);

        st.filter = StudiesFilter::Drafts;
        assert_eq!(st.filtered().len(), 1);
        assert_eq!(st.filtered()[0].id, 2);

        st.filter = StudiesFilter::All;
        st.search = "threedou".into();
        assert_eq!(st.filtered().len(), 1);
        assert_eq!(st.filtered()[0].id, 1);
    }
}
