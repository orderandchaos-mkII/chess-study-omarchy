//! Toolkit-independent UI model, typed state machines, XDG configuration,
//! board geometry/interaction, move-list layout, eval/review projections,
//! fuzzy command palette, and isolated warm-UCI background workers.
//!
//! Because this crate has zero GTK dependencies, all UI state transitions can
//! be compiled, linted, and unit-tested deterministically on any host.

pub mod board;
pub mod config;
pub mod eval;
pub mod games;
pub mod moves;
pub mod palette;
pub mod repertoire;
pub mod studies;
pub mod study;
pub mod train;
pub mod worker;

use serde::{Deserialize, Serialize};

/// Top-level calm navigation hubs (`Ctrl+1`..`Ctrl+5`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Hub {
    #[default]
    Study,
    Studies,
    Games,
    Train,
    Repertoire,
}

impl Hub {
    pub const ALL: [Self; 5] = [
        Self::Study,
        Self::Studies,
        Self::Games,
        Self::Train,
        Self::Repertoire,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Study => "study",
            Self::Studies => "studies",
            Self::Games => "games",
            Self::Train => "train",
            Self::Repertoire => "repertoire",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Study => "Study",
            Self::Studies => "Studies",
            Self::Games => "Games",
            Self::Train => "Train",
            Self::Repertoire => "Repertoire",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Study => "view-grid-symbolic",
            Self::Studies => "document-edit-symbolic",
            Self::Games => "view-list-symbolic",
            Self::Train => "media-playback-start-symbolic",
            Self::Repertoire => "accessories-dictionary-symbolic",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "study" => Some(Self::Study),
            "studies" => Some(Self::Studies),
            "games" => Some(Self::Games),
            "train" => Some(Self::Train),
            "repertoire" => Some(Self::Repertoire),
            _ => None,
        }
    }
}

/// Right-pane tabs inside the unified Study hub.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StudyTab {
    #[default]
    Moves,
    Explorer,
    Engine,
    Review,
}

impl StudyTab {
    pub fn id(self) -> &'static str {
        match self {
            Self::Moves => "moves",
            Self::Explorer => "explorer",
            Self::Engine => "engine",
            Self::Review => "review",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Moves => "Moves",
            Self::Explorer => "Explorer",
            Self::Engine => "Engine",
            Self::Review => "Review",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "moves" => Some(Self::Moves),
            "explorer" => Some(Self::Explorer),
            "engine" => Some(Self::Engine),
            "review" => Some(Self::Review),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExplorerScope {
    #[default]
    Position,
    OpeningEco,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExplorerSource {
    #[default]
    Local,
    LichessMasters,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    FollowOmarchy,
    FallbackDark,
    FallbackLight,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PieceSet {
    #[default]
    Cburnett,
    Merida,
    Chessnut,
}

impl PieceSet {
    pub const ALL: [Self; 3] = [Self::Cburnett, Self::Merida, Self::Chessnut];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Cburnett => "cburnett",
            Self::Merida => "merida",
            Self::Chessnut => "chessnut",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cburnett => "Cburnett",
            Self::Merida => "Merida",
            Self::Chessnut => "Chessnut",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoordMode {
    #[default]
    Inside,
    Outside,
    Off,
}

impl CoordMode {
    pub const ALL: [Self; 3] = [Self::Inside, Self::Outside, Self::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Inside => "Inside",
            Self::Outside => "Outside",
            Self::Off => "Off",
        }
    }
}

/// Typed status for the warm UCI engine worker shown in the header pill (`● SF`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum EngineWorkerState {
    #[default]
    Unset,
    Idle,
    Analyzing {
        generation: u64,
    },
    Stopping {
        generation: u64,
    },
    Error {
        message: String,
    },
}

/// Single explicit enum for long-running background jobs rendered in the slim
/// dismissible header banner with a Stop button.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DatabaseJob {
    #[default]
    Idle,
    Syncing {
        account: String,
        done: usize,
        total: usize,
    },
    ImportingPgn {
        collection: String,
        read: u64,
        imported: u64,
    },
    ReviewingGame {
        game_id: i64,
        done: usize,
        total: usize,
    },
    ReviewingBatch {
        done: usize,
        total: usize,
    },
    DiscoveringTactics {
        done: usize,
        total: usize,
        saved: usize,
    },
    Scouting {
        done: usize,
        total: usize,
    },
    PullingMasters {
        month: String,
        imported: u64,
        target: usize,
        indexing: bool,
    },
    PullingPuzzles {
        imported: u64,
        target: usize,
        scanned: u64,
    },
}

impl DatabaseJob {
    pub fn is_active(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    pub fn banner_text(&self) -> Option<String> {
        match self {
            Self::Idle => None,
            Self::Syncing {
                account,
                done,
                total,
            } => Some(if *total > 0 {
                format!("Syncing Chess.com · {account} ({done}/{total} months)…")
            } else {
                format!("Syncing Chess.com · {account}…")
            }),
            Self::ImportingPgn {
                collection,
                read,
                imported,
            } => Some(format!(
                "Importing into {collection} ({imported} added, {read} read)…"
            )),
            Self::ReviewingGame { done, total, .. } => Some(if *total > 0 {
                format!("Reviewing game ({done}/{total} positions)…")
            } else {
                "Starting game review…".into()
            }),
            Self::ReviewingBatch { done, total } => {
                Some(format!("Reviewing batch ({done}/{total} games)…"))
            }
            Self::DiscoveringTactics { done, total, saved } => Some(format!(
                "Finding tactics ({done}/{total} games · {saved} saved)…"
            )),
            Self::Scouting { done, total } => {
                Some(format!("Building scout report ({done}/{total} games)…"))
            }
            Self::PullingMasters {
                month,
                imported,
                target,
                indexing,
            } => Some(if *indexing {
                format!("Building search index for Lichess Masters ({imported} added)…")
            } else if month.is_empty() {
                "Fetching Lichess Masters archive list…".into()
            } else {
                format!("Pulling Lichess Masters ({month} · {imported}/{target} new games)…")
            }),
            Self::PullingPuzzles {
                imported,
                target,
                scanned,
            } => Some(if *scanned == 0 {
                "Connecting to Lichess Puzzle database…".into()
            } else {
                format!(
                    "Downloading Lichess Puzzles ({imported}/{target} saved · {scanned} scanned)…"
                )
            }),
        }
    }
}

/// Context pill displayed above the Study board when opened from another hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackLink {
    pub label: String,
    pub hub: Hub,
}

/// Monotonic generation token used to reject stale async worker completions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GenCounter(u64);

impl GenCounter {
    pub fn bump(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(1).max(1);
        self.0
    }

    pub fn current(self) -> u64 {
        self.0
    }

    pub fn is_current(self, generation: u64) -> bool {
        generation != 0 && self.0 == generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gen_counter_advances_monotonically_and_rejects_stale_ids() {
        let mut counter = GenCounter::default();
        assert!(!counter.is_current(0));
        let g1 = counter.bump();
        assert!(counter.is_current(g1));
        let g2 = counter.bump();
        assert!(!counter.is_current(g1));
        assert!(counter.is_current(g2));
        assert!(g2 > g1);
    }

    #[test]
    fn database_job_formats_concise_banner_labels() {
        assert!(DatabaseJob::Idle.banner_text().is_none());
        let review = DatabaseJob::ReviewingGame {
            game_id: 5,
            done: 12,
            total: 40,
        };
        assert!(review.is_active());
        assert_eq!(
            review.banner_text().unwrap(),
            "Reviewing game (12/40 positions)…"
        );
    }
}
