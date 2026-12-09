//! Command palette (`Ctrl+K`) action catalog and deterministic fuzzy matcher.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandId {
    GoStudy,
    GoStudies,
    GoGames,
    GoTrain,
    GoRepertoire,
    StudyTabMoves,
    StudyTabExplorer,
    StudyTabEngine,
    StudyTabReview,
    GamesTabOverview,
    GamesTabOpenings,
    GamesTabInsights,
    GamesTabScout,
    ConnectChesscom,
    SyncChesscom,
    PullLichessMasters,
    ExplorerToggleSource,
    TrainTabGym,
    TrainTabPuzzles,
    PullLichessPuzzles,
    TrainTabGuessMove,
    TrainTabHistory,
    RepertoireNewChapter,
    RepertoirePractise,
    ToggleEngine,
    ToggleEvalBar,
    ToggleDrawMode,
    ToggleInlineComments,
    FocusComment,
    FlipBoard,
    NewBoard,
    SetFen,
    CopyFen,
    ImportPgn,
    ExportPgn,
    SaveCopyAsStudy,
    SaveLineToRepertoire,
    ReviewCurrentGame,
    OpenSettings,
    ShowShortcuts,
}

#[derive(Clone, Copy, Debug)]
pub struct CommandEntry {
    pub id: CommandId,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub shortcut: &'static str,
    pub keywords: &'static str,
}

pub const COMMANDS: &[CommandEntry] = &[
    CommandEntry {
        id: CommandId::GoStudy,
        title: "Go to Study",
        subtitle: "Unified board, moves, explorer, engine, and review",
        shortcut: "Ctrl+1",
        keywords: "hub board workspace analysis",
    },
    CommandEntry {
        id: CommandId::GoStudies,
        title: "Go to Studies",
        subtitle: "Saved studies, forked game analyses, and auto-saved drafts",
        shortcut: "Ctrl+2",
        keywords: "hub studies drafts notes analysis copies",
    },
    CommandEntry {
        id: CommandId::GoGames,
        title: "Go to Games",
        subtitle: "Personal and reference libraries, openings, insights, scout",
        shortcut: "Ctrl+3",
        keywords: "hub library chesscom overview stats",
    },
    CommandEntry {
        id: CommandId::GoTrain,
        title: "Go to Train",
        subtitle: "Gym tactics, blunder avoidance, Guess the Move, history",
        shortcut: "Ctrl+4",
        keywords: "hub practice puzzles drill",
    },
    CommandEntry {
        id: CommandId::GoRepertoire,
        title: "Go to Repertoire",
        subtitle: "Opening chapters and line drilling",
        shortcut: "Ctrl+5",
        keywords: "hub chapters lines openings",
    },
    CommandEntry {
        id: CommandId::GamesTabOverview,
        title: "Games: Overview & Trends",
        subtitle: "4 KPI cards, rating/accuracy/activity chart, breakdowns",
        shortcut: "",
        keywords: "stats rating chart accuracy winrate kpi",
    },
    CommandEntry {
        id: CommandId::GamesTabOpenings,
        title: "Games: Openings Breakdown",
        subtitle: "Sortable White and Black opening performance by family",
        shortcut: "",
        keywords: "eco repertoire winrate family",
    },
    CommandEntry {
        id: CommandId::GamesTabInsights,
        title: "Games: Repertoire Insights",
        subtitle: "Wilson 95% opening verdicts and recurring mistake patterns",
        shortcut: "",
        keywords: "wilson mistakes patterns strengths transpositions",
    },
    CommandEntry {
        id: CommandId::GamesTabScout,
        title: "Games: Scout Reports",
        subtitle: "Latest-40 snapshot takeaways, leaks, and critical moments",
        shortcut: "",
        keywords: "report leaks conversion resilience clock",
    },
    CommandEntry {
        id: CommandId::ConnectChesscom,
        title: "Manage Chess.com Accounts…",
        subtitle: "Connect public profile, edit rename aliases, or disconnect",
        shortcut: "",
        keywords: "profile account alias link online",
    },
    CommandEntry {
        id: CommandId::SyncChesscom,
        title: "Sync Active Chess.com Account",
        subtitle: "Download latest monthly archives in the background",
        shortcut: "",
        keywords: "refresh fetch update online games",
    },
    CommandEntry {
        id: CommandId::PullLichessMasters,
        title: "Pull Lichess Masters Games…",
        subtitle: "Download recent FIDE 2200+ OTB master games into a separate database",
        shortcut: "",
        keywords: "lichess masters gm otb broadcast database download",
    },
    CommandEntry {
        id: CommandId::ExplorerToggleSource,
        title: "Explorer: Toggle My Games / Masters",
        subtitle: "Switch Study Explorer between your local games and Lichess Masters",
        shortcut: "",
        keywords: "explorer masters player opening tree lichess toggle",
    },
    CommandEntry {
        id: CommandId::TrainTabGym,
        title: "Train: Gym (Tactics & Blunders)",
        subtitle: "Full-line forced tactics and blunder avoidance drills",
        shortcut: "",
        keywords: "puzzles tactics blunder avoidance gym train",
    },
    CommandEntry {
        id: CommandId::TrainTabPuzzles,
        title: "Train: Lichess Puzzles",
        subtitle: "Daily puzzle, adaptive rating, themed tactics, and offline pack",
        shortcut: "",
        keywords: "lichess puzzles tactics daily rating streak fork mate",
    },
    CommandEntry {
        id: CommandId::PullLichessPuzzles,
        title: "Download Offline Lichess Puzzle Pack…",
        subtitle: "Stream Lichess CC0 puzzles locally for instant rating & theme filtering",
        shortcut: "",
        keywords: "lichess puzzles offline pack download database",
    },
    CommandEntry {
        id: CommandId::TrainTabGuessMove,
        title: "Train: Guess the Move",
        subtitle: "Resumable master game sessions with optional voice notes",
        shortcut: "",
        keywords: "master session audio voice whisper guess",
    },
    CommandEntry {
        id: CommandId::TrainTabHistory,
        title: "Train: Session History",
        subtitle: "Replay voice notes and export annotated training PGNs",
        shortcut: "",
        keywords: "reviews recordings transcripts export history",
    },
    CommandEntry {
        id: CommandId::RepertoireNewChapter,
        title: "Repertoire: New Chapter…",
        subtitle: "Create or import an opening chapter for White or Black",
        shortcut: "",
        keywords: "opening line chapter add import pgn",
    },
    CommandEntry {
        id: CommandId::RepertoirePractise,
        title: "Repertoire: Practise Due Lines",
        subtitle: "Drill due moves in the selected repertoire chapter",
        shortcut: "",
        keywords: "drill spaced practice mastery openings",
    },
    CommandEntry {
        id: CommandId::ToggleEngine,
        title: "Toggle Engine",
        subtitle: "Start or stop warm Stockfish MultiPV evaluation",
        shortcut: "E",
        keywords: "stockfish uci analyze analysis multipv",
    },
    CommandEntry {
        id: CommandId::ToggleEvalBar,
        title: "Toggle Evaluation Bar",
        subtitle: "Show or hide vertical evaluation meter beside board",
        shortcut: "",
        keywords: "meter advantage bar",
    },
    CommandEntry {
        id: CommandId::ToggleDrawMode,
        title: "Toggle Board Draw Mode",
        subtitle: "Left-click/drag to highlight squares and draw arrows",
        shortcut: "D",
        keywords: "annotate arrows circles shapes highlights",
    },
    CommandEntry {
        id: CommandId::ToggleInlineComments,
        title: "Toggle Inline Move Comments",
        subtitle: "Show or hide commentary blocks directly inside the move list",
        shortcut: "Shift+C",
        keywords: "notes annotations book read",
    },
    CommandEntry {
        id: CommandId::FocusComment,
        title: "Focus Move Comment Editor",
        subtitle: "Jump straight into the multiline note area for the active move",
        shortcut: "C",
        keywords: "note write annotate comment",
    },
    CommandEntry {
        id: CommandId::FlipBoard,
        title: "Flip Board Orientation",
        subtitle: "Swap White and Black perspective",
        shortcut: "F",
        keywords: "rotate invert side perspective",
    },
    CommandEntry {
        id: CommandId::NewBoard,
        title: "New Board",
        subtitle: "Reset Study board to the starting position",
        shortcut: "",
        keywords: "reset clear scratch start",
    },
    CommandEntry {
        id: CommandId::SetFen,
        title: "Set FEN Position…",
        subtitle: "Paste a custom FEN string onto the Study board",
        shortcut: "",
        keywords: "load custom position setup",
    },
    CommandEntry {
        id: CommandId::CopyFen,
        title: "Copy Current FEN",
        subtitle: "Copy active board FEN to clipboard",
        shortcut: "",
        keywords: "clipboard share export",
    },
    CommandEntry {
        id: CommandId::ImportPgn,
        title: "Import PGN File…",
        subtitle: "Import games into the selected database",
        shortcut: "",
        keywords: "load file database games",
    },
    CommandEntry {
        id: CommandId::ExportPgn,
        title: "Export Study PGN…",
        subtitle: "Save the active game, variations, and notes as PGN",
        shortcut: "",
        keywords: "save write file share",
    },
    CommandEntry {
        id: CommandId::SaveCopyAsStudy,
        title: "Save Copy as Study",
        subtitle: "Fork into an unlocked study stored separately from Games",
        shortcut: "",
        keywords: "study copy fork unlock mainline draft",
    },
    CommandEntry {
        id: CommandId::SaveLineToRepertoire,
        title: "Save Line to Repertoire…",
        subtitle: "Store the current path as a repertoire chapter",
        shortcut: "",
        keywords: "chapter opening bookmark",
    },
    CommandEntry {
        id: CommandId::ReviewCurrentGame,
        title: "Review Current Game with Engine",
        subtitle: "Run full-game evaluation and Key Moments analysis",
        shortcut: "",
        keywords: "stockfish accuracy grades blunders",
    },
    CommandEntry {
        id: CommandId::StudyTabMoves,
        title: "Study: Moves Tab",
        subtitle: "Show variation-aware notation and position note",
        shortcut: "",
        keywords: "notation comments pgn",
    },
    CommandEntry {
        id: CommandId::StudyTabExplorer,
        title: "Study: Explorer Tab",
        subtitle: "Search matching database continuations and games",
        shortcut: "",
        keywords: "opening book masters tree",
    },
    CommandEntry {
        id: CommandId::StudyTabEngine,
        title: "Study: Engine Tab",
        subtitle: "Inspect MultiPV lines and play from this position",
        shortcut: "",
        keywords: "stockfish pv lines play",
    },
    CommandEntry {
        id: CommandId::StudyTabReview,
        title: "Study: Review Tab",
        subtitle: "Inspect evaluation graph and Key Moments",
        shortcut: "",
        keywords: "chart graph blunders summary",
    },
    CommandEntry {
        id: CommandId::OpenSettings,
        title: "Open Preferences",
        subtitle: "Engine, audio/Whisper, accounts, board appearance",
        shortcut: "Ctrl+,",
        keywords: "settings config theme pieces",
    },
    CommandEntry {
        id: CommandId::ShowShortcuts,
        title: "Keyboard Shortcuts",
        subtitle: "View all navigation and board keybindings",
        shortcut: "?",
        keywords: "help keys bindings hotkeys",
    },
];

fn fuzzy_score(query: &str, haystack: &str) -> Option<i32> {
    let q: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if q.is_empty() {
        return Some(0);
    }
    let h: Vec<char> = haystack.chars().flat_map(char::to_lowercase).collect();
    if h == q {
        return Some(2_000);
    }
    if h.starts_with(&q) {
        return Some((1_200 - (h.len() as i32)).max(1));
    }
    if let Some(pos) = h.windows(q.len()).position(|w| w == q.as_slice()) {
        let boundary = pos == 0 || !h[pos - 1].is_alphanumeric();
        return Some((if boundary { 850 } else { 600 } - pos as i32).max(1));
    }
    let mut qi = 0usize;
    let mut score = 0i32;
    let mut streak = 0i32;
    for (hi, &ch) in h.iter().enumerate() {
        if ch == q[qi] {
            let boundary = hi == 0 || !h[hi - 1].is_alphanumeric();
            score = score.saturating_add(20 + streak * 15 + if boundary { 30 } else { 0 });
            streak = streak.saturating_add(1);
            qi += 1;
            if qi == q.len() {
                return Some((score - (h.len() as i32) / 4).max(1));
            }
        } else {
            streak = 0;
        }
    }
    None
}

/// Returns commands ordered by relevance to `query` (all commands in catalog
/// order when `query` is blank).
pub fn search_commands(query: &str) -> Vec<&'static CommandEntry> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return COMMANDS.iter().collect();
    }
    let terms: Vec<&str> = trimmed.split_whitespace().take(16).collect();
    let mut scored: Vec<(i32, usize, &'static CommandEntry)> = COMMANDS
        .iter()
        .enumerate()
        .filter_map(|(idx, cmd)| {
            let mut total = 0i32;
            for term in &terms {
                let best = [
                    fuzzy_score(term, cmd.title).map(|s| s.saturating_mul(3)),
                    fuzzy_score(term, cmd.keywords).map(|s| s.saturating_mul(2)),
                    fuzzy_score(term, cmd.subtitle),
                ]
                .into_iter()
                .flatten()
                .max()?;
                total = total.saturating_add(best);
            }
            Some((total, idx, cmd))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, cmd)| cmd).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_returns_full_catalog_and_queries_rank_titles_first() {
        assert_eq!(search_commands("").len(), COMMANDS.len());
        let flip = search_commands("flip");
        assert_eq!(flip[0].id, CommandId::FlipBoard);

        let sf = search_commands("stockfish toggle");
        assert_eq!(sf[0].id, CommandId::ToggleEngine);

        let fen = search_commands("fen");
        assert!(fen.iter().any(|c| c.id == CommandId::SetFen));
        assert!(fen.iter().any(|c| c.id == CommandId::CopyFen));

        assert!(search_commands("zzzznotacommand").is_empty());
    }

    #[test]
    fn fuzzy_score_handles_multibyte_characters_without_panicking() {
        assert!(fuzzy_score("board", "ééé board flip").is_some());
        assert!(fuzzy_score("café", "Open Café Mode").is_some());
        assert!(fuzzy_score("—", "Study — Moves").is_some());
    }
}
