use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    White,
    Black,
}

/// Identifies an occurrence in the source game, not just a board hash.
/// Repetitions of the same board can carry different answers and audio notes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PositionId {
    pub game_id: String,
    pub node_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GamePly {
    pub position: PositionId,
    pub side: Side,
    /// Canonical standard UCI, already validated against this position.
    pub played_move: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioNote {
    pub recording_id: String,
    pub transcript: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    PlayedMove,
    EngineBest,
    Incorrect,
}

impl Verdict {
    /// Integer half-points avoid rounding in persistence and accumulated scores.
    pub fn half_points(self) -> u32 {
        match self {
            Self::PlayedMove => 2,
            Self::EngineBest => 1,
            Self::Incorrect => 0,
        }
    }
}

/// An unavailable or unfinished engine assessment must never become an
/// "incorrect" result merely because no engine answer has arrived yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineAssessment {
    Pending,
    BestMove(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewEntry {
    pub position: PositionId,
    pub guessed_move: String,
    pub played_move: String,
    pub engine_best: Option<String>,
    pub verdict: Verdict,
    pub audio: AudioNote,
    pub thinking_time: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    OpponentMove,
    Thinking,
    Choosing,
    Explaining,
    Feedback,
    Complete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrainingError {
    EmptyGame,
    InvalidGameSequence,
    ZeroThinkingTime,
    NoMovesForSelectedSide,
    StalePosition,
    TimerRunning,
    OpponentTurn,
    NotOpponentTurn,
    GuessAlreadySubmitted,
    GuessRequired,
    AudioRequired,
    EnginePending,
    FeedbackRequired,
    AlreadyRevealed,
    Complete,
}

/// The source game remains private: a desktop command should return only the
/// current position until reveal succeeds. A guess never mutates the source line.
pub struct MasterSession {
    game: Vec<GamePly>,
    side: Side,
    cursor: usize,
    thinking_time: Duration,
    started_at: Instant,
    guessed_move: Option<String>,
    audio: Option<AudioNote>,
    revealed: bool,
    review: Vec<ReviewEntry>,
}

impl MasterSession {
    pub fn new(
        game: Vec<GamePly>,
        side: Side,
        start_ply: usize,
        thinking_time: Duration,
        now: Instant,
    ) -> Result<Self, TrainingError> {
        if game.is_empty() {
            return Err(TrainingError::EmptyGame);
        }
        if thinking_time.is_zero() {
            return Err(TrainingError::ZeroThinkingTime);
        }
        let game_id = &game[0].position.game_id;
        if game
            .iter()
            .any(|ply| ply.position.game_id != *game_id || ply.played_move.is_empty())
            || game.windows(2).any(|pair| pair[0].side == pair[1].side)
            || game
                .iter()
                .enumerate()
                .any(|(i, ply)| game[..i].iter().any(|other| other.position == ply.position))
        {
            return Err(TrainingError::InvalidGameSequence);
        }
        if !game.iter().skip(start_ply).any(|ply| ply.side == side) {
            return Err(TrainingError::NoMovesForSelectedSide);
        }
        let cursor = start_ply;
        Ok(Self {
            game,
            side,
            cursor,
            thinking_time,
            started_at: now,
            guessed_move: None,
            audio: None,
            revealed: false,
            review: Vec::new(),
        })
    }

    pub fn current_position(&self) -> Option<&PositionId> {
        self.game.get(self.cursor).map(|ply| &ply.position)
    }

    pub fn remaining(&self, now: Instant) -> Duration {
        if self
            .game
            .get(self.cursor)
            .is_some_and(|ply| ply.side != self.side)
        {
            return self.thinking_time;
        }
        self.thinking_time
            .saturating_sub(now.saturating_duration_since(self.started_at))
    }

    pub fn phase(&self, now: Instant) -> Phase {
        if self.cursor >= self.game.len() {
            Phase::Complete
        } else if self.game[self.cursor].side != self.side {
            Phase::OpponentMove
        } else if self.revealed {
            Phase::Feedback
        } else if self.guessed_move.is_some() {
            Phase::Explaining
        } else if self.remaining(now).is_zero() {
            Phase::Choosing
        } else {
            Phase::Thinking
        }
    }

    fn check_position(&self, position: &PositionId) -> Result<(), TrainingError> {
        match self.current_position() {
            None => Err(TrainingError::Complete),
            Some(current) if current != position => Err(TrainingError::StalePosition),
            _ => Ok(()),
        }
    }

    /// `uci` must come from the legal-move adapter for `position`.
    pub fn submit_guess(
        &mut self,
        position: &PositionId,
        uci: String,
        now: Instant,
    ) -> Result<(), TrainingError> {
        self.check_position(position)?;
        if self.game[self.cursor].side != self.side {
            return Err(TrainingError::OpponentTurn);
        }
        if self.guessed_move.is_some() {
            return Err(TrainingError::GuessAlreadySubmitted);
        }
        if !self.remaining(now).is_zero() {
            return Err(TrainingError::TimerRunning);
        }
        if uci.is_empty() {
            return Err(TrainingError::GuessRequired);
        }
        self.guessed_move = Some(uci);
        Ok(())
    }

    pub fn can_attach_audio(&self, position: &PositionId) -> Result<(), TrainingError> {
        self.check_position(position)?;
        if self.revealed {
            return Err(TrainingError::AlreadyRevealed);
        }
        if self.guessed_move.is_none() {
            return Err(TrainingError::GuessRequired);
        }
        Ok(())
    }

    pub fn attached_audio_id(&self) -> Option<&str> {
        self.audio.as_ref().map(|note| note.recording_id.as_str())
    }

    pub fn can_reveal(&self, position: &PositionId) -> Result<(), TrainingError> {
        self.check_position(position)?;
        if self.revealed {
            return Err(TrainingError::AlreadyRevealed);
        }
        if self.guessed_move.is_none() {
            return Err(TrainingError::GuessRequired);
        }
        if self.audio.is_none() {
            return Err(TrainingError::AudioRequired);
        }
        Ok(())
    }

    pub fn attach_audio(
        &mut self,
        position: &PositionId,
        note: AudioNote,
    ) -> Result<(), TrainingError> {
        self.can_attach_audio(position)?;
        if note.recording_id.trim().is_empty() {
            return Err(TrainingError::AudioRequired);
        }
        self.audio = Some(note);
        Ok(())
    }

    pub fn reveal(
        &mut self,
        position: &PositionId,
        assessment: EngineAssessment,
    ) -> Result<&ReviewEntry, TrainingError> {
        self.check_position(position)?;
        if self.revealed {
            return Err(TrainingError::AlreadyRevealed);
        }
        let guessed = self
            .guessed_move
            .as_ref()
            .ok_or(TrainingError::GuessRequired)?;
        let audio = self.audio.as_ref().ok_or(TrainingError::AudioRequired)?;
        let played = &self.game[self.cursor].played_move;
        let engine_best = match assessment {
            EngineAssessment::BestMove(uci) if !uci.is_empty() => Some(uci),
            _ => None,
        };
        let verdict = if guessed == played {
            Verdict::PlayedMove
        } else if let Some(best) = &engine_best {
            if guessed == best {
                Verdict::EngineBest
            } else {
                Verdict::Incorrect
            }
        } else {
            return Err(TrainingError::EnginePending);
        };
        self.review.push(ReviewEntry {
            position: position.clone(),
            guessed_move: guessed.clone(),
            played_move: played.clone(),
            engine_best,
            verdict,
            audio: audio.clone(),
            thinking_time: self.thinking_time,
        });
        self.revealed = true;
        Ok(self.review.last().expect("review entry just appended"))
    }

    /// Show the played answer, then let the adapter present the opponent's turn.
    pub fn advance(&mut self, now: Instant) -> Result<(), TrainingError> {
        if self.cursor >= self.game.len() {
            return Err(TrainingError::Complete);
        }
        if !self.revealed {
            return Err(TrainingError::FeedbackRequired);
        }
        self.cursor += 1;
        self.started_at = now;
        self.guessed_move = None;
        self.audio = None;
        self.revealed = false;
        Ok(())
    }

    /// Play exactly one source-game reply. Thinking time starts only afterwards.
    pub fn play_opponent(
        &mut self,
        position: &PositionId,
        now: Instant,
    ) -> Result<(), TrainingError> {
        self.check_position(position)?;
        if self.game[self.cursor].side == self.side {
            return Err(TrainingError::NotOpponentTurn);
        }
        self.cursor += 1;
        self.started_at = now;
        Ok(())
    }

    /// Transcription may finish after the user advances. Bind it to its original
    /// occurrence and recording; never attach it to whichever position is current.
    pub fn finish_transcript(
        &mut self,
        position: &PositionId,
        recording_id: &str,
        text: String,
    ) -> Result<(), TrainingError> {
        if let Some(entry) = self
            .review
            .iter_mut()
            .find(|r| &r.position == position && r.audio.recording_id == recording_id)
        {
            entry.audio.transcript = Some(text);
            return Ok(());
        }
        self.check_position(position)?;
        match &mut self.audio {
            Some(note) if note.recording_id == recording_id => {
                note.transcript = Some(text);
                Ok(())
            }
            _ => Err(TrainingError::AudioRequired),
        }
    }

    pub fn score_half_points(&self) -> u32 {
        self.review
            .iter()
            .map(|entry| entry.verdict.half_points())
            .sum()
    }

    pub fn review(&self) -> &[ReviewEntry] {
        &self.review
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Vec<GamePly> {
        ["e2e4", "e7e5", "g1f3", "b8c6", "f1b5"]
            .iter()
            .enumerate()
            .map(|(i, uci)| GamePly {
                position: PositionId {
                    game_id: "master-1".into(),
                    node_id: i as u64,
                },
                side: if i % 2 == 0 { Side::White } else { Side::Black },
                played_move: (*uci).into(),
            })
            .collect()
    }

    fn session(side: Side, start: usize) -> (MasterSession, Instant) {
        let now = Instant::now();
        (
            MasterSession::new(game(), side, start, Duration::from_secs(120), now).unwrap(),
            now,
        )
    }

    fn submit(session: &mut MasterSession, now: Instant, guessed: &str) -> PositionId {
        let position = session.current_position().unwrap().clone();
        session
            .submit_guess(&position, guessed.into(), now + Duration::from_secs(120))
            .unwrap();
        session
            .attach_audio(
                &position,
                AudioNote {
                    recording_id: format!("audio-{}", position.node_id),
                    transcript: None,
                },
            )
            .unwrap();
        position
    }

    #[test]
    fn timer_is_enforced_at_submission_boundary() {
        let (mut s, now) = session(Side::White, 0);
        let p = s.current_position().unwrap().clone();
        assert_eq!(s.phase(now), Phase::Thinking);
        assert_eq!(
            s.submit_guess(&p, "e2e4".into(), now + Duration::from_secs(119)),
            Err(TrainingError::TimerRunning)
        );
        assert_eq!(s.phase(now + Duration::from_secs(120)), Phase::Choosing);
        assert_eq!(
            s.submit_guess(&p, "e2e4".into(), now + Duration::from_secs(120)),
            Ok(())
        );
    }

    #[test]
    fn opponents_first_move_precedes_timer_for_either_side() {
        for (side, start) in [(Side::Black, 0), (Side::Black, 2), (Side::White, 1)] {
            let (mut s, now) = session(side, start);
            let p = s.current_position().unwrap().clone();
            assert_eq!(p.node_id, start as u64);
            let later = now + Duration::from_secs(300);
            assert_eq!(s.phase(later), Phase::OpponentMove);
            assert_eq!(s.remaining(later), Duration::from_secs(120));
            assert_eq!(
                s.submit_guess(&p, "a2a3".into(), later),
                Err(TrainingError::OpponentTurn)
            );
            s.play_opponent(&p, later).unwrap();
            assert_eq!(s.current_position().unwrap().node_id, (start + 1) as u64);
            assert_eq!(s.phase(later), Phase::Thinking);
            assert_eq!(s.remaining(later), Duration::from_secs(120));
            assert_eq!(s.phase(later + Duration::from_secs(120)), Phase::Choosing);
            assert_eq!(
                s.play_opponent(&p, later),
                Err(TrainingError::StalePosition)
            );
            let next = s.current_position().unwrap().clone();
            assert_eq!(
                s.play_opponent(&next, later),
                Err(TrainingError::NotOpponentTurn)
            );
            assert!(s.review().is_empty());
        }
    }

    #[test]
    fn game_move_takes_precedence_over_engine_move() {
        let (mut s, now) = session(Side::White, 0);
        let p = submit(&mut s, now, "e2e4");
        assert_eq!(
            s.reveal(&p, EngineAssessment::BestMove("e2e4".into()))
                .unwrap()
                .verdict,
            Verdict::PlayedMove
        );
        assert_eq!(s.score_half_points(), 2);
        assert_eq!(
            s.reveal(&p, EngineAssessment::Pending),
            Err(TrainingError::AlreadyRevealed)
        );
        assert_eq!(s.score_half_points(), 2);
    }

    #[test]
    fn different_engine_best_earns_half_point() {
        let (mut s, now) = session(Side::White, 0);
        let p = submit(&mut s, now, "d2d4");
        assert_eq!(
            s.reveal(&p, EngineAssessment::BestMove("d2d4".into()))
                .unwrap()
                .verdict,
            Verdict::EngineBest
        );
        assert_eq!(s.score_half_points(), 1);
    }

    #[test]
    fn incorrect_guess_earns_zero_and_advances_original_game() {
        let (mut s, now) = session(Side::White, 0);
        let p = submit(&mut s, now, "a2a3");
        let result = s
            .reveal(&p, EngineAssessment::BestMove("d2d4".into()))
            .unwrap();
        assert_eq!(result.verdict, Verdict::Incorrect);
        assert_eq!(result.played_move, "e2e4");
        s.advance(now + Duration::from_secs(150)).unwrap();
        assert_eq!(s.phase(now), Phase::OpponentMove);
        let reply = s.current_position().unwrap().clone();
        assert_eq!(reply.node_id, 1);
        s.play_opponent(&reply, now + Duration::from_secs(151))
            .unwrap();
        assert_eq!(s.current_position().unwrap().node_id, 2);
        assert_eq!(s.phase(now + Duration::from_secs(150)), Phase::Thinking);
        assert_eq!(s.score_half_points(), 0);
    }

    #[test]
    fn audio_required_before_reveal_but_transcript_can_arrive_later() {
        let (mut s, now) = session(Side::White, 0);
        let p = s.current_position().unwrap().clone();
        assert_eq!(s.can_attach_audio(&p), Err(TrainingError::GuessRequired));
        assert_eq!(s.can_reveal(&p), Err(TrainingError::GuessRequired));
        assert_eq!(s.attached_audio_id(), None);
        s.submit_guess(&p, "e2e4".into(), now + Duration::from_secs(120))
            .unwrap();
        assert_eq!(s.can_attach_audio(&p), Ok(()));
        assert_eq!(s.can_reveal(&p), Err(TrainingError::AudioRequired));
        assert_eq!(
            s.reveal(&p, EngineAssessment::Pending),
            Err(TrainingError::AudioRequired)
        );
        s.attach_audio(
            &p,
            AudioNote {
                recording_id: "audio".into(),
                transcript: None,
            },
        )
        .unwrap();
        assert_eq!(s.attached_audio_id(), Some("audio"));
        assert_eq!(s.can_reveal(&p), Ok(()));
        s.reveal(&p, EngineAssessment::Pending).unwrap();
        assert_eq!(s.can_attach_audio(&p), Err(TrainingError::AlreadyRevealed));
        assert_eq!(s.can_reveal(&p), Err(TrainingError::AlreadyRevealed));
        s.advance(now + Duration::from_secs(150)).unwrap();
        s.finish_transcript(&p, "audio", "I considered e4 and d4.".into())
            .unwrap();
        assert_eq!(
            s.review()[0].audio.transcript.as_deref(),
            Some("I considered e4 and d4.")
        );
        assert_eq!(s.phase(now), Phase::OpponentMove);
        let reply = s.current_position().unwrap().clone();
        s.play_opponent(&reply, now + Duration::from_secs(151))
            .unwrap();
        assert_eq!(s.current_position().unwrap().node_id, 2);
    }

    #[test]
    fn engine_failure_does_not_mark_guess_incorrect() {
        let (mut s, now) = session(Side::White, 0);
        let p = submit(&mut s, now, "d2d4");
        assert_eq!(
            s.reveal(&p, EngineAssessment::Pending),
            Err(TrainingError::EnginePending)
        );
        assert!(s.review().is_empty());
        assert_eq!(
            s.reveal(&p, EngineAssessment::BestMove("d2d4".into()))
                .unwrap()
                .verdict,
            Verdict::EngineBest
        );
    }

    #[test]
    fn stale_position_results_cannot_change_current_prompt() {
        let (mut s, now) = session(Side::White, 0);
        let p = submit(&mut s, now, "e2e4");
        s.reveal(&p, EngineAssessment::Pending).unwrap();
        s.advance(now + Duration::from_secs(150)).unwrap();
        assert_eq!(
            s.submit_guess(&p, "e2e4".into(), now + Duration::from_secs(400)),
            Err(TrainingError::StalePosition)
        );
        assert_eq!(
            s.finish_transcript(&p, "wrong-recording", "text".into()),
            Err(TrainingError::StalePosition)
        );
    }

    #[test]
    fn final_opponent_move_is_played_before_completing_session() {
        let (mut s, now) = session(Side::Black, 3);
        let p = submit(&mut s, now, "b8c6");
        s.reveal(&p, EngineAssessment::Pending).unwrap();
        s.advance(now + Duration::from_secs(150)).unwrap();
        assert_eq!(s.phase(now), Phase::OpponentMove);
        let reply = s.current_position().unwrap().clone();
        assert_eq!(reply.node_id, 4);
        s.play_opponent(&reply, now + Duration::from_secs(151))
            .unwrap();
        assert_eq!(s.phase(now), Phase::Complete);
        assert_eq!(s.current_position(), None);
        assert_eq!(s.advance(now), Err(TrainingError::Complete));
    }
}
