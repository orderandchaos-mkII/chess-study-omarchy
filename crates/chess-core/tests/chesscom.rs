use chess_core::{
    chess,
    chesscom::{self, PublicApi, Response, StatsFilter},
    personal_analysis, store,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

#[test]
fn legacy_reviews_gain_persistent_phase_summaries_and_keep_their_game_identity() {
    use chess_core::{
        game_phase,
        personal_analysis::{Evaluation, assess},
    };
    let f = Fixture::new();
    let source = f.0.with_extension("pgn");
    std::fs::write(&source,"[White \"Opponent\"]\n[Black \"Tester\"]\n[Result \"1-0\"]\n\n1. e4 e5 2. Nf3 Nc6 3. Bb5 Nf6 4. O-O Nxe4 5. d4 Nd6 6. Bxc6 dxc6 7. dxe5 Nf5 8. Qxd8+ Kxd8 9. Nc3 Be6 1-0").unwrap();
    store::import(&f.0, &source, "Personal", &AtomicBool::new(false), |_| {}).unwrap();
    let db = store::open(&f.0).unwrap();
    let id: i64 = db
        .query_row("SELECT id FROM games", [], |r| r.get(0))
        .unwrap();
    db.execute("INSERT INTO chesscom_accounts(id,username,collection,profile) VALUES(7,'Tester','Personal','{}')",[]).unwrap();
    db.execute("INSERT INTO chesscom_games(account,url,game_id,ended,time_class,rated,side,opponent,outcome,termination,opening,raw) VALUES(7,'fixture',?,1,'rapid',1,'black','Opponent','loss','resigned','Berlin','{}')",[id]).unwrap();
    let game = store::load_game(&f.0, id).unwrap();
    let ev = Evaluation {
        cp_white: Some(-80),
        mate_white: None,
        depth: 16,
        best: String::new(),
    };
    let moves = game
        .mainline()
        .windows(2)
        .map(|p| {
            assess(
                p[0],
                p[1],
                if game.nodes[p[0]].fen.split_whitespace().nth(1) == Some("w") {
                    "white"
                } else {
                    "black"
                },
                &game.nodes[p[1]].uci,
                &game.nodes[p[1]].san,
                "",
                ev.clone(),
                ev.clone(),
            )
        })
        .collect::<Vec<_>>();
    let data = json!({"game_id":id,"version":2,"engine_sha256":"fixture","nodes":100000,"updated":123,"summary":{"black":{"moves":9,"compared_moves":9,"cp_loss_sum":0}},"moves":moves});
    let filters = store::Filters {
        collection: "Personal".into(),
        ..Default::default()
    };
    assert!(
        !store::search(&f.0, &filters, Arc::new(AtomicBool::new(false)))
            .unwrap()
            .games[0]
            .reviewed
    );
    db.execute("INSERT INTO game_analyses(game_id,engine,nodes,version,summary,data,updated) VALUES(?,'fixture',100000,2,?,?,123)",rusqlite::params![id,data["summary"].to_string(),data.to_string()]).unwrap();
    store::initialize(&f.0).unwrap(); // Upgrade existing reviews on opening the database.
    let loaded = personal_analysis::load(&f.0, id).unwrap().unwrap();
    assert_eq!(loaded["game"]["headers"]["Black"], "Tester");
    let mut evidence = loaded["moves"].clone();
    for m in evidence.as_array_mut().unwrap() {
        assert_eq!(
            m["classification"]["version"],
            chess_core::move_classification::VERSION
        );
        m.as_object_mut().unwrap().remove("classification");
    }
    assert_eq!(evidence, data["moves"]);
    assert_eq!(loaded["updated"], 123);
    assert_eq!(loaded["summary"]["phase_version"], game_phase::VERSION);
    assert_eq!(
        loaded["summary"]["analytics_version"],
        chess_core::analytics::VERSION
    );
    assert_eq!(loaded["summary"]["black"]["analytics"]["games"], 1);
    assert_eq!(loaded["summary"]["black"]["analytics"]["pv_positions"], 0);
    assert!(
        store::search(&f.0, &filters, Arc::new(AtomicBool::new(false)))
            .unwrap()
            .games[0]
            .reviewed
    );
    let stats = chesscom::statistics(
        &f.0,
        &StatsFilter {
            account: 7,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(stats["detail"]["games"], 1);
    assert_eq!(stats["detail"]["moves"], 9);
    assert_eq!(stats["detail_months"]["1970-01 · rapid"]["moves"], 9);
    let filtered = chesscom::statistics(
        &f.0,
        &StatsFilter {
            account: 7,
            side: Some("white".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(filtered["detail"]["games"], 0);
    assert_eq!(stats["games"][0]["outcome"], "loss"); // Later loss cannot erase a good opening.
    assert_eq!(stats["games"][0]["opening_exit"]["status"], "advantage");
    assert_eq!(stats["games"][0]["opening_exit"]["cp"], 80);
    let before: String = db
        .query_row(
            "SELECT data FROM game_analyses WHERE game_id=?",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    store::initialize(&f.0).unwrap();
    let after: String = db
        .query_row(
            "SELECT data FROM game_analyses WHERE game_id=?",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(before, after);
    let endpoint = loaded["phases"]["opening_end"]["node"].as_u64().unwrap() as usize;
    let chapter = game_phase::extract_line(&game, endpoint).unwrap();
    let chapter_id = store::save_chapter(&f.0, None, "Berlin", "black", &chapter.to_pgn()).unwrap();
    let saved = store::chapters(&f.0)
        .unwrap()
        .into_iter()
        .find(|c| c.id == chapter_id)
        .unwrap();
    let chapter = chess::parse_games(saved.pgn.as_bytes()).unwrap().remove(0);
    assert!(chapter.nodes.len() < game.nodes.len());
    assert_eq!(chapter.headers["Result"], "*");
}
struct Fixture(PathBuf);
#[test]
fn gym_discovery_snapshots_the_latest_forty_account_games_including_unreviewed_games() {
    let f = Fixture::new();
    let source = f.0.with_extension("pgn");
    let pgn = (0..45)
        .map(|i| {
            let mut game = chess::Game::new(chess::START_FEN).unwrap();
            game.headers.insert("Event".into(), format!("Game {i}"));
            game.add_move(0, "a2a3").unwrap();
            game.to_pgn()
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    std::fs::write(&source, pgn).unwrap();
    store::import(&f.0, &source, "Personal", &AtomicBool::new(false), |_| {}).unwrap();
    let c = store::open(&f.0).unwrap();
    c.execute("INSERT INTO chesscom_accounts(id,username,collection,profile) VALUES(7,'Tester','Personal','{}'),(8,'Other','Other','{}')",[]).unwrap();
    let mut ids = vec![];
    for i in 0..45 {
        let id: i64 = c
            .query_row(
                "SELECT id FROM games WHERE event=?1",
                [format!("Game {i}")],
                |r| r.get(0),
            )
            .unwrap();
        ids.push(id);
        c.execute("INSERT INTO chesscom_games(account,url,game_id,ended,time_class,rated,side,opponent,outcome,termination,opening,raw) VALUES(?1,?2,?3,?4,'rapid',1,'white','Opponent','loss','resigned','','{}')",rusqlite::params![if i==44{8}else{7},format!("fixture:{i}"),id,i]).unwrap();
    }
    let sources = chess_core::gym::personal::recent(&c, 7).unwrap();
    assert_eq!(sources.len(), 40);
    assert_eq!(sources[0].key, format!("game:{}", ids[43]));
    assert_eq!(sources[39].key, format!("game:{}", ids[4]));
    assert!(sources.iter().all(|s| s.review.is_none()));
    assert!(!sources.iter().any(|s| s.key == format!("game:{}", ids[44])));
}
#[test]
fn local_training_summary_counts_upserts_once_keeps_half_credit_and_chapter_revisions() {
    let f = Fixture::new();
    let id = "1790812800000000000";
    let data = json!({"mode":"master","entries":[{"verdict":"PlayedMove"},{"verdict":"EngineBest"},{"verdict":"Incorrect"}]});
    store::save_review(&f.0, id, &data.to_string()).unwrap();
    store::save_review(&f.0, id, &data.to_string()).unwrap();
    store::save_review(&f.0,"practice",&json!({"mode":"repertoire","title":"Spanish","entries":[{"chapter":"7","revision":1,"correct":true},{"chapter":"7","revision":2,"correct":false}]}).to_string()).unwrap();
    let result = chess_core::analytics::training_statistics(&f.0).unwrap();
    assert_eq!(result["sessions"], 2);
    let months = result["months"].as_object().unwrap();
    let master = months
        .iter()
        .find(|(k, _)| k.ends_with("Guess the Move"))
        .unwrap()
        .1;
    assert_eq!(master["attempts"], 3);
    assert_eq!(master["correct"], 1);
    assert_eq!(master["half_points"], 3);
    assert_eq!(result["chapters"].as_object().unwrap().len(), 2);
    assert_eq!(
        result["chapters"]["Spanish · chapter 7 · revision 1"]["correct"],
        1
    );
    assert_eq!(
        result["chapters"]["Spanish · chapter 7 · revision 2"]["correct"],
        0
    );
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/test-data/chesscom-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let f = Self(dir.join("test.sqlite"));
        store::initialize(&f.0).unwrap();
        f
    }
    fn account(&self) {
        let mut api = Mock::new(vec![("", ok(json!({"username":"Tester","player_id":7})))]);
        chesscom::connect(&self.0, " Tester ", &mut api, &AtomicBool::new(false)).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}
struct Mock {
    queue: VecDeque<(String, Response)>,
    seen: Vec<(String, Option<String>)>,
}
impl Mock {
    fn new(rows: Vec<(&str, Response)>) -> Self {
        Self {
            queue: rows.into_iter().map(|(a, b)| (a.to_owned(), b)).collect(),
            seen: vec![],
        }
    }
}
impl PublicApi for Mock {
    fn get(
        &mut self,
        url: &str,
        etag: Option<&str>,
        _: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<Response, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("Sync cancelled".into());
        }
        self.seen.push((url.into(), etag.map(str::to_string)));
        let (suffix, r) = self.queue.pop_front().expect("Unexpected request");
        assert_eq!(
            url,
            format!("https://api.chess.com/pub/player/tester{suffix}")
        );
        Ok(r)
    }
}
fn ok(body: Value) -> Response {
    Response {
        status: 200,
        body: body.to_string(),
        etag: Some("v1".into()),
        ..Default::default()
    }
}
fn raw(n: usize, side: &str, result: &str) -> Value {
    let (white, black) = if side == "white" {
        ("Tester", "Opponent")
    } else {
        ("Opponent", "Tester")
    };
    let pgn = format!(
        "[Event \"Live Chess\"]\n[White \"{white}\"]\n[Black \"{black}\"]\n[Result \"{result}\"]\n[Date \"2024.01.01\"]\n[ECO \"C20\"]\n[ECOUrl \"https://www.chess.com/openings/Kings-Pawn-Game\"]\n\n1. e4 {{[%clk 0:10:00]}} e5 2. Nf3 {result}\n"
    );
    json!({"url":format!("https://www.chess.com/game/live/{n}"),"rules":"chess","pgn":pgn,"end_time":1704067200+n as i64,"time_class":"rapid","time_control":"600","rated":true,"white":{"username":white,"rating":1400+n,"result":if result=="1-0"{"win"}else if result=="0-1"{"resigned"}else{"agreed"}},"black":{"username":black,"rating":1500+n,"result":if result=="0-1"{"win"}else if result=="1-0"{"resigned"}else{"agreed"}}})
}
fn import(f: &Fixture, games: Vec<Value>) -> (u64, u64, u64, u64) {
    chesscom::import_archive(
        &f.0,
        7,
        "tester",
        "Chess.com · tester",
        "2024/01",
        &json!({"games":games}),
        &ok(json!({})),
        &AtomicBool::new(false),
    )
    .unwrap()
}
fn stats(f: &Fixture) -> Value {
    chesscom::statistics(
        &f.0,
        &StatsFilter {
            account: 7,
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn position_record_uses_the_game_account_and_colour_and_counts_a_repeated_position_once() {
    let f = Fixture::new();
    f.account();
    let mut repeated = raw(1, "black", "0-1");
    repeated["pgn"] = json!(repeated["pgn"].as_str().unwrap().replace(
        "1. e4 {[%clk 0:10:00]} e5 2. Nf3",
        "1. Nf3 Nf6 2. Ng1 Ng8 3. e4 e5"
    ));
    assert_eq!(
        import(
            &f,
            vec![repeated, raw(2, "black", "1/2-1/2"), raw(3, "white", "1-0")]
        )
        .0,
        3
    );
    let db = store::open(&f.0).unwrap();
    let id = db
        .query_row(
            "SELECT game_id FROM chesscom_games WHERE account=7 AND outcome='win' AND side='black'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let mut api = Mock::new(vec![("", ok(json!({"username":"Opponent","player_id":8})))]);
    let other = chesscom::connect(&f.0, "tester", &mut api, &AtomicBool::new(false)).unwrap();
    chesscom::import_archive(
        &f.0,
        8,
        "opponent",
        other["collection"].as_str().unwrap(),
        "2024/01",
        &json!({"games":[raw(4,"white","0-1")]}),
        &ok(json!({})),
        &AtomicBool::new(false),
    )
    .unwrap();
    for fen in [
        chess::START_FEN.to_owned(),
        chess::play(chess::START_FEN, "e2e4").unwrap().fen,
    ] {
        let record = chesscom::position_record(&f.0, id, &fen).unwrap().unwrap();
        assert_eq!(record["headline"], "As Black, you won 1 of 2 games.");
        assert_eq!(record["record"]["draws"], 1);
        // Account identity still matches historical games after a username change.
        let filters = store::Filters {
            collection: "Chess.com · tester".into(),
            chesscom_account: Some(7),
            player: Some("renamed".into()),
            color: Some("black".into()),
            fen: Some(fen),
            ..Default::default()
        };
        let found = store::search(&f.0, &filters, Arc::new(AtomicBool::new(false))).unwrap();
        assert_eq!(
            (found.total, found.outcomes.black, found.outcomes.draws),
            (2, 1, 1)
        );
    }
    let unplayed = chess::play(chess::START_FEN, "a2a3").unwrap().fen;
    assert_eq!(
        chesscom::position_record(&f.0, id, &unplayed)
            .unwrap()
            .unwrap()["record"]["wins"],
        0
    );
    assert!(
        chesscom::position_record(&f.0, -1, &unplayed)
            .unwrap()
            .is_none()
    );
}
#[test]
fn scouting_freezes_the_latest_forty_after_filters_and_survives_reopening() {
    use chess_core::scouting;
    let f = Fixture::new();
    f.account();
    let rows = (1..=100)
        .map(|n| {
            let mut g = raw(n, if n % 4 == 0 { "white" } else { "black" }, "1-0");
            g["time_class"] = json!(if n % 2 == 0 { "rapid" } else { "blitz" });
            g["rated"] = json!(n % 3 == 0);
            if n == 98 {
                g["end_time"] = json!(1704067300);
            }
            g
        })
        .collect();
    assert_eq!(import(&f, rows), (100, 0, 0, 0));
    let filters = StatsFilter {
        account: 7,
        time_class: Some("rapid".into()),
        offset: 999,
        ..Default::default()
    };
    let report = scouting::create(&f.0, &filters).unwrap();
    let games = report["games"].as_array().unwrap();
    assert_eq!(games.len(), 40);
    assert_eq!(games[0]["id"], 100);
    assert_eq!(games[1]["id"], 98);
    assert_eq!(games.last().unwrap()["id"], 22);
    assert!(games.iter().all(|g| g["time_class"] == "rapid"));
    assert_eq!(report["summary"]["analyzed"], 0);
    let smaller = scouting::create(
        &f.0,
        &StatsFilter {
            account: 7,
            time_class: Some("rapid".into()),
            side: Some("black".into()),
            rated: Some(true),
            from: Some(1704067250),
            to: Some(1704067290),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        smaller["games"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["id"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        vec![78, 66, 54]
    );
    import(&f, vec![raw(200, "white", "1-0")]);
    store::initialize(&f.0).unwrap();
    let id = report["id"].as_i64().unwrap();
    assert_eq!(scouting::load(&f.0, id).unwrap(), report);
    assert_eq!(scouting::list(&f.0, 7, 0).unwrap()["total"], 2);
    assert!(
        scouting::list(&f.0, 99, 0).unwrap()["reports"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        scouting::create(
            &f.0,
            &StatsFilter {
                account: 7,
                time_class: Some("daily".into()),
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(
        scouting::create(
            &f.0,
            &StatsFilter {
                account: 7,
                from: Some(2),
                to: Some(1),
                ..Default::default()
            }
        )
        .is_err()
    );
    let db = store::open(&f.0).unwrap();
    let plan=db.prepare("EXPLAIN QUERY PLAN SELECT game_id FROM chesscom_games WHERE account=7 AND time_class='rapid' ORDER BY ended DESC,game_id DESC LIMIT 40").unwrap().query_map([],|r|r.get::<_,String>(3)).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap().join(" ");
    assert!(plan.contains("chesscom_games_speed"));
    assert!(!plan.contains("TEMP B-TREE"));
}
#[test]
fn schema_nine_upgrade_adds_scouting_without_changing_games() {
    let f = Fixture::new();
    f.account();
    import(&f, vec![raw(1, "white", "1-0")]);
    store::open(&f.0)
        .unwrap()
        .execute_batch("DROP TABLE scout_reports; PRAGMA user_version=9")
        .unwrap();
    store::initialize(&f.0).unwrap();
    assert_eq!(stats(&f)["total"]["games"], 1);
    assert_eq!(
        chess_core::scouting::create(
            &f.0,
            &StatsFilter {
                account: 7,
                ..Default::default()
            }
        )
        .unwrap()["summary"]["games"],
        1
    );
}
#[test]
fn profile_link_persists_disconnect_keeps_games_and_reconnect_uses_stable_identity() {
    let f = Fixture::new();
    f.account();
    import(&f, vec![raw(1, "white", "1-0")]);
    chesscom::disconnect(&f.0, 7).unwrap();
    assert_eq!(chesscom::accounts(&f.0).unwrap()[0]["connected"], false);
    assert_eq!(stats(&f)["total"]["games"], 1);
    let mut api = Mock::new(vec![("", ok(json!({"username":"Renamed","player_id":7})))]);
    let account = chesscom::connect(&f.0, "tester", &mut api, &AtomicBool::new(false)).unwrap();
    assert_eq!(account["username"], "renamed");
    assert_eq!(account["collection"], "Chess.com · tester");
    assert_eq!(account["games"], 1);
    assert_eq!(account["connected"], true);
    assert!(chesscom::username("test@example.com").is_err());
    assert!(chesscom::username("a/b").is_err());
    assert!(chesscom::archive_month("tester", "https://evil.example/tester/2024/01").is_err());
    assert!(
        chesscom::archive_month(
            "tester",
            "https://api.chess.com/pub/player/tester/games/2024/13"
        )
        .is_err()
    );
    let mut api = Mock::new(vec![(
        "",
        Response {
            status: 404,
            ..Default::default()
        },
    )]);
    assert!(chesscom::connect(&f.0, "tester", &mut api, &AtomicBool::new(false)).is_err());
    assert_eq!(chesscom::accounts(&f.0).unwrap().len(), 1);
}
#[test]
fn provider_identity_deduplicates_metadata_changes_but_preserves_distinct_identical_games() {
    let f = Fixture::new();
    f.account();
    let a = raw(1, "white", "1-0");
    let mut b = a.clone();
    b["url"] = json!("https://www.chess.com/game/live/2");
    assert_eq!(import(&f, vec![a.clone(), b]), (2, 0, 0, 0));
    let before = stats(&f);
    let mut updated = a;
    updated["accuracies"] = json!({"white":91.5});
    updated["pgn"] = json!(
        updated["pgn"]
            .as_str()
            .unwrap()
            .replace("Live Chess", "Updated event")
    );
    assert_eq!(import(&f, vec![updated]), (0, 1, 0, 0));
    let after = stats(&f);
    assert_eq!(before["games"][1]["id"], after["games"][1]["id"]);
    assert_eq!(after["total"]["games"], 2);
    assert_eq!(after["total"]["accuracy_sum"], 91.5);
    assert_eq!(store::collections(&f.0).unwrap()[0].1, 2);
    let search = store::search(
        &f.0,
        &store::Filters {
            collection: "Chess.com · tester".into(),
            fen: Some(chess::START_FEN.into()),
            ..Default::default()
        },
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert_eq!(search.total, 2);
    let game = store::load_game(&f.0, after["games"][1]["id"].as_i64().unwrap()).unwrap();
    assert!(game.nodes[1].comment.contains("%clk"));
    assert_eq!(game.headers["TimeControl"], "600");
}
#[test]
fn malformed_games_have_no_orphans_and_incomplete_months_retry_without_cache_headers() {
    let f = Fixture::new();
    f.account();
    let mut invalid = raw(2, "white", "1-0");
    invalid["pgn"] =
        json!("[White \"Tester\"]\n[Black \"Opponent\"]\n[Result \"1-0\"]\n\n1. e5 1-0");
    let mut variant = raw(3, "white", "1-0");
    variant["rules"] = json!("chess960");
    assert_eq!(
        import(&f, vec![raw(1, "white", "1-0"), invalid, variant]),
        (1, 0, 1, 1)
    );
    let db = store::open(&f.0).unwrap();
    assert_eq!(
        db.query_row("SELECT complete FROM chesscom_archives", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(store::collections(&f.0).unwrap()[0].1, 1);
    let mut api = Mock::new(vec![
        (
            "/games/archives",
            ok(json!({"archives":["https://api.chess.com/pub/player/tester/games/2024/01"]})),
        ),
        ("/stats", ok(json!({}))),
        (
            "/games/2024/01",
            ok(json!({"games":[raw(1,"white","1-0"),raw(2,"white","1-0")]})),
        ),
    ]);
    let done = chesscom::sync(&f.0, 7, false, &mut api, &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(done.imported, 1);
    assert_eq!(done.existing, 1);
    assert_eq!(api.seen[2].1, None);
    assert_eq!(stats(&f)["total"]["games"], 2);
}
#[test]
fn sync_resumes_committed_months_after_rate_limit_and_uses_conditional_requests() {
    let f = Fixture::new();
    f.account();
    let archives = json!({"archives":["https://api.chess.com/pub/player/tester/games/2024/01","https://api.chess.com/pub/player/tester/games/2024/02"]});
    let mut api = Mock::new(vec![
        ("/games/archives", ok(archives.clone())),
        ("/stats", ok(json!({}))),
        (
            "/games/2024/01",
            ok(json!({"games":[raw(1,"white","1-0")]})),
        ),
        (
            "/games/2024/02",
            Response {
                status: 429,
                retry_after: Some("60".into()),
                ..Default::default()
            },
        ),
    ]);
    let error =
        chesscom::sync(&f.0, 7, false, &mut api, &AtomicBool::new(false), |_| {}).unwrap_err();
    assert!(error.contains("rate limiting"));
    assert_eq!(stats(&f)["total"]["games"], 1);
    assert!(chesscom::accounts(&f.0).unwrap()[0]["last_sync"].is_null());
    // A restart/reopen or full refresh cannot bypass the persisted wait.
    let mut blocked = Mock::new(vec![]);
    assert!(
        chesscom::sync(&f.0, 7, true, &mut blocked, &AtomicBool::new(false), |_| {})
            .unwrap_err()
            .contains("requested a wait")
    );
    assert!(blocked.seen.is_empty());
    assert!(
        chesscom::connect(&f.0, "tester", &mut blocked, &AtomicBool::new(false))
            .unwrap_err()
            .contains("requested a wait")
    );
    store::set_setting(
        &f.0,
        "chesscom_retry_until",
        &(chesscom::now() - 1).to_string(),
    )
    .unwrap();
    let mut api = Mock::new(vec![
        ("/games/archives", ok(archives)),
        (
            "/stats",
            ok(json!({"chess_rapid":{"last":{"rating":1410}}})),
        ),
        (
            "/games/2024/01",
            Response {
                status: 304,
                ..Default::default()
            },
        ),
        (
            "/games/2024/02",
            ok(json!({"games":[raw(2,"black","0-1")]})),
        ),
    ]);
    let done = chesscom::sync(&f.0, 7, false, &mut api, &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(done.months, 2);
    assert_eq!(done.imported, 1);
    assert_eq!(api.seen[2].1.as_deref(), Some("v1"));
    assert!(chesscom::accounts(&f.0).unwrap()[0]["last_error"].is_null());
    assert_eq!(stats(&f)["total"]["games"], 2);
    let cancel = AtomicBool::new(false);
    let mut api = Mock::new(vec![
        (
            "/games/archives",
            ok(json!({"archives":["https://api.chess.com/pub/player/tester/games/2024/03"]})),
        ),
        ("/stats", ok(json!({}))),
    ]);
    let failed = chesscom::sync(&f.0, 7, false, &mut api, &cancel, |_| {
        cancel.store(true, Ordering::Relaxed)
    });
    assert!(failed.is_err());
}
#[test]
fn cancelled_month_and_invalid_cache_never_mark_archive_complete() {
    let f = Fixture::new();
    f.account();
    assert!(
        chesscom::import_archive(
            &f.0,
            7,
            "tester",
            "Chess.com · tester",
            "2024/01",
            &json!({"games":[raw(1,"white","1-0")]}),
            &ok(json!({})),
            &AtomicBool::new(true)
        )
        .is_err()
    );
    assert_eq!(stats(&f)["total"]["games"], 0);
    let mut api = Mock::new(vec![
        (
            "/games/archives",
            ok(json!({"archives":["https://api.chess.com/pub/player/tester/games/2024/01"]})),
        ),
        ("/stats", ok(json!({}))),
        (
            "/games/2024/01",
            Response {
                status: 304,
                ..Default::default()
            },
        ),
    ]);
    assert!(
        chesscom::sync(&f.0, 7, false, &mut api, &AtomicBool::new(false), |_| {})
            .unwrap_err()
            .contains("cache")
    );
    let db = store::open(&f.0).unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM chesscom_archives", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
#[test]
fn stats_filter_before_pagination_keep_rating_categories_separate_and_report_coverage() {
    let f = Fixture::new();
    f.account();
    let games = (0..75)
        .map(|n| {
            let mut g = raw(
                n,
                if n % 2 == 0 { "white" } else { "black" },
                if n % 3 == 0 {
                    "1/2-1/2"
                } else if n % 2 == 0 {
                    "1-0"
                } else {
                    "0-1"
                },
            );
            if n % 2 == 0 {
                g["time_class"] = json!("blitz");
                g["time_control"] = json!("180");
            }
            if n == 0 {
                g["accuracies"] = json!({"white":80});
            }
            g
        })
        .collect();
    assert_eq!(import(&f, games), (75, 0, 0, 0));
    let all = stats(&f);
    assert_eq!(all["total"]["games"], 75);
    assert_eq!(all["total"]["draws"], 25);
    assert_eq!(all["total"]["wins"], 50);
    assert_eq!(all["total"]["losses"], 0);
    assert_eq!(all["total"]["accuracy_games"], 1);
    assert_eq!(all["analyzed_games"], 0);
    assert!(all["mean_cp_loss"].is_null());
    assert_eq!(all["average_moves"], 2.0);
    assert_eq!(all["longest_win_streak"], 2);
    assert_eq!(all["groups"]["months"]["2024-01 · blitz"]["rating"], 1474);
    assert_eq!(all["groups"]["months"]["2024-01 · rapid"]["rating"], 1573);
    let page = chesscom::statistics(
        &f.0,
        &StatsFilter {
            account: 7,
            offset: 50,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(page["games"].as_array().unwrap().len(), 25);
    assert!(page["games"].as_array().unwrap().iter().all(|g| {
        !all["games"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == g["id"])
    }));
    assert_eq!(page["groups"], all["groups"]);
    assert_eq!(page["detail"], all["detail"]);
    assert_eq!(
        all["groups"]["opponent_strength"]["51–200 lower"]["games"],
        37
    );
    assert_eq!(all["groups"]["hour"]["00"]["games"], 75);
    assert_eq!(all["groups"]["length"]["1–20 moves"]["games"], 75);
    assert_eq!(page["groups"]["months"], all["groups"]["months"]);
    assert_eq!(
        all["groups"]["months"]["2024-01 · blitz"]["accuracy_sum"],
        80.0
    );
    assert_eq!(
        all["groups"]["months"]["2024-01 · blitz"]["accuracy_games"],
        1
    );
    assert_eq!(
        all["groups"]["months"]["2024-01 · rapid"]["accuracy_games"],
        0
    );
    assert_eq!(page["opening_sides"], all["opening_sides"]);
    assert_eq!(
        all["opening_sides"]["white"]["Kings Pawn Game"]["games"],
        38
    );
    assert_eq!(
        all["opening_sides"]["black"]["Kings Pawn Game"]["games"],
        37
    );
    let filtered = chesscom::statistics(
        &f.0,
        &StatsFilter {
            account: 7,
            time_class: Some("blitz".into()),
            side: Some("white".into()),
            from: Some(1704067210),
            to: Some(1704067220),
            rated: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(filtered["total"]["games"], 5);
    assert_eq!(filtered["groups"]["months"].as_object().unwrap().len(), 1);
    assert_eq!(filtered["groups"]["months"]["2024-01 · blitz"]["games"], 5);
    assert_eq!(
        filtered["groups"]["months"]["2024-01 · blitz"]["accuracy_games"],
        0
    );
    assert_eq!(filtered["groups"]["opening"]["Kings Pawn Game"]["games"], 5);
    assert_eq!(
        filtered["opening_sides"]["white"]["Kings Pawn Game"]["games"],
        5
    );
    assert!(filtered["opening_sides"].get("black").is_none());
    let id = all["games"][0]["id"].as_i64().unwrap();
    store::open(&f.0).unwrap().execute("INSERT INTO game_analyses VALUES(?,'test',100000,1,?,'{}',1)",rusqlite::params![id,json!({"white":{"cp_loss_sum":120,"compared_moves":2,"large_losses":1},"black":{"cp_loss_sum":999,"compared_moves":3}}).to_string()]).unwrap();
    let analyzed = stats(&f);
    assert_eq!(analyzed["analyzed_games"], 1);
    assert_eq!(analyzed["mean_cp_loss"], 60.0);
    assert_eq!(analyzed["compared_moves"], 2);
    // Separate accounts retain their own database, totals and imported identity.
    let mut api = Mock::new(vec![("", ok(json!({"username":"Opponent","player_id":8})))]);
    let a = chesscom::connect(&f.0, "tester", &mut api, &AtomicBool::new(false)).unwrap();
    chesscom::import_archive(
        &f.0,
        8,
        "opponent",
        a["collection"].as_str().unwrap(),
        "2024/01",
        &json!({"games":[raw(1,"white","1-0")]}),
        &ok(json!({})),
        &AtomicBool::new(false),
    )
    .unwrap();
    let other = chesscom::statistics(
        &f.0,
        &StatsFilter {
            account: 8,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(other["total"]["games"], 1);
    assert_eq!(other["total"]["losses"], 1);
    assert_eq!(stats(&f)["total"]["games"], 75);
}
#[test]
fn opening_colours_use_the_profile_side_and_keep_outcomes_and_accuracy_separate() {
    let f = Fixture::new();
    f.account();
    let mut white_win = raw(1, "white", "1-0");
    white_win["accuracies"] = json!({"white":80,"black":99});
    let mut white_draw = raw(2, "white", "1/2-1/2");
    white_draw["accuracies"] = json!({"white":40,"black":98});
    let mut black_loss = raw(3, "black", "1-0");
    black_loss["accuracies"] = json!({"white":95,"black":30});
    import(
        &f,
        vec![white_win, white_draw, black_loss, raw(4, "black", "1-0")],
    );
    let result = stats(&f);
    let white = &result["opening_sides"]["white"]["Kings Pawn Game"];
    let black = &result["opening_sides"]["black"]["Kings Pawn Game"];
    assert_eq!(white["games"], 2);
    assert_eq!(white["wins"], 1);
    assert_eq!(white["draws"], 1);
    assert_eq!(white["losses"], 0);
    assert_eq!(white["accuracy_sum"], 120.0);
    assert_eq!(white["accuracy_games"], 2);
    assert_eq!(black["games"], 2);
    assert_eq!(black["wins"], 0);
    assert_eq!(black["draws"], 0);
    assert_eq!(black["losses"], 2);
    assert_eq!(black["accuracy_sum"], 30.0);
    assert_eq!(black["accuracy_games"], 1);
    let black_only = chesscom::statistics(
        &f.0,
        &StatsFilter {
            account: 7,
            side: Some("black".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(black_only["opening_sides"].get("white").is_none());
    assert_eq!(
        &black_only["opening_sides"]["black"]["Kings Pawn Game"],
        black
    );
}
#[test]
#[ignore = "requires CHESS_STUDY_TEST_ENGINE for native review"]
fn native_review_persists_complete_game_uses_cache_and_honors_cancellation() {
    let f = Fixture::new();
    f.account();
    let mut game = raw(1, "white", "0-1");
    game["pgn"] = json!(
        "[White \"Tester\"]\n[Black \"Opponent\"]\n[Result \"0-1\"]\n\n1. f3 e5 2. g4 Qh4# 0-1"
    );
    import(&f, vec![game]);
    let id = stats(&f)["games"][0]["id"].as_i64().unwrap();
    let engine = PathBuf::from(std::env::var_os("CHESS_STUDY_TEST_ENGINE").unwrap());
    let cancel = AtomicBool::new(false);
    assert!(
        personal_analysis::analyze_game(&f.0, id, &engine, &cancel, |done, _| {
            if done == 1 {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .is_err()
    );
    assert!(personal_analysis::load(&f.0, id).unwrap().is_none());
    cancel.store(false, Ordering::Relaxed);
    let analyzed = personal_analysis::analyze_game(&f.0, id, &engine, &cancel, |_, _| {}).unwrap();
    assert_eq!(analyzed["moves"].as_array().unwrap().len(), 4);
    assert_eq!(analyzed["moves"][3]["after"]["mate_white"], -1);
    assert_eq!(analyzed["summary"]["white"]["moves"], 2);
    assert_eq!(analyzed["summary"]["black"]["moves"], 2);
    assert_eq!(
        analyzed["analytics"]["black"]["mates"]["Mate in 1"]["found"],
        1
    );
    assert!(!analyzed["moves"][0]["pv"].as_array().unwrap().is_empty());
    let cached = personal_analysis::analyze_game(&f.0, id, &engine, &cancel, |_, _| {
        panic!("Cached review must not run engine")
    })
    .unwrap();
    assert_eq!(analyzed, cached);
    let report = chess_core::scouting::create(
        &f.0,
        &StatsFilter {
            account: 7,
            ..Default::default()
        },
    )
    .unwrap();
    let report = chess_core::scouting::analyze(
        &f.0,
        report["id"].as_i64().unwrap(),
        &engine,
        &cancel,
        |_, _, _, _| panic!("Scouting should reuse the native game review"),
    )
    .unwrap();
    assert_eq!(report["summary"]["analyzed"], 1);
    assert_eq!(report["summary"]["moves"], 2);
    assert_eq!(report["summary"]["detail"]["games"], 1);
    assert_eq!(report["summary"]["detail"]["moves"], 2);
    assert_eq!(report["status"], "complete");
    assert_eq!(
        report["games"][0]["analysis"]["engine_sha256"],
        analyzed["engine_sha256"]
    );
    cancel.store(true, Ordering::Relaxed);
    assert!(personal_analysis::analyze_game(&f.0, id, &engine, &cancel, |_, _| {}).is_err());
    assert!(personal_analysis::load(&f.0, id).unwrap().is_some());
}

#[test]
#[ignore = "requires CHESS_STUDY_TEST_ENGINE for native sacrifice verification"]
fn native_review_recognizes_a_queen_sacrifice_leading_to_smothered_mate() {
    let f = Fixture::new();
    f.account();
    let mut game = raw(1, "white", "1-0");
    game["pgn"] = json!(
        "[White \"Tester\"]\n[Black \"Opponent\"]\n[Result \"1-0\"]\n[SetUp \"1\"]\n[FEN \"5r1k/6pp/4Q2N/8/8/8/8/K7 w - - 0 1\"]\n\n1. Qg8+ Rxg8 2. Nf7# 1-0"
    );
    import(&f, vec![game]);
    let id = stats(&f)["games"][0]["id"].as_i64().unwrap();
    let engine = PathBuf::from(std::env::var_os("CHESS_STUDY_TEST_ENGINE").unwrap());
    let review =
        personal_analysis::analyze_game(&f.0, id, &engine, &AtomicBool::new(false), |_, _| {})
            .unwrap();
    assert_eq!(review["moves"][0]["classification"]["name"], "Brilliant");
    assert_eq!(
        review["moves"][0]["classification"]["sacrifice"]["line"],
        json!(["Rxg8", "Nf7#"])
    );
    assert_eq!(
        review["moves"][0]["classification"]["sacrifice"]["material_conceded"],
        7.0
    );
    assert_eq!(review["moves"][2]["after"]["mate_white"], 1);
}

#[test]
fn public_archive_record_keeps_daily_clock_opening_accuracy_and_legal_positions() {
    let f = Fixture::new();
    let mut api = Mock::new(vec![("", ok(json!({"username":"erik","player_id":7})))]);
    chesscom::connect(&f.0, "tester", &mut api, &AtomicBool::new(false)).unwrap();
    let body: Value =
        serde_json::from_str(include_str!("fixtures/chesscom-public-game-fixture.json")).unwrap();
    let response = ok(json!({}));
    let cancel = AtomicBool::new(false);
    let first = chesscom::import_archive(
        &f.0,
        7,
        "erik",
        "Chess.com · erik",
        "2009/10",
        &body,
        &response,
        &cancel,
    )
    .unwrap();
    assert_eq!(first, (1, 0, 0, 0));
    let second = chesscom::import_archive(
        &f.0,
        7,
        "erik",
        "Chess.com · erik",
        "2009/10",
        &body,
        &response,
        &cancel,
    )
    .unwrap();
    assert_eq!(second, (0, 1, 0, 0));
    let s = stats(&f);
    assert_eq!(s["total"]["losses"], 1);
    assert_eq!(s["total"]["accuracy_sum"], 83.72);
    assert_eq!(s["groups"]["time_class"]["daily"]["games"], 1);
    let game = store::load_game(&f.0, s["games"][0]["id"].as_i64().unwrap()).unwrap();
    assert_eq!(game.headers["TimeControl"], "1/259200");
    assert_eq!(game.mainline().len(), 24);
    assert_eq!(
        chess::position_key(&game.nodes[*game.mainline().last().unwrap()].fen).unwrap(),
        chess::position_key(body["games"][0]["fen"].as_str().unwrap()).unwrap()
    );
}

#[test]
fn schema_eight_upgrade_preserves_existing_games_positions_and_search() {
    let f = Fixture::new();
    let pgn = f.0.with_extension("pgn");
    std::fs::write(
        &pgn,
        "[White \"Existing\"]\n[Black \"Game\"]\n[Result \"1-0\"]\n\n1. e4 e5 1-0",
    )
    .unwrap();
    store::import(
        &f.0,
        &pgn,
        "Existing database",
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    let db = store::open(&f.0).unwrap();
    db.execute_batch("DROP TABLE scout_reports; DROP TABLE chesscom_snapshots; DROP TABLE chesscom_archives; DROP TABLE chesscom_games; DROP TABLE chesscom_accounts; DROP TABLE game_analyses; DROP TABLE gym_attempts; DROP TABLE gym_cards; DROP TABLE gym_sources; PRAGMA user_version=8;").unwrap();
    let before: i64 = db
        .query_row("SELECT COUNT(*) FROM occurrences", [], |r| r.get(0))
        .unwrap();
    drop(db);
    store::initialize(&f.0).unwrap();
    let db = store::open(&f.0).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        store::CURRENT_SCHEMA_VERSION
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM occurrences", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        before
    );
    assert_eq!(
        store::collections(&f.0).unwrap(),
        vec![("Existing database".into(), 1)]
    );
    assert!(chesscom::accounts(&f.0).unwrap().is_empty());
    let search = store::search(
        &f.0,
        &store::Filters {
            collection: "Existing database".into(),
            fen: Some(chess::START_FEN.into()),
            ..Default::default()
        },
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert_eq!(search.total, 1);
}

#[test]
fn incremental_reopen_skips_completed_old_months_and_imports_new_months() {
    let f = Fixture::new();
    f.account();
    let urls = (1..=5)
        .map(|n| format!("https://api.chess.com/pub/player/tester/games/2024/{n:02}"))
        .collect::<Vec<_>>();
    let mut initial = Mock::new(vec![
        (
            "/games/archives",
            ok(json!({"archives":[urls[3],urls[0],urls[1],urls[2],urls[0]]})),
        ),
        ("/stats", ok(json!({}))),
        (
            "/games/2024/01",
            ok(json!({"games":[raw(1,"white","1-0")]})),
        ),
        (
            "/games/2024/02",
            ok(json!({"games":[raw(2,"black","0-1")]})),
        ),
        (
            "/games/2024/03",
            ok(json!({"games":[raw(3,"white","1-0")]})),
        ),
        (
            "/games/2024/04",
            ok(json!({"games":[raw(4,"black","0-1")]})),
        ),
    ]);
    let imported = chesscom::sync(
        &f.0,
        7,
        false,
        &mut initial,
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    assert_eq!(imported.imported, 4);
    assert_eq!(imported.months, 4);
    let mut reopened = Mock::new(vec![
        ("/games/archives", ok(json!({"archives":urls}))),
        ("/stats", ok(json!({}))),
        (
            "/games/2024/04",
            Response {
                status: 304,
                ..Default::default()
            },
        ),
        (
            "/games/2024/05",
            ok(json!({"games":[raw(5,"white","1-0")]})),
        ),
    ]);
    let updated = chesscom::sync(
        &f.0,
        7,
        false,
        &mut reopened,
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    assert_eq!(updated.imported, 1);
    assert_eq!(updated.months, 5);
    assert_eq!(updated.failed, 0);
    assert_eq!(reopened.seen.len(), 4);
    assert_eq!(reopened.seen[2].1.as_deref(), Some("v1"));
    assert_eq!(reopened.seen[3].1, None);
    assert_eq!(stats(&f)["total"]["games"], 5);
}
#[test]
fn rate_limit_deadline_is_shared_by_profiles_and_invalid_headers_get_a_default_wait() {
    let f = Fixture::new();
    f.account();
    let mut api = Mock::new(vec![(
        "",
        Response {
            status: 429,
            retry_after: Some("bad header".into()),
            ..Default::default()
        },
    )]);
    let before = chesscom::now();
    assert!(chesscom::connect(&f.0, "tester", &mut api, &AtomicBool::new(false)).is_err());
    let until = store::setting(&f.0, "chesscom_retry_until")
        .unwrap()
        .unwrap()
        .parse::<i64>()
        .unwrap();
    assert!(until >= before + 60);
    let mut blocked = Mock::new(vec![]);
    assert!(
        chesscom::connect(
            &f.0,
            "another-player",
            &mut blocked,
            &AtomicBool::new(false)
        )
        .unwrap_err()
        .contains("requested a wait")
    );
    assert!(blocked.seen.is_empty());
    assert_eq!(stats(&f)["total"]["games"], 0);
}

#[test]
fn multi_time_class_filters_statistics_insights_and_scouting() {
    let f = Fixture::new();
    f.account();
    let db = store::open(&f.0).unwrap();
    for (i, (tc, outcome, pgn)) in [
        ("rapid", "win", "[White \"tester\"]\n[Black \"Opp1\"]\n[Result \"1-0\"]\n\n1. e4 e5 2. Nf3 Nc6 1-0\n"),
        ("blitz", "loss", "[White \"tester\"]\n[Black \"Opp2\"]\n[Result \"0-1\"]\n\n1. e4 c5 2. Nf3 d6 0-1\n"),
        ("bullet", "win", "[White \"tester\"]\n[Black \"Opp3\"]\n[Result \"1-0\"]\n\n1. d4 d5 2. c4 e6 1-0\n"),
        ("daily", "draw", "[White \"tester\"]\n[Black \"Opp4\"]\n[Result \"1/2-1/2\"]\n\n1. c4 e5 2. Nc3 Nf6 1/2-1/2\n"),
    ]
    .into_iter()
    .enumerate()
    {
        let stats = store::import_filtered_reader(
            &f.0,
            std::io::Cursor::new(pgn.as_bytes()),
            "Chess.com · tester",
            None,
            &AtomicBool::new(false),
            |_| true,
            |_| {},
        )
        .unwrap();
        assert_eq!(stats.imported, 1);
        let gid: i64 = db
            .query_row("SELECT MAX(id) FROM games", [], |r| r.get(0))
            .unwrap();
        db.execute(
            "INSERT INTO chesscom_games(account,url,game_id,ended,time_class,rated,side,opponent,rating,opponent_rating,outcome,termination,opening,raw) VALUES(7,?1,?2,?3,?4,1,'white',?5,1500,1500,?6,'resigned','Italian Game','{}')",
            rusqlite::params![
                format!("https://chess.com/game/{i}"),
                gid,
                1_704_067_200 + i as i64 * 100,
                tc,
                format!("Opp{}", i + 1),
                outcome,
            ],
        )
        .unwrap();
    }
    drop(db);

    let filter = StatsFilter {
        account: 7,
        time_classes: vec!["rapid".into(), "daily".into()],
        ..Default::default()
    };
    let st = chesscom::statistics(&f.0, &filter).unwrap();
    assert_eq!(st["total"]["games"], 2);
    assert_eq!(st["total"]["wins"], 1);
    assert_eq!(st["total"]["draws"], 1);

    let ins = chess_core::insights::compute(&f.0, &filter, false).unwrap();
    assert_eq!(ins.matching, 2);

    let report = chess_core::scouting::create(&f.0, &filter).unwrap();
    assert_eq!(report["summary"]["games"], 2);
    let listed = chess_core::scouting::list(&f.0, 7, 0).unwrap();
    assert_eq!(
        listed["reports"][0]["time_classes"],
        json!(["rapid", "daily"])
    );
}
