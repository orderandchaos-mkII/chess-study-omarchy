use super::*;
use crate::personal_analysis::assess;
use serde_json::json;
fn cp(value: i32, best: &str) -> Evaluation {
    Evaluation {
        cp_white: Some(value),
        mate_white: None,
        best: best.into(),
        depth: 18,
    }
}
fn fixture() -> (Game, Value) {
    let mut g = Game::new(chess::START_FEN).unwrap();
    let a = g.add_move(0, "a2a3").unwrap();
    let b = g.add_move(a, "a7a6").unwrap();
    let mut white = json!(assess(
        0,
        a,
        "white",
        "a2a3",
        "a3",
        "e4",
        cp(0, "e2e4"),
        cp(-400, "e7e5")
    ));
    white["pv"] = json!(["e2e4", "e7e5", "g1f3"]);
    let black = json!(assess(
        a,
        b,
        "black",
        "a7a6",
        "a6",
        "e5",
        cp(-400, "e7e5"),
        cp(0, "g1f3")
    ));
    (g, json!({"moves":[white,black],"summary":{}}))
}
fn db() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    c.execute_batch(SCHEMA).unwrap();
    c.execute_batch(REPLAY_SCHEMA).unwrap();
    c.execute_batch(discovery::SCHEMA).unwrap();
    c
}
fn card() -> Exercise {
    let (g, data) = fixture();
    extract(&g, &data, "white", "Own game", "/reviews/1")
        .unwrap()
        .remove(0)
}
#[test]
fn extraction_only_uses_the_attributed_players_mainline_and_full_history() {
    let (g, data) = fixture();
    let white = extract(&g, &data, "white", "game", "").unwrap();
    let black = extract(&g, &data, "black", "game", "").unwrap();
    assert_eq!(white.len(), 1);
    assert_eq!(black.len(), 1);
    assert_eq!(white[0].node, 0);
    assert_eq!(black[0].node, 1);
    assert_eq!(black[0].history, vec!["a2a3"]);
    assert_eq!(black[0].side, "black");
    assert!(black[0].avoidance());
    assert!(extract(&g, &data, "unknown", "game", "").is_err());
    let mut variation = g.clone();
    let v = variation.add_move(0, "h2h3").unwrap();
    let mut data = data;
    data["moves"][0]["node"] = json!(v);
    assert!(
        extract(&variation, &data, "white", "game", "")
            .unwrap()
            .is_empty()
    );
}
#[test]
fn answers_are_private_owner_scoped_idempotent_and_progress_is_per_mode() {
    let c = db();
    let e = card();
    sync(&c, 7, "game:1", "v1", std::slice::from_ref(&e)).unwrap();
    let id = start(&c, 7, "avoidance", 10).unwrap().unwrap();
    assert_eq!(start(&c, 7, "avoidance", 11).unwrap(), Some(id));
    assert!(load(&c, 8, id).is_err());
    let public = serde_json::to_value(view(&load(&c, 7, id).unwrap()).unwrap()).unwrap();
    assert!(public.get("best").is_none());
    assert!(public.get("pv").is_none());
    assert!(public["feedback"].is_null());
    assert!(!public.to_string().contains("reviews/1"));
    assert!(submit(&c, 7, id, 0, "e2e5", false, 20).is_err());
    assert!(!submit(&c, 7, id, 0, "e2e4", false, 20).unwrap());
    assert!(!submit(&c, 7, id, 0, "a2a3", false, 21).unwrap());
    assert!(load(&c, 7, id).unwrap().feedback.unwrap().correct);
    assert_eq!(stats(&c, 7).unwrap()[1].answered, 1);
    assert_eq!(stats(&c, 7).unwrap()[0].answered, 0);
    let next = start(&c, 7, "avoidance", 30).unwrap().unwrap();
    assert_ne!(next, id);
    assert!(!submit(&c, 7, next, 0, "", true, 40).unwrap());
    assert_eq!(stats(&c, 7).unwrap()[1].correct, 1);
}
#[test]
fn safe_alternatives_and_mates_use_mover_perspective() {
    let mut e = card();
    let improved = judge(&e, "g1f3", &cp(0, "e2e4"), &cp(-100, "")).unwrap();
    assert!(improved.correct);
    assert!(improved.explanation.contains("Better options"));
    let mut original = e.clone();
    original.after = cp(-80, "");
    assert!(
        !judge(&original, "g1f3", &cp(0, "e2e4"), &cp(-100, ""))
            .unwrap()
            .correct
    );
    assert!(
        judge(&e, "g1f3", &cp(0, "e2e4"), &cp(-20, ""))
            .unwrap()
            .correct
    );
    assert!(
        !judge(&e, "g1f3", &cp(0, "e2e4"), &cp(-150, ""))
            .unwrap()
            .correct
    );
    e.side = "black".into();
    e.fen = chess::play(chess::START_FEN, "a2a3").unwrap().fen;
    e.after = cp(400, "");
    assert!(
        judge(&e, "g8f6", &cp(0, "e7e5"), &cp(20, ""))
            .unwrap()
            .correct
    );
    let mate = Evaluation {
        cp_white: None,
        mate_white: Some(-3),
        best: "".into(),
        depth: 18,
    };
    assert!(judge(&e, "g8f6", &mate, &cp(-1500, "")).unwrap().correct);
    assert!(!judge(&e, "g8f6", &mate, &cp(-900, "")).unwrap().correct);
    assert!(judge(&e, "g8f6", &mate, &mate).unwrap().correct);
}
#[test]
fn gym_games_can_be_extended_in_repertoire_and_solutions_require_explicit_reveal() {
    let c = db();
    sync(&c, 7, "game:1", "v1", &[card()]).unwrap();
    let id = start(&c, 7, "avoidance", 10).unwrap().unwrap();
    let initial = view(&load(&c, 7, id).unwrap()).unwrap();
    let mut game: Game =
        serde_json::from_value(serde_json::to_value(&initial.game).unwrap()).unwrap();
    assert_eq!(game.add_move(0, "e2e4").unwrap(), 1);
    submit(&c, 7, id, 0, "a2a3", false, 20).unwrap();
    let completed = view(&load(&c, 7, id).unwrap()).unwrap();
    assert!(completed.solution.is_none());
    assert!(completed.feedback.as_ref().unwrap().best.is_empty());
    assert!(completed.feedback.as_ref().unwrap().continuation.is_empty());
    assert_eq!(completed.game.nodes[1].uci, "a2a3");
    let before = stats(&c, 7).unwrap()[1].answered;
    submit(&c, 7, id, 0, "", true, 30).unwrap();
    let revealed = view(&load(&c, 7, id).unwrap()).unwrap();
    assert_eq!(revealed.solution.unwrap().nodes[1].uci, "e2e4");
    assert_eq!(stats(&c, 7).unwrap()[1].answered, before);
}
#[test]
fn alternative_tactical_moves_are_evaluated_instead_of_rejected_by_line_matching() {
    let c = db();
    let mut e = mate_card();
    e.tactic = Some(tactics::Solution {
        line: e.pv.clone(),
        gain: 0,
        mate: true,
    });
    sync(&c, 7, "game:2", "v1", &[e]).unwrap();
    let id = start(&c, 7, "tactics", 10).unwrap().unwrap();
    assert!(submit(&c, 7, id, 0, "a2b3", false, 20).unwrap());
    let a = load(&c, 7, id).unwrap();
    assert_eq!(a.state, "checking");
    assert_eq!(stats(&c, 7).unwrap()[0].answered, 0);
    let v = view(&a).unwrap();
    assert_eq!(v.game.nodes[1].uci, "a2b3");
    assert!(v.solution.is_none());
}
#[test]
fn discovery_caches_empty_results_and_keeps_verified_puzzles_after_the_window_moves() {
    let c = db();
    let source = discovery::Source {
        key: "game:1".into(),
        game: Game::new(chess::START_FEN).unwrap(),
        side: "white".into(),
        title: "Fixture".into(),
        url: String::new(),
        review: None,
    };
    discovery::start(&c, 7, std::slice::from_ref(&source), "first").unwrap();
    let work = discovery::next(&c, 7, "engine-a").unwrap().unwrap();
    assert!(!work.cached);
    let mut e = mate_card();
    e.tactic = Some(tactics::Solution {
        line: e.pv.clone(),
        gain: 0,
        mate: true,
    });
    discovery::commit(
        &c,
        discovery::Output {
            work,
            exercises: vec![e],
        },
    )
    .unwrap();
    assert_eq!(discovery::status(&c, 7).unwrap().unwrap().saved, 1);
    assert_eq!(stats(&c, 7).unwrap()[0].available, 1);
    assert_eq!(stats(&c, 7).unwrap()[1].available, 0);
    discovery::start(&c, 7, std::slice::from_ref(&source), "second").unwrap();
    let work = discovery::next(&c, 7, "engine-a").unwrap().unwrap();
    assert!(work.cached);
    discovery::commit(
        &c,
        discovery::search(work, Path::new("missing-engine"), &AtomicBool::new(false)).unwrap(),
    )
    .unwrap();
    assert_eq!(discovery::status(&c, 7).unwrap().unwrap().saved, 0);
    // Switching engines must invalidate cached tactic scans.
    discovery::start(&c, 7, std::slice::from_ref(&source), "second-engine").unwrap();
    assert!(!discovery::next(&c, 7, "engine-b").unwrap().unwrap().cached);
    discovery::fail(&c, 7, "done").unwrap();
    let newer = discovery::Source {
        key: "game:2".into(),
        ..source
    };
    discovery::start(&c, 7, std::slice::from_ref(&newer), "third").unwrap();
    let work = discovery::next(&c, 7, "engine-a").unwrap().unwrap();
    discovery::commit(
        &c,
        discovery::Output {
            work,
            exercises: vec![],
        },
    )
    .unwrap();
    assert_eq!(stats(&c, 7).unwrap()[0].available, 1);
    discovery::start(&c, 7, std::slice::from_ref(&newer), "fourth").unwrap();
    assert!(discovery::next(&c, 7, "engine-a").unwrap().unwrap().cached);
    assert!(discovery::start(&c, 8, &vec![newer; 41], "too-many").is_err());
    assert!(discovery::status(&c, 8).unwrap().is_none());
    assert!(
        c.execute(
            "INSERT INTO gym_scans(owner,generation,state,sources) VALUES(9,'g','bogus','[]')",
            [],
        )
        .is_err()
    );
}
#[test]
fn tactics_alternatives_reject_inaccuracies_even_when_better_than_ply0_blunder() {
    let c = db();
    let mut e = card();
    e.tactic = Some(tactics::Solution {
        line: vec!["e2e4".into(), "e7e5".into(), "g1f3".into()],
        gain: 3,
        mate: false,
    });
    sync(&c, 7, "game:3", "v1", &[e]).unwrap();
    let id = start(&c, 7, "tactics", 10).unwrap().unwrap();
    assert!(submit(&c, 7, id, 0, "g1f3", false, 20).unwrap());
    let attempt = load(&c, 7, id).unwrap();
    let mut call = 0;
    let feedback = check_with(&attempt, &mut |_, _| {
        call += 1;
        Ok(EngineResult {
            best_move: if call == 1 {
                "e2e4".into()
            } else {
                "e7e5".into()
            },
            san: String::new(),
            depth: 18,
            score_cp: Some(if call == 1 { 0 } else { 100 }),
            mate: None,
            pv: vec![],
            variations: vec![],
            elapsed_ms: 0,
            effective_elo: None,
        })
    })
    .unwrap();
    assert!(!feedback.correct);
}
#[test]
fn material_opportunities_can_qualify_even_when_win_chance_grades_are_positive() {
    let (g, mut data) = fixture();
    data["moves"][0]["before"]["cp_white"] = json!(1600);
    data["moves"][0]["after"]["cp_white"] = json!(1200);
    let cards = extract(&g, &data, "white", "game", "").unwrap();
    assert_eq!(cards.len(), 1);
    assert!(cards[0].tactical());
    assert!(!cards[0].avoidance());
}
fn mate_card() -> Exercise {
    let fen = chess::play(
        "q3k1nr/1pp1nQpp/3p4/1P2p3/4P3/B1PP1b2/B5PP/5K2 b k - 0 17",
        "e8d7",
    )
    .unwrap()
    .fen;
    let mut e = card();
    e.fen = fen.clone();
    e.initial_fen = fen;
    e.history.clear();
    e.best = "a2e6".into();
    e.played = "a2b3".into();
    e.before = Evaluation {
        cp_white: None,
        mate_white: Some(2),
        best: e.best.clone(),
        depth: 18,
    };
    e.pv = vec!["a2e6".into(), "d7d8".into(), "f7f8".into()];
    e
}
#[test]
fn tactics_require_the_whole_line_resume_and_do_not_expose_future_replies() {
    let c = db();
    let mut e = mate_card();
    e.tactic = Some(tactics::Solution {
        line: e.pv.clone(),
        gain: 0,
        mate: true,
    });
    sync(&c, 7, "game:2", "v1", &[e]).unwrap();
    let id = start(&c, 7, "tactics", 10).unwrap().unwrap();
    assert_eq!(load(&c, 7, id).unwrap().state, "choosing");
    assert!(!submit(&c, 7, id, 0, "a2e6", false, 20).unwrap());
    let a = load(&c, 7, id).unwrap();
    assert_eq!(a.state, "choosing");
    assert_eq!(a.cursor, 2);
    assert_eq!(stats(&c, 7).unwrap()[0].answered, 0);
    let public = view(&a).unwrap();
    assert_eq!(public.played, "Be6+ Kd8");
    assert!(public.feedback.is_none());
    assert!(
        serde_json::to_value(&public)
            .unwrap()
            .get("solution")
            .is_none()
    );
    submit(&c, 7, id, 0, "a2e6", false, 21).unwrap();
    assert_eq!(load(&c, 7, id).unwrap().cursor, 2);
    action(&c, &a, "restart", 0, "", 21).unwrap();
    assert_eq!(load(&c, 7, id).unwrap().cursor, 2);
    action(&c, &a, "restart", 2, "", 21).unwrap();
    let restarted = view(&load(&c, 7, id).unwrap()).unwrap();
    assert_eq!(restarted.game.nodes.len(), 1);
    assert_eq!(restarted.cursor, 0);
    assert!(restarted.solution.is_none());
    assert_eq!(stats(&c, 7).unwrap()[0].answered, 0);
    submit(&c, 7, id, 0, "a2e6", false, 21).unwrap();
    submit(&c, 7, id, 2, "f7f8", false, 22).unwrap();
    let a = load(&c, 7, id).unwrap();
    assert_eq!(a.state, "complete");
    assert!(a.feedback.unwrap().correct);
    assert!(view(&load(&c, 7, id).unwrap()).unwrap().board.checkmate);
}
#[test]
fn unverified_candidates_never_enter_the_tactics_pool_or_change_blunder_practice() {
    let c = db();
    let e = mate_card();
    sync(&c, 7, "game:2", "v1", &[e]).unwrap();
    let avoidance = start(&c, 7, "avoidance", 10).unwrap().unwrap();
    assert!(start(&c, 7, "tactics", 11).unwrap().is_none());
    assert_eq!(stats(&c, 7).unwrap()[0].available, 0);
    assert_eq!(load(&c, 7, avoidance).unwrap().state, "choosing");
    assert_eq!(start(&c, 7, "avoidance", 12).unwrap(), Some(avoidance));
}
#[test]
fn reimporting_a_review_preserves_attempt_snapshots_and_queue_rotation() {
    let c = db();
    let mut e = card();
    sync(&c, 7, "game:1", "v1", std::slice::from_ref(&e)).unwrap();
    e.node = 2;
    sync(&c, 7, "game:2", "v1", &[e.clone()]).unwrap();
    let id = start(&c, 7, "avoidance", 10).unwrap().unwrap();
    let original = load(&c, 7, id).unwrap().exercise.best;
    e.best = "g1f3".into();
    sync(&c, 7, "game:1", "v2", &[e]).unwrap();
    assert_eq!(load(&c, 7, id).unwrap().exercise.best, original);
    submit(&c, 7, id, 0, "", true, 20).unwrap();
    let next = start(&c, 7, "avoidance", 20).unwrap().unwrap();
    assert_eq!(load(&c, 7, next).unwrap().exercise.node, 2);
}
#[test]
fn replay_uses_the_original_position_and_leaves_scores_and_queue_order_intact() {
    let c = db();
    let mut exercise = card();
    sync(&c, 7, "game:1", "v1", &[exercise.clone()]).unwrap();
    sync(&c, 7, "game:2", "v1", &[exercise.clone()]).unwrap();
    let first = start(&c, 7, "avoidance", 1).unwrap().unwrap();
    submit(&c, 7, first, 0, "a2a3", false, 2).unwrap();
    submit(&c, 7, first, 0, "", true, 3).unwrap();
    let original = load(&c, 7, first).unwrap();
    exercise.best = "d2d4".into();
    sync(&c, 7, "game:1", "v2", &[exercise]).unwrap();
    let second = start(&c, 7, "avoidance", 4).unwrap().unwrap();
    let again = replay(&c, &original, 5).unwrap();
    assert_eq!(replay(&c, &original, 6).unwrap(), again);
    assert_ne!(again, first);
    assert!(load(&c, 8, again).is_err());
    let a = load(&c, 7, again).unwrap();
    assert_eq!(a.exercise.best, original.exercise.best);
    let v = view(&a).unwrap();
    assert!(v.replay && v.feedback.is_none() && v.solution.is_none());
    assert_eq!(v.board.fen, original.exercise.fen);
    assert_eq!(start(&c, 7, "avoidance", 7).unwrap(), Some(second));
    submit(&c, 7, second, 0, "e2e4", false, 8).unwrap();
    submit(&c, 7, again, 0, "e2e4", false, 9).unwrap();
    let result = load(&c, 7, again).unwrap();
    assert!(result.feedback.as_ref().unwrap().correct);
    assert!(!load(&c, 7, first).unwrap().feedback.unwrap().correct);
    let progress = &stats(&c, 7).unwrap()[1];
    assert_eq!(
        (progress.answered, progress.correct, progress.unseen),
        (2, 1, 0)
    );
    let next = start(&c, 7, "avoidance", 10).unwrap().unwrap();
    assert_eq!(load(&c, 7, next).unwrap().exercise.best, "d2d4");
    let repeated = replay(&c, &result, 11).unwrap();
    assert_ne!(repeated, again);
    assert_eq!(load(&c, 7, repeated).unwrap().replay_of, Some(first));
}
#[test]
#[ignore = "requires CHESS_STUDY_TEST_ENGINE pointing to a native UCI engine"]
fn real_engine_finds_a_fork_line_with_a_net_gain_above_two() {
    let path = std::env::var_os("CHESS_STUDY_TEST_ENGINE")
        .expect("Set CHESS_STUDY_TEST_ENGINE to run this test");
    let path = Path::new(&path);
    let mut e = card();
    e.fen = "4k1q1/7p/8/3N4/8/8/P7/4K3 w - - 0 1".into();
    e.initial_fen = e.fen.clone();
    e.history.clear();
    e.best = "d5f6".into();
    e.played = "a2a3".into();
    let solution = tactics::prepare(&e, path, &AtomicBool::new(false))
        .unwrap()
        .expect("forced fork");
    assert!(solution.gain > 2);
    assert!(solution.line.len() >= 3);
    assert!(!solution.mate);
}
#[test]
#[ignore = "requires CHESS_STUDY_TEST_ENGINE pointing to a native UCI engine"]
fn real_discovery_analyzes_unreviewed_games_and_saves_only_verified_tactics() {
    let path = std::env::var_os("CHESS_STUDY_TEST_ENGINE")
        .expect("Set CHESS_STUDY_TEST_ENGINE to run this test");
    let e = mate_card();
    let mut game = Game::new(&e.fen).unwrap();
    game.add_move(0, &e.played).unwrap();
    let source = discovery::Source {
        key: "game:1".into(),
        game,
        side: e.side,
        title: e.title,
        url: String::new(),
        review: None,
    };
    let work = discovery::Work {
        owner: 7,
        generation: "test".into(),
        index: 0,
        source,
        engine: "test-engine".into(),
        cached: false,
    };
    let output = discovery::search(work, Path::new(&path), &AtomicBool::new(false)).unwrap();
    assert!(!output.exercises.is_empty());
    for e in output.exercises {
        let solution = e.tactic.unwrap();
        assert!(solution.mate || solution.gain > 2);
    }
    let mut game = Game::new(chess::START_FEN).unwrap();
    game.add_move(0, "e2e4").unwrap();
    let source = discovery::Source {
        key: "game:2".into(),
        game,
        side: "white".into(),
        title: "Quiet game".into(),
        url: String::new(),
        review: None,
    };
    let work = discovery::Work {
        owner: 7,
        generation: "test".into(),
        index: 1,
        source,
        engine: "test-engine".into(),
        cached: false,
    };
    assert!(
        discovery::search(work, Path::new(&path), &AtomicBool::new(false))
            .unwrap()
            .exercises
            .is_empty()
    );
}
#[test]
#[ignore = "requires CHESS_STUDY_TEST_ENGINE pointing to a native UCI engine"]
fn real_engine_validates_a_complete_mate_and_rejects_a_quiet_position() {
    let path = std::env::var_os("CHESS_STUDY_TEST_ENGINE")
        .expect("Set CHESS_STUDY_TEST_ENGINE to run this test");
    let path = Path::new(&path);
    let cancel = AtomicBool::new(false);
    let e = mate_card();
    let solution = tactics::prepare(&e, path, &cancel)
        .unwrap()
        .expect("mate line");
    assert!(solution.mate);
    assert!(solution.line.len() >= 3);
    let mut fen = e.fen.clone();
    for u in solution.line {
        fen = chess::play(&fen, &u).unwrap().fen;
    }
    assert!(chess::board_state(&fen).unwrap().checkmate);
    assert!(tactics::prepare(&card(), path, &cancel).unwrap().is_none());
}
