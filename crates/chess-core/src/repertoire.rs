use std::collections::BTreeMap;

use crate::training::{GamePly, Side};

/// Chapters group named lines. Editing a line changes its revision so old
/// learning history cannot silently become evidence of knowing a new line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chapter {
    pub id: String,
    pub title: String,
    pub side: Side,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub id: String,
    pub title: String,
    pub revision: u64,
    pub plies: Vec<GamePly>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PromptId {
    pub chapter: String,
    pub line: String,
    pub revision: u64,
    pub node: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub id: PromptId,
    pub side: Side,
    pub source: crate::training::PositionId,
    pub expected_move: String,
}

impl Chapter {
    /// This contract drills the selected line's continuation. A future UI can
    /// offer a distinct "any saved alternative" mode without changing its meaning.
    /// Opponent replies remain available in Line.plies for the board adapter.
    pub fn prompts(&self, line_id: &str) -> Option<Vec<Prompt>> {
        let line = self.lines.iter().find(|line| line.id == line_id)?;
        Some(
            line.plies
                .iter()
                .filter(|ply| ply.side == self.side)
                .map(|ply| Prompt {
                    id: PromptId {
                        chapter: self.id.clone(),
                        line: line.id.clone(),
                        revision: line.revision,
                        node: ply.position.node_id,
                    },
                    side: self.side,
                    source: ply.position.clone(),
                    expected_move: ply.played_move.clone(),
                })
                .collect(),
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub attempts: u64,
    pub correct: u64,
    pub consecutive_correct: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub prompt: PromptId,
    pub guessed_move: String,
    pub expected_move: String,
    pub correct: bool,
}

/// Practice history is separate from repertoire content. No spaced repetition
/// scheduler, engine half-point rule, timer or audio requirement is imposed here.
#[derive(Default)]
pub struct PracticeHistory {
    progress: BTreeMap<PromptId, Progress>,
    attempts: Vec<Attempt>,
}

impl PracticeHistory {
    /// The board adapter rejects illegal moves before recording an attempt.
    pub fn record(&mut self, prompt: &Prompt, legal_uci: String) -> &Attempt {
        let correct = legal_uci == prompt.expected_move;
        let progress = self.progress.entry(prompt.id.clone()).or_default();
        progress.attempts += 1;
        if correct {
            progress.correct += 1;
            progress.consecutive_correct += 1;
        } else {
            progress.consecutive_correct = 0;
        }
        self.attempts.push(Attempt {
            prompt: prompt.id.clone(),
            guessed_move: legal_uci,
            expected_move: prompt.expected_move.clone(),
            correct,
        });
        self.attempts.last().expect("attempt just appended")
    }

    pub fn progress(&self, prompt: &PromptId) -> Progress {
        self.progress.get(prompt).copied().unwrap_or_default()
    }

    pub fn attempts(&self) -> &[Attempt] {
        &self.attempts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::training::PositionId;

    fn chapter() -> Chapter {
        Chapter {
            id: "white-openings".into(),
            title: "Open games".into(),
            side: Side::White,
            lines: vec![Line {
                id: "ruy-lopez".into(),
                title: "Ruy Lopez".into(),
                revision: 1,
                plies: ["e2e4", "e7e5", "g1f3", "b8c6", "f1b5"]
                    .iter()
                    .enumerate()
                    .map(|(i, uci)| GamePly {
                        position: PositionId {
                            game_id: "line-source".into(),
                            node_id: i as u64,
                        },
                        side: if i % 2 == 0 { Side::White } else { Side::Black },
                        played_move: (*uci).into(),
                    })
                    .collect(),
            }],
        }
    }

    #[test]
    fn chapter_prompts_only_repertoire_side() {
        let chapter = chapter();
        let prompts = chapter.prompts("ruy-lopez").unwrap();
        assert_eq!(
            prompts
                .iter()
                .map(|p| p.expected_move.as_str())
                .collect::<Vec<_>>(),
            ["e2e4", "g1f3", "f1b5"]
        );
        assert!(chapter.prompts("missing").is_none());
    }

    #[test]
    fn a_different_move_does_not_earn_engine_credit() {
        let prompt = chapter().prompts("ruy-lopez").unwrap().remove(0);
        let mut history = PracticeHistory::default();
        assert!(!history.record(&prompt, "d2d4".into()).correct);
        assert!(history.record(&prompt, "e2e4".into()).correct);
        assert_eq!(
            history.progress(&prompt.id),
            Progress {
                attempts: 2,
                correct: 1,
                consecutive_correct: 1
            }
        );
        assert!(!history.record(&prompt, "d2d4".into()).correct);
        assert_eq!(history.progress(&prompt.id).consecutive_correct, 0);
    }

    #[test]
    fn editing_line_keeps_old_history_separate() {
        let mut chapter = chapter();
        let original = chapter.prompts("ruy-lopez").unwrap().remove(0);
        let mut history = PracticeHistory::default();
        history.record(&original, "e2e4".into());
        chapter.lines[0].revision += 1;
        chapter.lines[0].plies[0].played_move = "d2d4".into();
        let edited = chapter.prompts("ruy-lopez").unwrap().remove(0);
        assert_eq!(history.progress(&edited.id), Progress::default());
        assert_eq!(history.progress(&original.id).correct, 1);
        assert_eq!(history.attempts()[0].expected_move, "e2e4");
    }

    #[test]
    fn same_source_position_in_two_lines_has_distinct_progress() {
        let mut chapter = chapter();
        let mut other_line = chapter.lines[0].clone();
        other_line.id = "italian".into();
        chapter.lines.push(other_line);
        let first = chapter.prompts("ruy-lopez").unwrap().remove(0);
        let second = chapter.prompts("italian").unwrap().remove(0);
        assert_eq!(first.source, second.source);
        let mut history = PracticeHistory::default();
        history.record(&first, "e2e4".into());
        assert_eq!(history.progress(&first.id).correct, 1);
        assert_eq!(history.progress(&second.id).attempts, 0);
    }
}
