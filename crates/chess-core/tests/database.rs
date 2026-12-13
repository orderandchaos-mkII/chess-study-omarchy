use chess_core::{chess, store};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::{SystemTime, UNIX_EPOCH},
};

const PGN: &str = r#"[Event "First"]
[White "Target"]
[Black "Opponent"]
[ECO "A04"]
[Result "1-0"]

1. Nf3 Nf6 2. g3 g6 3. Bg2 1-0

[Event "Transposed"]
[White "Other"]
[Black "Target"]
[ECO "A00"]
[Result "1/2-1/2"]

1. g3 g6 2. Nf3 Nf6 3. Bg2 1/2-1/2

[Event "Variation"]
[White "Target"]
[Black "Opponent"]
[Result "*"]

1. e4 (1. d4 {Queen pawn} d5) e5 *
"#;

fn fixture() -> (PathBuf, PathBuf) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-data")
        .join(format!(
            "{}-{}-{serial}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("test.sqlite");
    let pgn = dir.join("input.pgn");
    std::fs::write(&pgn, PGN).unwrap();
    store::initialize(&db).unwrap();
    (db, pgn)
}

#[test]
fn empty_databases_remain_selectable_and_counts_track_imports() {
    let (db, pgn) = fixture();
    store::create_database(&db, "Personal games").unwrap();
    assert_eq!(
        store::collections(&db).unwrap(),
        vec![("Personal games".into(), 0)]
    );
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(
        store::collections(&db).unwrap(),
        vec![("Masters".into(), 3), ("Personal games".into(), 0)]
    );
    assert!(store::create_database(&db, "Masters").is_err());
    store::initialize(&db).unwrap();
    assert_eq!(store::collections(&db).unwrap()[0].1, 3);
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}
fn query(db: &std::path::Path, f: store::Filters) -> store::SearchResult {
    store::search(db, &f, Arc::new(AtomicBool::new(false))).unwrap()
}

#[test]
fn mainline_lengths_filter_before_pagination_and_refresh_legacy_cached_pages() {
    let (db, pgn) = fixture();
    let text=(0..90).map(|i|format!("[Event \"Length test\"]\n[SourceRecord \"{i}\"]\n[TimeControl \"{}\"]\n[Result \"1-0\"]\n\n{} 1-0\n\n",
        if i%5==0{"600+5"}else{"7200"},
        ["1. e4 (1. d4 d5 2. c4 e6 3. Nc3 Nf6) e5 2. Nf3","1. e4 e5 2. Nf3 Nc6","1. e4 e5 2. Nf3 Nc6 3. Bb5"][i%3])).collect::<String>();
    std::fs::write(&pgn, text).unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    store::import(&db, &pgn, "Personal", &AtomicBool::new(false), |_| {}).unwrap();
    let base = store::Filters {
        collection: "Masters".into(),
        fen: Some(chess::START_FEN.into()),
        games_only: true,
        max_plies: Some(4),
        ..Default::default()
    };
    let first = query(&db, base.clone());
    assert_eq!(first.total, 60);
    assert_eq!(first.outcomes.white, 60);
    assert_eq!(first.games.len(), 50);
    assert!(first.games.iter().all(|g| g.plies == 3 || g.plies == 4));
    for summary in &first.games {
        assert_eq!(
            summary.plies as usize,
            store::load_game(&db, summary.id).unwrap().mainline().len() - 1
        );
    }
    let second = query(
        &db,
        store::Filters {
            offset: 50,
            ..base.clone()
        },
    );
    assert_eq!(second.games.len(), 10);
    assert_eq!(second.total, 60);
    assert!(
        second
            .games
            .iter()
            .all(|g| !first.games.iter().any(|a| a.id == g.id))
    );
    // Cached pages from older app versions omitted plies. Counts are hydrated,
    // without parsing PGNs or rebuilding the position cache.
    let connection = rusqlite::Connection::open(&db).unwrap();
    let (key, data): (String, String) = connection
        .query_row(
            "SELECT filter,data FROM filtered_summaries WHERE collection='Masters'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let mut old: serde_json::Value = serde_json::from_str(&data).unwrap();
    for g in old["first_page"].as_array_mut().unwrap() {
        g.as_object_mut().unwrap().remove("plies");
    }
    connection
        .execute(
            "UPDATE filtered_summaries SET data=? WHERE collection='Masters' AND filter=?",
            rusqlite::params![old.to_string(), key],
        )
        .unwrap();
    let cached = query(&db, base.clone());
    assert!(cached.cache_hit);
    assert_eq!(
        serde_json::to_value(&first.games).unwrap(),
        serde_json::to_value(&cached.games).unwrap()
    );
    assert_eq!(
        query(
            &db,
            store::Filters {
                min_plies: Some(3),
                ..base.clone()
            }
        )
        .total,
        60
    );
    assert_eq!(
        query(
            &db,
            store::Filters {
                max_plies: Some(2),
                ..base.clone()
            }
        )
        .total,
        0
    );
    assert_eq!(
        query(
            &db,
            store::Filters {
                max_plies: None,
                ..base.clone()
            }
        )
        .total,
        90
    );
    assert_eq!(
        query(
            &db,
            store::Filters {
                fen: None,
                ..base.clone()
            }
        )
        .total,
        60
    );
    let filtered = store::Filters {
        fen: Some(chess::play(chess::START_FEN, "e2e4").unwrap().fen),
        time_category: Some("classical".into()),
        result: Some("1-0".into()),
        ..base
    };
    assert_eq!(query(&db, filtered.clone()).total, 48);
    let lines = store::popular_lines(&db, &filtered, Arc::new(AtomicBool::new(false))).unwrap();
    assert_eq!(lines.lines.iter().map(|l| l.games).sum::<u64>(), 48);
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn recovered_tournament_clocks_reclassify_searches_atomically_and_survive_export_and_repair() {
    let (db, pgn) = fixture();
    std::fs::write(&pgn,"[Event \"Candidates\"]\n[SourceRecord \"0\"]\n\n1. e4 e5 *\n\n[Event \"Cup playoff\"]\n[SourceRecord \"1\"]\n\n1. e4 e5 *").unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let base = store::Filters {
        collection: "Masters".into(),
        fen: Some(chess::START_FEN.into()),
        ..Default::default()
    };
    let classical = store::Filters {
        time_category: Some("classical".into()),
        ..base.clone()
    };
    let rapid = store::Filters {
        time_category: Some("rapid".into()),
        ..base.clone()
    };
    assert_eq!(query(&db, classical.clone()).total, 0);
    assert_eq!(query(&db, rapid.clone()).total, 0);
    assert!(
        store::popular_lines(&db, &classical, Arc::new(AtomicBool::new(false)))
            .unwrap()
            .lines
            .is_empty()
    );
    let metadata = db.with_extension("jsonl");
    let first = "{\"source_record\":0,\"event\":\"Candidates\",\"time_control\":\"normal\"}\n";
    std::fs::write(
        &metadata,
        format!(
            "{first}{{\"source_record\":1,\"event\":\"Wrong event\",\"time_control\":\"rapid\"}}\n"
        ),
    )
    .unwrap();
    assert!(store::restore_tournament_clocks(&db, "Masters", &metadata).is_err());
    assert_eq!(query(&db, classical.clone()).total, 0); // First row also rolled back.
    std::fs::write(
        &metadata,
        format!(
            "{first}{{\"source_record\":1,\"event\":\"Cup playoff\",\"time_control\":\"rapid\"}}\n"
        ),
    )
    .unwrap();
    assert_eq!(
        store::restore_tournament_clocks(&db, "Masters", &metadata).unwrap(),
        2
    );
    let games = query(&db, classical.clone());
    assert_eq!(games.total, 1);
    assert!(!games.cache_hit);
    assert_eq!(games.games[0].time_source, "tournament");
    assert_eq!(query(&db, rapid).total, 1);
    assert_eq!(
        store::popular_lines(&db, &classical, Arc::new(AtomicBool::new(false)))
            .unwrap()
            .lines[0]
            .games,
        1
    );
    let exported = store::load_game(&db, games.games[0].id).unwrap();
    assert_eq!(exported.headers["EventTimeControl"], "normal");
    std::fs::write(&pgn, exported.to_pgn()).unwrap();
    store::import(&db, &pgn, "Copy", &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(
        query(
            &db,
            store::Filters {
                collection: "Copy".into(),
                ..classical.clone()
            }
        )
        .total,
        1
    );
    std::fs::write(
        &pgn,
        "[Event \"Candidates\"]\n[SourceRecord \"0\"]\n\n1. d4 d5 *",
    )
    .unwrap();
    assert_eq!(
        store::repair_import(&db, &pgn, "Masters").unwrap().imported,
        1
    );
    assert_eq!(query(&db, classical).total, 1);
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn popular_lines_rank_played_sequences_with_unique_game_results_and_shared_filters() {
    let (db, pgn) = fixture();
    // e4 is the most popular first move, but the full d4 sequence leads.
    let mut input = String::new();
    for (moves, count, result, control) in [
        ("1. d4 d5 2. c4", 5, "1-0", "900"),
        ("1. e4 e5 2. Nf3", 4, "0-1", "300"),
        ("1. e4 c5 2. Nf3", 3, "1/2-1/2", "900"),
        ("1. c4 e5 2. Nc3", 2, "*", "900"),
    ] {
        for i in 0..count {
            input += &format!(
                "[Event \"{moves} {i}\"]\n[White \"Target\"]\n[TimeControl \"{control}\"]\n[Result \"{result}\"]\n\n{moves} {result}\n\n"
            );
        }
    }
    input += "[Event \"Repeating\"]\n[Result \"1-0\"]\n\n1. Nf3 Nf6 2. Ng1 Ng8 3. Nf3 Nf6 4. Ng1 Ng8 5. e4 e5 1-0\n\n";
    input += "[Event \"Analysis\"]\n\n1. a3 (1. d4 d5 2. c4) *\n";
    std::fs::write(&pgn, input).unwrap();
    assert_eq!(
        store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {})
            .unwrap()
            .imported,
        16
    );
    let base = store::Filters {
        collection: "Masters".into(),
        fen: Some(chess::START_FEN.into()),
        variations: true,
        ..Default::default()
    };
    let lines = |f: &store::Filters| {
        store::popular_lines(&db, f, Arc::new(AtomicBool::new(false))).unwrap()
    };
    let first = lines(&base);
    assert!(!first.cache_hit);
    let sans = |r: &store::PopularLines| {
        r.lines
            .iter()
            .map(|l| {
                l.moves
                    .iter()
                    .map(|m| m.san.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(sans(&first), ["d4 d5 c4", "e4 e5 Nf3", "e4 c5 Nf3"]);
    assert_eq!(
        first.lines.iter().map(|l| l.games).collect::<Vec<_>>(),
        [5, 4, 3]
    );
    assert_eq!(
        first.lines[0].outcomes,
        store::Outcomes {
            white: 5,
            ..Default::default()
        }
    );
    assert_eq!(
        first.lines[1].outcomes,
        store::Outcomes {
            black: 4,
            ..Default::default()
        }
    );
    assert_eq!(
        first.lines[2].outcomes,
        store::Outcomes {
            draws: 3,
            ..Default::default()
        }
    );
    let cached = lines(&store::Filters {
        offset: 50,
        ..base.clone()
    });
    assert!(cached.cache_hit);
    assert_eq!(
        serde_json::to_value(first.lines).unwrap(),
        serde_json::to_value(cached.lines).unwrap()
    );
    let filtered = lines(&store::Filters {
        time_category: Some("rapid".into()),
        result: Some("1/2-1/2".into()),
        player: Some("Target".into()),
        ..base.clone()
    });
    assert_eq!(sans(&filtered), ["e4 c5 Nf3"]);
    assert_eq!(filtered.lines[0].games, 3);
    let repeated = lines(&store::Filters {
        event: Some("Repeating".into()),
        ..base.clone()
    });
    assert_eq!(repeated.lines.len(), 2);
    assert!(
        repeated
            .lines
            .iter()
            .all(|line| line.games == 1 && line.outcomes.white == 1)
    );
    assert_eq!(sans(&repeated), ["e4 e5", "Nf3 Nf6 Ng1"]);
    let end = chess::play(chess::START_FEN, "a2a3").unwrap().fen;
    assert!(
        lines(&store::Filters {
            fen: Some(end),
            ..base.clone()
        })
        .lines
        .is_empty()
    );
    assert!(
        lines(&store::Filters {
            collection: "Personal".into(),
            ..base.clone()
        })
        .lines
        .is_empty()
    );
    assert!(store::popular_lines(&db, &base, Arc::new(AtomicBool::new(true))).is_err());
    // Importing another game changes the collection count and invalidates the cache.
    std::fs::write(&pgn, "[Event \"New\"]\n\n1. d4 d5 2. c4 *").unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let fresh = lines(&base);
    assert!(!fresh.cache_hit);
    assert_eq!(fresh.lines[0].games, 6);
    assert_eq!(fresh.lines[0].outcomes.unfinished, 1);
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn popular_lines_follow_transpositions_short_endings_and_source_repairs() {
    let (db, pgn) = fixture();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let mut fen = chess::START_FEN.to_string();
    for uci in ["g1f3", "g8f6", "g2g3", "g7g6"] {
        fen = chess::play(&fen, uci).unwrap().fen;
    }
    let base = store::Filters {
        collection: "Masters".into(),
        fen: Some(fen.clone()),
        ..Default::default()
    };
    let lines = |f: &store::Filters| {
        store::popular_lines(&db, f, Arc::new(AtomicBool::new(false))).unwrap()
    };
    let result = lines(&base);
    assert_eq!(result.lines.len(), 1);
    assert_eq!(result.lines[0].games, 2);
    assert_eq!(result.lines[0].moves.len(), 1);
    assert_eq!(result.lines[0].moves[0].san, "Bg2");
    assert_eq!(
        result.lines[0].outcomes,
        store::Outcomes {
            white: 1,
            draws: 1,
            ..Default::default()
        }
    );
    let fields = fen.split_whitespace().take(4).collect::<Vec<_>>().join(" ");
    assert!(
        lines(&store::Filters {
            fen: Some(format!("{fields} 80 50")),
            ..base.clone()
        })
        .cache_hit
    );
    std::fs::write(
        &pgn,
        "[Event \"Before\"]\n[SourceRecord \"7\"]\n\n1. a4 a5 2. h4 *",
    )
    .unwrap();
    store::import(&db, &pgn, "Personal", &AtomicBool::new(false), |_| {}).unwrap();
    let personal = store::Filters {
        collection: "Personal".into(),
        fen: Some(chess::START_FEN.into()),
        ..Default::default()
    };
    assert_eq!(lines(&personal).lines[0].moves[0].san, "a4");
    assert!(lines(&personal).cache_hit);
    std::fs::write(
        &pgn,
        "[Event \"After\"]\n[SourceRecord \"7\"]\n\n1. h4 h5 2. a4 *",
    )
    .unwrap();
    assert_eq!(
        store::repair_import(&db, &pgn, "Personal")
            .unwrap()
            .imported,
        1
    );
    let repaired = lines(&personal);
    assert!(!repaired.cache_hit);
    assert_eq!(repaired.lines[0].moves[0].san, "h4");
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn import_reopen_transpositions_and_metadata_filters() {
    let (db, pgn) = fixture();
    let imported = store::import(&db, &pgn, "masters", &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!((imported.imported, imported.failed), (3, 0));
    let mut fen = chess::START_FEN.to_string();
    for uci in ["g1f3", "g8f6", "g2g3", "g7g6"] {
        fen = chess::play(&fen, uci).unwrap().fen;
    }
    let filters = store::Filters {
        collection: "masters".into(),
        fen: Some(fen.clone()),
        ..Default::default()
    };
    let result = query(&db, filters.clone());
    assert_eq!(result.total, 2);
    assert_eq!(result.continuations.len(), 1);
    let m = &result.continuations[0];
    assert_eq!((&*m.uci, m.games, m.white, m.draws), ("f1g2", 2, 1, 1));
    for summary in result.games {
        let game = store::load_game(&db, summary.id).unwrap();
        assert_eq!(
            chess::position_key(&game.nodes[summary.node].fen).unwrap(),
            chess::position_key(&fen).unwrap()
        );
    }
    assert_eq!(
        query(
            &db,
            store::Filters {
                player: Some("target".into()),
                color: Some("white".into()),
                ..filters
            }
        )
        .total,
        1
    );
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn duplicate_import_and_collection_isolation() {
    let (db, pgn) = fixture();
    store::import(&db, &pgn, "masters", &AtomicBool::new(false), |_| {}).unwrap();
    let again = store::import(&db, &pgn, "masters", &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!((again.imported, again.duplicate), (0, 3));
    store::import(&db, &pgn, "personal", &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(
        query(
            &db,
            store::Filters {
                collection: "masters".into(),
                ..Default::default()
            }
        )
        .total,
        3
    );
    assert_eq!(
        query(
            &db,
            store::Filters {
                collection: "personal".into(),
                ..Default::default()
            }
        )
        .total,
        3
    );
    let fen = chess::play(chess::START_FEN, "d2d4").unwrap().fen;
    let filters = store::Filters {
        collection: "masters".into(),
        fen: Some(fen),
        ..Default::default()
    };
    assert_eq!(query(&db, filters.clone()).total, 0);
    assert_eq!(
        query(
            &db,
            store::Filters {
                variations: true,
                ..filters
            }
        )
        .total,
        1
    );
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn cancelled_import_does_not_publish_partial_game() {
    let (db, pgn) = fixture();
    let result = store::import(&db, &pgn, "masters", &AtomicBool::new(true), |_| {}).unwrap();
    assert!(result.cancelled);
    assert_eq!(result.imported, 0);
    assert!(store::collections(&db).unwrap().is_empty());
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn cancellation_after_progress_keeps_only_complete_committed_games() {
    let (db, pgn) = fixture();
    let games = (0..1250)
        .map(|i| format!("[Event \"Game {i}\"]\n[Result \"*\"]\n\n1. e4 e5 *\n\n"))
        .collect::<String>();
    std::fs::write(&pgn, games).unwrap();
    let cancel = AtomicBool::new(false);
    let result = store::import(&db, &pgn, "Masters", &cancel, |p| {
        if p.read >= 1000 {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    })
    .unwrap();
    assert!(result.cancelled);
    assert_eq!(result.imported, 1000);
    assert_eq!(
        store::collections(&db).unwrap(),
        vec![("Masters".into(), 1000)]
    );
    let conn = store::open(&db).unwrap();
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM occurrences", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        3000
    );
    drop(conn);
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn repairing_a_source_record_preserves_identity_and_database_counts() {
    let (db, pgn) = fixture();
    std::fs::write(
        &pgn,
        "[Event \"Incomplete title\"]\n[SourceRecord \"2352\"]\n\n1. e4 e5 *",
    )
    .unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let before = query(
        &db,
        store::Filters {
            collection: "Masters".into(),
            ..Default::default()
        },
    );
    std::fs::write(&pgn,"[Event \"Mannheim \\\"Open\\\"\"]\n[SourceRecord \"2352\"]\n\n1. e4 {Original note restored} e5 *").unwrap();
    let result = store::repair_import(&db, &pgn, "Masters").unwrap();
    assert_eq!((result.imported, result.failed), (1, 0));
    let after = query(
        &db,
        store::Filters {
            collection: "Masters".into(),
            ..Default::default()
        },
    );
    assert_eq!(after.total, 1);
    assert_eq!(after.games[0].id, before.games[0].id);
    assert_eq!(after.games[0].event, "Mannheim \"Open\"");
    let game = store::load_game(&db, after.games[0].id).unwrap();
    assert_eq!(game.nodes[1].comment, "Original note restored");
    assert_eq!(
        store::collections(&db).unwrap(),
        vec![("Masters".into(), 1)]
    );
    std::fs::write(&pgn, PGN).unwrap();
    assert_eq!(
        store::repair_import(&db, &pgn, "Masters").unwrap().failed,
        3
    );
    assert_eq!(store::collections(&db).unwrap()[0].1, 1);
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn explorer_cache_matches_live_statistics_and_invalidates_on_import() {
    let (db, pgn) = fixture();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let filters = store::Filters {
        collection: "Masters".into(),
        fen: Some(chess::START_FEN.into()),
        variations: true,
        ..Default::default()
    };
    let first = query(&db, filters.clone());
    assert!(!first.cache_hit);
    let cached = query(&db, filters.clone());
    assert!(cached.cache_hit);
    let uncached = query(
        &db,
        store::Filters {
            min_plies: Some(0),
            ..filters.clone()
        },
    );
    assert!(!uncached.cache_hit);
    assert_eq!(cached.total, uncached.total);
    assert_eq!(
        serde_json::to_value(&cached.continuations).unwrap(),
        serde_json::to_value(&uncached.continuations).unwrap()
    );
    assert_eq!(
        cached
            .games
            .iter()
            .map(|g| (g.id, g.node))
            .collect::<Vec<_>>(),
        uncached
            .games
            .iter()
            .map(|g| (g.id, g.node))
            .collect::<Vec<_>>()
    );
    std::fs::write(&pgn, "[Event \"Additional game\"]\n\n1. d4 d5 *").unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let updated = query(&db, filters);
    assert!(!updated.cache_hit);
    assert_eq!(updated.total, 4);
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn cached_explorer_first_page_never_replaces_other_pages() {
    let (db, pgn) = fixture();
    std::fs::write(
        &pgn,
        (0..125)
            .map(|i| format!("[Event \"Game {i}\"]\n\n1. e4 e5 *\n\n"))
            .collect::<String>(),
    )
    .unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let base = store::Filters {
        collection: "Masters".into(),
        fen: Some(chess::START_FEN.into()),
        ..Default::default()
    };
    // A later page can create the statistics cache before the first page is opened.
    let middle = query(
        &db,
        store::Filters {
            offset: 50,
            ..base.clone()
        },
    );
    let first = query(&db, base.clone());
    let repeated = query(&db, base.clone());
    assert!(repeated.cache_hit);
    let ids = |r: &store::SearchResult| r.games.iter().map(|g| (g.id, g.node)).collect::<Vec<_>>();
    assert_eq!(ids(&first), ids(&repeated));
    assert_eq!(
        ids(&middle),
        ids(&query(
            &db,
            store::Filters {
                offset: 50,
                ..base.clone()
            }
        ))
    );
    assert!(
        first
            .games
            .iter()
            .all(|g| !middle.games.iter().any(|m| m.id == g.id))
    );
    let last = query(
        &db,
        store::Filters {
            offset: 100,
            ..base.clone()
        },
    );
    assert_eq!((last.total, last.games.len()), (125, 25));
    // Existing cache JSON from earlier builds has no first-page field.
    let conn = store::open(&db).unwrap();
    let text: String = conn
        .query_row("SELECT data FROM explorer_summaries", [], |r| r.get(0))
        .unwrap();
    let mut old: serde_json::Value = serde_json::from_str(&text).unwrap();
    old.as_object_mut().unwrap().remove("first_page");
    conn.execute("UPDATE explorer_summaries SET data=?", [old.to_string()])
        .unwrap();
    drop(conn);
    assert_eq!(ids(&first), ids(&query(&db, base)));
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn training_game_search_filters_outcomes_without_poisoning_explorer_statistics() {
    let (db, pgn) = fixture();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let base = store::Filters {
        collection: "Masters".into(),
        fen: Some(chess::START_FEN.into()),
        ..Default::default()
    };
    let list = query(
        &db,
        store::Filters {
            games_only: true,
            ..base.clone()
        },
    );
    assert_eq!((list.total, list.games.len()), (3, 3));
    assert!(list.continuations.is_empty());
    let wins = query(
        &db,
        store::Filters {
            games_only: true,
            result: Some("1-0".into()),
            ..base.clone()
        },
    );
    assert_eq!((wins.total, wins.games.len()), (1, 1));
    assert_eq!(wins.games[0].white, "Target");
    let explorer = query(&db, base.clone());
    assert!(!explorer.cache_hit);
    assert!(!explorer.continuations.is_empty());
    let cached_list = query(
        &db,
        store::Filters {
            games_only: true,
            ..base.clone()
        },
    );
    assert!(cached_list.cache_hit);
    assert!(cached_list.continuations.is_empty());
    assert_eq!(
        cached_list.games.iter().map(|g| g.id).collect::<Vec<_>>(),
        explorer.games.iter().map(|g| g.id).collect::<Vec<_>>()
    );
    assert!(!query(&db, base.clone()).continuations.is_empty());
    // A position occurring only in analysis must not offer that game for guessing.
    let fen = chess::play(chess::START_FEN, "d2d4").unwrap().fen;
    assert_eq!(
        query(
            &db,
            store::Filters {
                fen: Some(fen),
                games_only: true,
                ..base
            }
        )
        .total,
        0
    );
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn time_filters_combine_with_positions_results_databases_and_pagination() {
    let (db, pgn) = fixture();
    let mut input = String::new();
    for control in ["60", "300+2", "900+10", "7200", "?"] {
        for i in 0..55 {
            input += &format!(
                "[Event \"Game {control} {i}\"]\n[TimeControl \"{control}\"]\n[Result \"1-0\"]\n[White \"Target\"]\n[ECO \"C20\"]\n\n1. e4 e5 1-0\n\n"
            );
        }
    }
    input += "[Event \"Wch Rapid\"]\n[Result \"0-1\"]\n\n1. d4 d5 0-1\n\n[Event \"Rapid & Blitz\"]\n\n1. c4 e5 *\n";
    std::fs::write(&pgn, input).unwrap();
    assert_eq!(
        store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {})
            .unwrap()
            .imported,
        277
    );
    store::import(&db, &pgn, "Personal", &AtomicBool::new(false), |_| {}).unwrap();
    let base = store::Filters {
        collection: "Masters".into(),
        fen: Some(chess::START_FEN.into()),
        ..Default::default()
    };
    assert_eq!(query(&db, base.clone()).total, 277); // Prepare the unfiltered cache.
    for category in ["bullet", "blitz", "rapid", "classical", "unknown"] {
        let filter = store::Filters {
            time_category: Some(category.into()),
            ..base.clone()
        };
        let first = query(&db, filter.clone());
        assert!(!first.cache_hit);
        assert_eq!(
            first.total,
            if matches!(category, "rapid" | "unknown") {
                56
            } else {
                55
            }
        );
        assert_eq!(first.games.len(), 50);
        assert!(first.games.iter().all(|g| g.time_category == category));
        let cached = query(&db, filter.clone());
        assert!(cached.cache_hit);
        assert_eq!(
            serde_json::to_value(&first.continuations).unwrap(),
            serde_json::to_value(&cached.continuations).unwrap()
        );
        let last = query(
            &db,
            store::Filters {
                offset: 50,
                games_only: true,
                ..filter.clone()
            },
        );
        assert_eq!(last.games.len() as u64, first.total - 50);
        assert!(
            first
                .games
                .iter()
                .all(|g| !last.games.iter().any(|other| other.id == g.id))
        );
        let matched = query(
            &db,
            store::Filters {
                fen: Some(chess::play(chess::START_FEN, "e2e4").unwrap().fen),
                result: Some("1-0".into()),
                player: Some("Target".into()),
                eco_from: Some("C20".into()),
                eco_to: Some("C20".into()),
                ..filter.clone()
            },
        );
        assert_eq!(matched.total, 55);
        assert_eq!(matched.continuations[0].uci, "e7e5");
        assert_eq!(matched.continuations[0].games, 55);
        assert_eq!(
            query(
                &db,
                store::Filters {
                    fen: None,
                    ..filter.clone()
                }
            )
            .total,
            first.total
        );
        assert_eq!(
            query(
                &db,
                store::Filters {
                    collection: "Empty".into(),
                    ..filter
                }
            )
            .total,
            0
        );
    }
    let cached = query(&db, base.clone());
    assert!(cached.cache_hit);
    assert_eq!(cached.total, 277);
    let event_game = cached
        .games
        .iter()
        .find(|g| g.event == "Wch Rapid")
        .unwrap();
    assert_eq!(
        (&*event_game.time_category, &*event_game.time_source),
        ("rapid", "event")
    );
    let bad = store::Filters {
        time_category: Some("invalid".into()),
        ..base
    };
    assert!(store::search(&db, &bad, Arc::new(AtomicBool::new(false))).is_err());
    std::fs::write(
        &pgn,
        "[Event \"Fresh Bullet\"]\n[TimeControl \"60\"]\n\n1. d4 d5 *",
    )
    .unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let updated = query(
        &db,
        store::Filters {
            collection: "Masters".into(),
            time_category: Some("bullet".into()),
            fen: Some(chess::START_FEN.into()),
            ..Default::default()
        },
    );
    assert!(!updated.cache_hit);
    assert_eq!(updated.total, 56);
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn time_metadata_migrates_existing_games_and_resumes_without_reindexing_positions() {
    let (db, pgn) = fixture();
    std::fs::write(&pgn,"[Event \"Blitz cup\"]\n[TimeControl \"7200\"]\n[SourceRecord \"1\"]\n\n1. e4 e5 *\n\n[Event \"Wch Rapid\"]\n\n1. d4 d5 *").unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let conn = store::open(&db).unwrap();
    let before: String = conn
        .query_row(
            "SELECT group_concat(hex(position)) FROM occurrences",
            [],
            |r| r.get(0),
        )
        .unwrap();
    conn.execute_batch("DROP TABLE game_time_controls; DELETE FROM settings WHERE name='time_controls_v1'; PRAGMA user_version=5;").unwrap();
    drop(conn);
    store::initialize(&db).unwrap();
    let base = store::Filters {
        collection: "Masters".into(),
        ..Default::default()
    };
    let result = query(&db, base.clone());
    let exact = result
        .games
        .iter()
        .find(|g| g.event == "Blitz cup")
        .unwrap();
    assert_eq!(
        (
            &*exact.time_category,
            &*exact.time_source,
            exact.time_control.as_deref()
        ),
        ("classical", "time_control", Some("7200"))
    );
    assert_eq!(
        result
            .games
            .iter()
            .find(|g| g.event == "Wch Rapid")
            .unwrap()
            .time_category,
        "rapid"
    );
    let conn = store::open(&db).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT group_concat(hex(position)) FROM occurrences",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        before
    );
    // Simulate interruption after a committed metadata chunk but before its completion marker.
    conn.execute_batch("DELETE FROM settings WHERE name='time_controls_v1'; DELETE FROM game_time_controls WHERE source='event';").unwrap();
    drop(conn);
    store::initialize(&db).unwrap();
    store::initialize(&db).unwrap();
    assert_eq!(
        query(
            &db,
            store::Filters {
                time_category: Some("rapid".into()),
                ..base.clone()
            }
        )
        .total,
        1
    );
    assert_eq!(
        query(
            &db,
            store::Filters {
                time_category: Some("classical".into()),
                ..base.clone()
            }
        )
        .total,
        1
    );
    assert!(
        query(
            &db,
            store::Filters {
                time_category: Some("classical".into()),
                ..base.clone()
            }
        )
        .cache_hit
    );
    // Source repair replaces its clock metadata and leaves no orphaned category row.
    std::fs::write(
        &pgn,
        "[Event \"Blitz cup\"]\n[TimeControl \"60\"]\n[SourceRecord \"1\"]\n\n1. e4 e5 *",
    )
    .unwrap();
    assert_eq!(
        store::repair_import(&db, &pgn, "Masters").unwrap().imported,
        1
    );
    assert_eq!(
        query(
            &db,
            store::Filters {
                time_category: Some("classical".into()),
                ..base.clone()
            }
        )
        .total,
        0
    );
    assert_eq!(
        query(
            &db,
            store::Filters {
                time_category: Some("bullet".into()),
                ..base
            }
        )
        .total,
        1
    );
    let conn = store::open(&db).unwrap();
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM game_time_controls", [], |r| r
            .get::<_, u64>(0))
            .unwrap(),
        2
    );
    drop(conn);
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn broad_time_index_and_unknown_complement_match_direct_statistics_in_both_scopes() {
    let (db, pgn) = fixture();
    let input = (0..10020)
        .map(|i| {
            format!(
                "[Event \"{} {i}\"]\n[Result \"{}\"]\n\n1. e4 (1. d4 d5) {} {}\n\n",
                if i < 20 { "Rapid" } else { "Tournament" },
                if i % 2 == 0 { "1-0" } else { "0-1" },
                if i % 3 == 0 { "c5" } else { "e5" },
                if i % 2 == 0 { "1-0" } else { "0-1" }
            )
        })
        .collect::<String>();
    std::fs::write(&pgn, input).unwrap();
    assert_eq!(
        store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {})
            .unwrap()
            .imported,
        10020
    );
    for variations in [false, true] {
        let base = store::Filters {
            collection: "Masters".into(),
            fen: Some(chess::START_FEN.into()),
            variations,
            ..Default::default()
        };
        query(&db, base.clone()); // Current all-game statistics enable broad-position optimization.
        for category in ["rapid", "unknown"] {
            let filters = store::Filters {
                time_category: Some(category.into()),
                ..base.clone()
            };
            let indexed = query(&db, filters.clone());
            let direct = query(
                &db,
                store::Filters {
                    min_plies: Some(0),
                    ..filters.clone()
                },
            );
            assert_eq!(
                indexed.total,
                if category == "unknown" { 10000 } else { 20 }
            );
            assert_eq!(indexed.total, direct.total);
            assert_eq!(indexed.outcomes, direct.outcomes);
            assert_eq!(
                serde_json::to_value(&indexed.games).unwrap(),
                serde_json::to_value(&direct.games).unwrap()
            );
            assert_eq!(
                serde_json::to_value(&indexed.continuations).unwrap(),
                serde_json::to_value(&direct.continuations).unwrap()
            );
            let wins = query(
                &db,
                store::Filters {
                    result: Some("1-0".into()),
                    ..filters.clone()
                },
            );
            let direct_wins = query(
                &db,
                store::Filters {
                    result: Some("1-0".into()),
                    min_plies: Some(0),
                    ..filters
                },
            );
            assert_eq!(wins.total, indexed.total / 2);
            assert_eq!(wins.outcomes, direct_wins.outcomes);
            assert_eq!(
                serde_json::to_value(&wins.continuations).unwrap(),
                serde_json::to_value(&direct_wins.continuations).unwrap()
            );
        }
    }
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn position_outcomes_count_games_once_including_terminal_games_and_unknown_results() {
    let (db, pgn) = fixture();
    std::fs::write(
        &pgn,
        r#"[Event "Repeated position"]
[Result "1-0"]

1. Nf3 (1. e4 e5) Nf6 2. Ng1 Ng8 3. e4 e5 1-0

[Event "Terminal at start"]
[Result "1/2-1/2"]

1/2-1/2

[Event "Black wins"]
[Result "0-1"]

1. d4 d5 0-1

[Event "Unfinished"]
[Result "*"]

1. c4 e5 *
"#,
    )
    .unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    for variations in [false, true] {
        let f = store::Filters {
            collection: "Masters".into(),
            fen: Some(chess::START_FEN.into()),
            variations,
            ..Default::default()
        };
        let result = query(&db, f.clone());
        assert_eq!(result.total, 4);
        assert_eq!(
            result.outcomes,
            store::Outcomes {
                white: 1,
                draws: 1,
                black: 1,
                unfinished: 1
            }
        );
        assert_eq!(query(&db, f.clone()).outcomes, result.outcomes);
        assert_eq!(
            query(
                &db,
                store::Filters {
                    offset: 50,
                    ..f.clone()
                }
            )
            .outcomes,
            result.outcomes
        );
        assert_eq!(
            query(
                &db,
                store::Filters {
                    result: Some("0-1".into()),
                    ..f.clone()
                }
            )
            .outcomes,
            store::Outcomes {
                black: 1,
                ..Default::default()
            }
        );
        let terminal = chess::parse_games(std::fs::read(&pgn).unwrap().as_slice()).unwrap()[2]
            .nodes
            .last()
            .unwrap()
            .fen
            .clone();
        let terminal = query(
            &db,
            store::Filters {
                fen: Some(terminal),
                ..f.clone()
            },
        );
        assert_eq!(
            terminal.outcomes,
            store::Outcomes {
                black: 1,
                ..Default::default()
            }
        );
        assert!(terminal.continuations.is_empty());
        let empty = query(
            &db,
            store::Filters {
                collection: "Empty".into(),
                ..f
            },
        );
        assert_eq!(empty.outcomes, store::Outcomes::default());
    }
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn outcome_cache_upgrades_legacy_summaries_and_picker_caches_preserve_explorer_statistics() {
    let (db, pgn) = fixture();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let f = store::Filters {
        collection: "Masters".into(),
        fen: Some(chess::START_FEN.into()),
        ..Default::default()
    };
    let list = query(
        &db,
        store::Filters {
            games_only: true,
            ..f.clone()
        },
    );
    assert_eq!(list.outcomes.total(), 3);
    assert!(
        query(
            &db,
            store::Filters {
                games_only: true,
                ..f.clone()
            }
        )
        .cache_hit
    );
    let explorer = query(&db, f.clone());
    assert!(!explorer.cache_hit);
    assert!(!explorer.continuations.is_empty());
    let conn = store::open(&db).unwrap();
    let data: String = conn
        .query_row("SELECT data FROM explorer_summaries", [], |r| r.get(0))
        .unwrap();
    let mut legacy: serde_json::Value = serde_json::from_str(&data).unwrap();
    legacy.as_object_mut().unwrap().remove("outcomes");
    legacy
        .as_object_mut()
        .unwrap()
        .remove("continuations_ready");
    conn.execute("UPDATE explorer_summaries SET data=?", [legacy.to_string()])
        .unwrap();
    drop(conn);
    let upgraded = query(
        &db,
        store::Filters {
            games_only: true,
            ..f.clone()
        },
    );
    assert!(!upgraded.cache_hit);
    assert_eq!(upgraded.outcomes, list.outcomes);
    assert!(query(&db, f.clone()).cache_hit);
    assert_eq!(
        serde_json::to_value(&query(&db, f.clone()).continuations).unwrap(),
        serde_json::to_value(&explorer.continuations).unwrap()
    );
    std::fs::write(
        &pgn,
        "[Event \"Additional\"]\n[Result \"0-1\"]\n\n1. d4 d5 0-1",
    )
    .unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let updated = query(
        &db,
        store::Filters {
            games_only: true,
            ..f
        },
    );
    assert!(!updated.cache_hit);
    assert_eq!(
        updated.outcomes,
        store::Outcomes {
            white: 1,
            draws: 1,
            black: 1,
            unfinished: 1
        }
    );
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn opening_discovery_uses_eco_without_requiring_the_current_position_and_keeps_sources_separate() {
    let (db, pgn) = fixture();
    std::fs::write(&pgn, PGN.replace("[ECO \"A00\"]", "[ECO \"A04\"]")).unwrap();
    for collection in ["Masters", "Personal"] {
        store::import(&db, &pgn, collection, &AtomicBool::new(false), |_| {}).unwrap();
    }
    let filters = store::Filters {
        collection: "Masters".into(),
        games_only: true,
        eco_from: Some("A04".into()),
        eco_to: Some("A04".into()),
        ..Default::default()
    };
    let opening = query(&db, filters.clone());
    assert_eq!(opening.total, 2);
    assert_eq!(opening.outcomes.white, 1);
    assert_eq!(opening.outcomes.draws, 1);
    assert!(opening.continuations.is_empty());
    assert!(opening.games.iter().all(|g| g.node == 0));
    let position = query(
        &db,
        store::Filters {
            fen: Some(chess::play(chess::START_FEN, "g1f3").unwrap().fen),
            ..filters.clone()
        },
    );
    assert_eq!(position.total, 1);
    let own = query(
        &db,
        store::Filters {
            collection: "Personal".into(),
            ..filters.clone()
        },
    );
    assert_eq!(own.total, 2);
    assert!(
        own.games
            .iter()
            .all(|g| opening.games.iter().all(|m| m.id != g.id))
    );
    let only_win = query(
        &db,
        store::Filters {
            result: Some("1-0".into()),
            ..filters
        },
    );
    assert_eq!(only_win.total, 1);
    store::set_setting(&db, "active_database", "Personal").unwrap();
    store::set_setting(&db, "explore_database", "Masters").unwrap();
    store::initialize(&db).unwrap();
    assert_eq!(
        store::setting(&db, "active_database").unwrap().as_deref(),
        Some("Personal")
    );
    assert_eq!(
        store::setting(&db, "explore_database").unwrap().as_deref(),
        Some("Masters")
    );
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn initialize_rejects_newer_schema_and_upgrades_v14_to_v15() {
    let (db, _) = fixture();
    let conn = store::open(&db).unwrap();
    conn.execute_batch(
        "DROP TABLE gym_scans;
         DROP TABLE gym_tactic_sources;
         CREATE TABLE gym_scans(owner INTEGER PRIMARY KEY,generation TEXT NOT NULL,state TEXT NOT NULL,sources TEXT NOT NULL,done INTEGER NOT NULL DEFAULT 0,saved INTEGER NOT NULL DEFAULT 0,error TEXT NOT NULL DEFAULT '');
         CREATE TABLE gym_tactic_sources(owner INTEGER NOT NULL,source_key TEXT NOT NULL,revision TEXT NOT NULL,PRIMARY KEY(owner,source_key));
         INSERT INTO gym_scans(owner,generation,state,sources) VALUES(1,'g1','unknown','[]');
         INSERT INTO gym_tactic_sources(owner,source_key,revision) VALUES(1,'game:1','rev1');
         PRAGMA user_version=14;"
    ).unwrap();
    drop(conn);
    store::initialize(&db).unwrap();
    let conn = store::open(&db).unwrap();
    assert_eq!(
        conn.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        store::CURRENT_SCHEMA_VERSION
    );
    assert_eq!(
        conn.query_row("SELECT state FROM gym_scans WHERE owner=1", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "failed"
    );
    assert_eq!(
        conn.query_row(
            "SELECT engine FROM gym_tactic_sources WHERE owner=1",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        ""
    );
    assert!(
        conn.execute(
            "INSERT INTO gym_scans(owner,generation,state,sources) VALUES(2,'g2','bogus','[]')",
            []
        )
        .is_err()
    );
    conn.pragma_update(None, "user_version", 99u32).unwrap();
    drop(conn);
    let err = store::initialize(&db).unwrap_err();
    assert!(err.contains("newer"), "unexpected error: {err}");
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn remove_export_fragments_invalidates_cached_explorer_summaries() {
    let (db, pgn) = fixture();
    let fragment = "[Event \"Frag\"]\n[Result \"1-0\"]\n\n1. e4 e5 1-0\n";
    std::fs::write(&pgn, fragment).unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    let f = store::Filters {
        collection: "Masters".into(),
        fen: Some(chess::START_FEN.into()),
        ..Default::default()
    };
    let first = query(&db, f.clone());
    assert_eq!(first.total, 1);
    assert_eq!(first.continuations[0].uci, "e2e4");
    assert!(query(&db, f.clone()).cache_hit);
    assert_eq!(
        store::remove_export_fragments(&db, &pgn, "Masters").unwrap(),
        1
    );
    let replacement = "[Event \"Real\"]\n[Result \"0-1\"]\n\n1. d4 d5 0-1\n";
    std::fs::write(&pgn, replacement).unwrap();
    store::import(&db, &pgn, "Masters", &AtomicBool::new(false), |_| {}).unwrap();
    // Same game_count (1), different game — cache must not return stale e2e4.
    let after = query(&db, f);
    assert!(!after.cache_hit);
    assert_eq!(after.continuations[0].uci, "d2d4");
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn update_review_transcript_preserves_concurrent_sibling_updates() {
    let (db, _) = fixture();
    let review = serde_json::json!({
        "id":"0001",
        "entries":[
            {"node":0,"audio":{"recording_id":"r1.mp4","transcript":null}},
            {"node":2,"audio":{"recording_id":"r2.mp4","transcript":null}}
        ]
    });
    store::save_review(&db, "0001", &review.to_string()).unwrap();
    let db1 = db.clone();
    let db2 = db.clone();
    let t1 = std::thread::spawn(move || {
        store::update_review_transcript(&db1, "r1.mp4", "first note").unwrap()
    });
    let t2 = std::thread::spawn(move || {
        store::update_review_transcript(&db2, "r2.mp4", "second note").unwrap()
    });
    assert!(t1.join().unwrap());
    assert!(t2.join().unwrap());
    let saved = store::reviews(&db).unwrap();
    assert_eq!(saved[0]["entries"][0]["audio"]["transcript"], "first note");
    assert_eq!(saved[0]["entries"][1]["audio"]["transcript"], "second note");
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn v16_to_v17_migration_and_studies_crud_stay_separate_from_games() {
    let (db, _dir) = fixture();
    let conn = store::open(&db).unwrap();
    conn.execute_batch("DROP TABLE studies; PRAGMA user_version=16;")
        .unwrap();
    drop(conn);

    store::initialize(&db).unwrap();
    let conn = store::open(&db).unwrap();
    assert_eq!(
        conn.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        store::CURRENT_SCHEMA_VERSION
    );
    drop(conn);

    // Import one real game so we can test source_game_id linkage and isolation.
    let pgn_path = db.parent().unwrap().join("played.pgn");
    std::fs::write(
        &pgn_path,
        "[White \"Alice\"]\n[Black \"Bob\"]\n[Result \"1-0\"]\n\n1. e4 e5 2. Nf3 Nc6 1-0\n",
    )
    .unwrap();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    store::import(&db, &pgn_path, "Played", &cancel, |_| {}).unwrap();
    let search = store::search(
        &db,
        &store::Filters {
            collection: "Played".into(),
            ..Default::default()
        },
        cancel.clone(),
    )
    .unwrap();
    let gid = search.games[0].id;

    let draft_id =
        store::save_study(&db, None, "Draft · 1. d4 d5", None, true, "1. d4 d5 *").unwrap();
    let linked_id = store::save_study(
        &db,
        None,
        "Alice – Bob",
        Some(gid),
        false,
        "1. e4 e5 (1... c5) 2. Nf3 *",
    )
    .unwrap();

    // Studies are stored separately and never pollute the games table.
    let after_search = store::search(
        &db,
        &store::Filters {
            collection: "Played".into(),
            ..Default::default()
        },
        cancel.clone(),
    )
    .unwrap();
    assert_eq!(after_search.total, 1);

    let all = store::studies(&db).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(
        store::study_for_game(&db, gid).unwrap().unwrap().id,
        linked_id
    );

    // Renaming a draft clears the draft flag.
    assert!(store::rename_study(&db, draft_id, "Queen's Gambit Notes", true).unwrap());
    let renamed = store::load_study(&db, draft_id).unwrap();
    assert_eq!(renamed.title, "Queen's Gambit Notes");
    assert!(!renamed.is_draft);

    // Deleting the source game keeps the study intact with source_game_id = NULL.
    assert!(store::delete_game(&db, gid).unwrap());
    let kept = store::load_study(&db, linked_id).unwrap();
    assert_eq!(kept.source_game_id, None);

    assert!(store::delete_study(&db, draft_id).unwrap());
    assert_eq!(store::studies(&db).unwrap().len(), 1);
}

#[test]
fn v15_to_v16_migration_adds_sessions_repertoire_progress_and_aliases() {
    let (db, _) = fixture();
    let conn = store::open(&db).unwrap();
    conn.execute_batch(
        "DROP TABLE master_sessions;
         DROP TABLE repertoire_progress;
         CREATE TABLE chesscom_accounts_v15 (
           id INTEGER PRIMARY KEY,username TEXT NOT NULL UNIQUE,collection TEXT NOT NULL,
           connected INTEGER NOT NULL DEFAULT 1,profile TEXT NOT NULL,stats TEXT,
           last_sync INTEGER,last_error TEXT
         );
         DROP TABLE scout_reports;
         DROP TABLE chesscom_snapshots;
         DROP TABLE chesscom_archives;
         DROP TABLE chesscom_games;
         DROP TABLE chesscom_accounts;
         ALTER TABLE chesscom_accounts_v15 RENAME TO chesscom_accounts;
         INSERT INTO chesscom_accounts(id,username,collection,profile) VALUES(42,'oldname','Chess.com · oldname','{}');
         PRAGMA user_version=15;",
    )
    .unwrap();
    drop(conn);

    store::initialize(&db).unwrap();
    let conn = store::open(&db).unwrap();
    assert_eq!(
        conn.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        store::CURRENT_SCHEMA_VERSION
    );
    let aliases: String = conn
        .query_row(
            "SELECT aliases FROM chesscom_accounts WHERE id=42",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(aliases, "[]");
    drop(conn);

    // Master session round-trip + delete.
    let pgn_path = db.parent().unwrap().join("training.pgn");
    std::fs::write(&pgn_path, "[Event \"Training\"]\n\n1. e4 e5 2. Nf3 Nc6 *\n").unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    store::import(&db, &pgn_path, "Masters", &cancel, |_| {}).unwrap();
    let conn = store::open(&db).unwrap();
    let game_id: i64 = conn
        .query_row(
            "SELECT id FROM games WHERE collection='Masters' LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(conn);
    let rec = store::MasterSessionRecord {
        id: "sess-1".into(),
        game_id,
        side: "white".into(),
        start_ply: 0,
        seconds: 120,
        cursor: 2,
        guessed_move: Some("g1f3".into()),
        audio_json: Some(r#"{"recording_id":"note-1.wav","transcript":null}"#.into()),
        revealed: false,
        started_at: 1_700_000_000,
        review_json: "[]".into(),
        updated: 1_700_000_050,
    };
    store::save_master_session(&db, &rec).unwrap();
    assert_eq!(
        store::load_master_session(&db, "sess-1").unwrap(),
        Some(rec.clone())
    );
    assert_eq!(store::latest_master_session(&db).unwrap(), Some(rec));
    assert!(store::delete_master_session(&db, "sess-1").unwrap());
    assert_eq!(store::latest_master_session(&db).unwrap(), None);

    // Cross-run repertoire progress tracks streaks and isolates line revisions.
    let chapter_id =
        store::save_chapter(&db, None, "Open Games", "white", "1. e4 e5 2. Nf3 *").unwrap();
    let p1 = store::record_repertoire_attempt(&db, chapter_id, "main", 1, 0, true, 100).unwrap();
    assert_eq!((p1.attempts, p1.correct, p1.consecutive_correct), (1, 1, 1));
    let p2 = store::record_repertoire_attempt(&db, chapter_id, "main", 1, 0, true, 200).unwrap();
    assert_eq!((p2.attempts, p2.correct, p2.consecutive_correct), (2, 2, 2));
    let p3 = store::record_repertoire_attempt(&db, chapter_id, "main", 1, 0, false, 300).unwrap();
    assert_eq!((p3.attempts, p3.correct, p3.consecutive_correct), (3, 2, 0));
    store::record_repertoire_attempt(&db, chapter_id, "main", 2, 0, true, 400).unwrap();
    assert_eq!(
        store::chapter_progress(&db, chapter_id, Some(1))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store::chapter_progress(&db, chapter_id, Some(2)).unwrap()[0].consecutive_correct,
        1
    );

    // Chess.com aliases normalize, deduplicate, and exclude the current username.
    let saved_aliases = chess_core::chesscom::set_aliases(
        &db,
        42,
        &[
            "OldName".into(),
            "Earlier_Handle".into(),
            "earlier_handle".into(),
        ],
    )
    .unwrap();
    assert_eq!(saved_aliases, vec!["earlier_handle"]);
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn chesscom_import_attributes_games_under_saved_alias() {
    let (db, _) = fixture();
    let conn = store::open(&db).unwrap();
    conn.execute(
        "INSERT INTO chesscom_accounts(id,username,collection,profile,aliases) VALUES(9,'newhandle','Chess.com · newhandle','{}','[\"oldhandle\"]')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO databases(name) VALUES('Chess.com · newhandle')",
        [],
    )
    .unwrap();
    drop(conn);
    let body = serde_json::json!({
        "games": [{
            "url": "https://www.chess.com/game/live/999",
            "rules": "chess",
            "time_class": "rapid",
            "rated": true,
            "end_time": 1_700_000_000,
            "pgn": "[White \"OldHandle\"]\n[Black \"Opponent\"]\n[Result \"1-0\"]\n\n1. e4 e5 2. Qh5 Nc6 3. Bc4 Nf6 4. Qxf7# 1-0",
            "white": {"username": "OldHandle", "rating": 1500, "result": "win"},
            "black": {"username": "Opponent", "rating": 1480, "result": "checkmated"}
        }]
    });
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let res = chess_core::chesscom::import_archive_with_aliases(
        &db,
        9,
        "newhandle",
        &["oldhandle".into()],
        "Chess.com · newhandle",
        "2023/11",
        &body,
        &chess_core::chesscom::Response::default(),
        &cancel,
    )
    .unwrap();
    assert_eq!(res, (1, 0, 0, 0));
    let conn = store::open(&db).unwrap();
    let side: String = conn
        .query_row("SELECT side FROM chesscom_games WHERE account=9", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(side, "white");
    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn v18_masters_dedup_archive_tracking_and_prewarm_index() {
    let (db, _) = fixture();
    let cancel = AtomicBool::new(false);

    let pgn_batch = r#"[Event "Tata Steel"]
[Site "https://lichess.org/broadcast/a/1"]
[Date "2026.10.01"]
[White "Carlsen, Magnus"]
[Black "Gukesh, D"]
[Result "1-0"]
[WhiteElo "2832"]
[BlackElo "2783"]

1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 4. Ba4 Nf6 5. O-O 1-0

[Event "Tata Steel Mirror"]
[Site "https://lichess.org/broadcast/b/99"]
[Date "2026.10.01"]
[White "Carlsen, Magnus"]
[Black "Gukesh, D"]
[Result "1-0"]
[WhiteElo "2832"]
[BlackElo "2783"]

1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 4. Ba4 Nf6 5. O-O 1-0

[Event "Norway Chess"]
[Date "2026.10.02"]
[White "Nakamura, Hikaru"]
[Black "Caruana, Fabiano"]
[Result "1/2-1/2"]
[WhiteElo "2802"]
[BlackElo "2805"]

1. d4 Nf6 2. c4 e6 3. Nf3 d5 4. Nc3 Be7 5. Bg5 1/2-1/2
"#;

    let stats = store::import_filtered_reader(
        &db,
        pgn_batch.as_bytes(),
        chess_core::lichess::MASTERS_COLLECTION,
        Some(10),
        &cancel,
        |g| chess_core::lichess::filter_and_clean_broadcast_game(g, 2200, &[]),
        |_| {},
    )
    .unwrap();
    assert_eq!(stats.imported, 2);
    assert_eq!(stats.duplicate, 1);

    // Prewarm builds filtered_summaries and explorer_summaries right away.
    store::prewarm_collection(&db, chess_core::lichess::MASTERS_COLLECTION, &cancel).unwrap();
    let conn = store::open(&db).unwrap();
    let exp_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM explorer_summaries WHERE collection=?1",
            [chess_core::lichess::MASTERS_COLLECTION],
            |r| r.get(0),
        )
        .unwrap();
    let filt_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM filtered_summaries WHERE collection=?1",
            [chess_core::lichess::MASTERS_COLLECTION],
            |r| r.get(0),
        )
        .unwrap();
    assert!(exp_cnt >= 3);
    assert!(filt_cnt >= 1);

    // Archive tracking persists ETag, Last-Modified, min_elo, and completion status.
    let url = "https://database.lichess.org/broadcast/lichess_db_broadcast_2026-10.pgn.zst";
    let rec = store::LichessBroadcastArchive {
        url: url.into(),
        month: "2026-10".into(),
        etag: Some("\"v1\"".into()),
        last_modified: Some("Wed, 01 Oct 2026 00:00:00 GMT".into()),
        min_elo: 2200,
        speeds: "classical,rapid".into(),
        complete: true,
        imported: 2,
        synced_at: 1_796_000_000,
    };
    store::save_lichess_broadcast_archive(&db, &rec).unwrap();
    let loaded = store::lichess_broadcast_archive(&db, url)
        .unwrap()
        .expect("saved archive");
    assert_eq!(loaded, rec);

    // Clearing collection wipes Lichess Masters and its broadcast archive history cleanly.
    let removed = store::clear_collection(&db, chess_core::lichess::MASTERS_COLLECTION).unwrap();
    assert_eq!(removed, 2);
    store::clear_lichess_broadcast_archives(&db).unwrap();
    assert!(
        store::lichess_broadcast_archive(&db, url)
            .unwrap()
            .is_none()
    );
    assert!(
        !store::collections(&db)
            .unwrap()
            .iter()
            .any(|(n, _)| n == chess_core::lichess::MASTERS_COLLECTION)
    );

    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn multi_time_category_search_filters_correctly() {
    let (db, _) = fixture();
    let pgn = "\
[Event \"Classical Cup\"]
[Date \"2026.01.01\"]
[White \"A\"]
[Black \"B\"]
[Result \"1-0\"]
[TimeControl \"5400+30\"]

1. e4 e5 2. Nf3 Nc6 1-0

[Event \"Rapid Open\"]
[Date \"2026.01.02\"]
[White \"C\"]
[Black \"D\"]
[Result \"0-1\"]
[TimeControl \"900+10\"]

1. e4 e5 2. Nf3 Nc6 0-1

[Event \"Blitz Arena\"]
[Date \"2026.01.03\"]
[White \"E\"]
[Black \"F\"]
[Result \"1/2-1/2\"]
[TimeControl \"180+2\"]

1. e4 e5 2. Nf3 Nc6 1/2-1/2

[Event \"Bullet Brawl\"]
[Date \"2026.01.04\"]
[White \"G\"]
[Black \"H\"]
[Result \"1-0\"]
[TimeControl \"60+0\"]

1. d4 d5 2. c4 e6 1-0
";
    let cancel = Arc::new(AtomicBool::new(false));
    store::import_filtered_reader(
        &db,
        std::io::Cursor::new(pgn.as_bytes()),
        "Speeds",
        None,
        &cancel,
        |_| true,
        |_| {},
    )
    .unwrap();

    let res = store::search(
        &db,
        &store::Filters {
            collection: "Speeds".into(),
            time_categories: vec!["classical".into(), "rapid".into()],
            ..Default::default()
        },
        Arc::clone(&cancel),
    )
    .unwrap();
    assert_eq!(res.total, 2);
    assert_eq!(res.games.len(), 2);
    assert_eq!(res.outcomes.white, 1);
    assert_eq!(res.outcomes.black, 1);
    let cats: Vec<&str> = res.games.iter().map(|g| g.time_category.as_str()).collect();
    assert_eq!(cats, vec!["rapid", "classical"]);

    let pos_res = store::search(
        &db,
        &store::Filters {
            collection: "Speeds".into(),
            fen: Some(chess::START_FEN.into()),
            time_categories: vec!["rapid".into(), "blitz".into()],
            ..Default::default()
        },
        Arc::clone(&cancel),
    )
    .unwrap();
    assert_eq!(pos_res.total, 2);
    assert_eq!(pos_res.outcomes.black, 1);
    assert_eq!(pos_res.outcomes.draws, 1);

    // Invalid category inside time_categories is rejected.
    assert!(
        store::search(
            &db,
            &store::Filters {
                collection: "Speeds".into(),
                time_categories: vec!["rapid".into(), "hyperbullet".into()],
                ..Default::default()
            },
            cancel,
        )
        .is_err()
    );

    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}

#[test]
fn v19_to_v20_migration_allows_zero_second_master_sessions_and_preserves_rows() {
    let (db, _) = fixture();
    let pgn = "[Event \"T\"]\n[White \"A\"]\n[Black \"B\"]\n[Result \"1-0\"]\n\n1. e4 e5 2. Nf3 Nc6 1-0\n";
    let g = chess::parse_games(pgn.as_bytes()).unwrap().remove(0);
    let gid = store::import_single_game(&db, "M", &g).unwrap();

    // Simulate a v19 database with the old CHECK(seconds > 0) table and an existing row.
    {
        let conn = store::open(&db).unwrap();
        conn.execute_batch(&format!(
            "DROP TABLE master_sessions;
             CREATE TABLE master_sessions (
               id TEXT PRIMARY KEY,
               game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
               side TEXT NOT NULL CHECK(side IN ('white','black')),
               start_ply INTEGER NOT NULL DEFAULT 0,
               seconds INTEGER NOT NULL CHECK(seconds > 0),
               cursor INTEGER NOT NULL DEFAULT 0,
               guessed_move TEXT,
               audio_json TEXT,
               revealed INTEGER NOT NULL DEFAULT 0,
               started_at INTEGER NOT NULL,
               review_json TEXT NOT NULL DEFAULT '[]',
               updated INTEGER NOT NULL
             );
             INSERT INTO master_sessions(id,game_id,side,start_ply,seconds,cursor,revealed,started_at,review_json,updated)
             VALUES('legacy-sess', {gid}, 'white', 0, 60, 0, 0, 1700000000, '[]', 1700000000);
             PRAGMA user_version=19;"
        ))
        .unwrap();
    }

    store::initialize(&db).unwrap();
    let conn = store::open(&db).unwrap();
    let ver: u32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ver, store::CURRENT_SCHEMA_VERSION);
    drop(conn);

    // Existing row survived migration.
    let legacy = store::load_master_session(&db, "legacy-sess")
        .unwrap()
        .expect("legacy session preserved");
    assert_eq!(legacy.seconds, 60);

    // Zero-second (timer-off) sessions now persist and reload cleanly.
    let zero = store::MasterSessionRecord {
        id: "timer-off-sess".into(),
        game_id: gid,
        side: "white".into(),
        start_ply: 0,
        seconds: 0,
        cursor: 0,
        guessed_move: Some("e2e4".into()),
        audio_json: None,
        revealed: false,
        started_at: 1_700_000_010,
        review_json: "[]".into(),
        updated: 1_700_000_010,
    };
    store::save_master_session(&db, &zero).unwrap();
    let loaded = store::load_master_session(&db, "timer-off-sess")
        .unwrap()
        .expect("zero-second session loaded");
    assert_eq!(loaded.seconds, 0);
    assert_eq!(loaded.guessed_move.as_deref(), Some("e2e4"));

    std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
}
