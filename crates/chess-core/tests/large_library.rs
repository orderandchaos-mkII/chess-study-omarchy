use chess_core::{chess, store};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires CHESS_STUDY_TEST_DATABASE with the large reference corpus"]
fn a_running_database_search_can_be_cancelled() {
    let path =
        PathBuf::from(std::env::var_os("CHESS_STUDY_TEST_DATABASE").expect("Set database path"));
    let flag = Arc::new(AtomicBool::new(false));
    let signal = flag.clone();
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(25));
        signal.store(true, Ordering::Relaxed);
    });
    let start = Instant::now();
    let result = store::search(
        &path,
        &store::Filters {
            collection: "Database2022".into(),
            fen: Some(chess::START_FEN.into()),
            annotation: Some("chess-study-nonmatching-cancellation-probe".into()),
            ..Default::default()
        },
        flag,
    );
    worker.join().unwrap();
    let elapsed = start.elapsed();
    assert!(result.unwrap_err().contains("interrupt"));
    assert!(
        elapsed < Duration::from_secs(2),
        "Cancellation took {elapsed:?}"
    );
    eprintln!("Cancelled real corpus search in {elapsed:?}");
}

#[test]
#[ignore = "requires CHESS_STUDY_TEST_DATABASE with the large reference corpus"]
fn a_running_popular_line_search_can_be_cancelled() {
    let path =
        PathBuf::from(std::env::var_os("CHESS_STUDY_TEST_DATABASE").expect("Set database path"));
    let flag = Arc::new(AtomicBool::new(false));
    let signal = flag.clone();
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(25));
        signal.store(true, Ordering::Relaxed);
    });
    let start = Instant::now();
    let result = store::popular_lines(
        &path,
        &store::Filters {
            collection: "Database2022".into(),
            fen: Some(chess::START_FEN.into()),
            annotation: Some("chess-study-nonmatching-line-cancellation-probe".into()),
            ..Default::default()
        },
        flag,
    );
    worker.join().unwrap();
    let elapsed = start.elapsed();
    assert!(result.unwrap_err().contains("interrupt"));
    assert!(
        elapsed < Duration::from_secs(2),
        "Line cancellation took {elapsed:?}"
    );
    eprintln!("Cancelled real corpus line search in {elapsed:?}");
}
