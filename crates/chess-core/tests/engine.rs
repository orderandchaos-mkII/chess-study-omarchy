use chess_core::{
    chess,
    engine::{self, EngineRequest},
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

fn request() -> EngineRequest {
    EngineRequest {
        initial_fen: chess::START_FEN.into(),
        moves: vec!["e2e4".into(), "e7e5".into(), "g1f3".into()],
        nodes: Some(20_000),
        elo: None,
    }
}

#[test]
fn illegal_history_is_rejected_before_starting_an_engine() {
    let mut request = request();
    request.moves.push("e7e4".into());
    let error = engine::analyze(
        &PathBuf::from("/no-engine"),
        &request,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(!error.contains("No such file"));
}

#[test]
#[ignore = "requires CHESS_STUDY_TEST_ENGINE pointing to a native UCI engine"]
fn native_engine_returns_a_legal_move_with_known_history() {
    let path = PathBuf::from(std::env::var_os("CHESS_STUDY_TEST_ENGINE").expect("Set engine path"));
    let request = request();
    let result = engine::analyze(&path, &request, &AtomicBool::new(false)).unwrap();
    let mut fen = request.initial_fen.clone();
    for uci in &request.moves {
        fen = chess::play(&fen, uci).unwrap().fen;
    }
    assert!(chess::play(&fen, &result.best_move).is_ok());
    assert!(result.depth > 0);
    for uci in &result.pv {
        fen = chess::play(&fen, uci).expect("PV must remain legal").fen;
    }
    eprintln!(
        "{} depth {} in {} ms",
        result.san, result.depth, result.elapsed_ms
    );
}

#[test]
#[ignore = "requires CHESS_STUDY_TEST_ENGINE pointing to a native UCI engine"]
fn review_engine_returns_two_distinct_comparable_lines() {
    let path = PathBuf::from(std::env::var_os("CHESS_STUDY_TEST_ENGINE").unwrap());
    let result = engine::analyze_review(&path, &request(), &AtomicBool::new(false)).unwrap();
    assert_eq!(result.variations.len(), 2);
    assert_eq!(result.variations[0].depth, result.variations[1].depth);
    assert_eq!(result.variations[0].pv[0], result.best_move);
    assert_ne!(result.variations[0].pv[0], result.variations[1].pv[0]);
    for v in result.variations {
        let mut fen = chess::START_FEN.to_string();
        for u in request().moves.iter().chain(v.pv.iter()) {
            fen = chess::play(&fen, u).unwrap().fen;
        }
    }
}

#[test]
#[ignore = "requires CHESS_STUDY_TEST_ENGINE pointing to a native UCI engine"]
fn native_engine_cancellation_returns_promptly() {
    let path = PathBuf::from(std::env::var_os("CHESS_STUDY_TEST_ENGINE").expect("Set engine path"));
    let mut request = request();
    request.nodes = Some(5_000_000);
    let cancel = Arc::new(AtomicBool::new(false));
    let signal = cancel.clone();
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        signal.store(true, Ordering::Relaxed);
    });
    let started = Instant::now();
    let result = engine::analyze(&path, &request, &cancel);
    worker.join().unwrap();
    assert_eq!(result.unwrap_err(), "Analysis cancelled");
    assert!(started.elapsed() < Duration::from_secs(2));
}
