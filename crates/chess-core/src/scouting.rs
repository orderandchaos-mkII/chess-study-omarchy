//! Saved, reproducible snapshots of the latest 40 matching imported games.
//! Metrics are explicit local measurements, not proprietary Aimchess scores.
use crate::{
    chess::Game,
    chesscom::{self, StatsFilter},
    personal_analysis::{self, AssessedMove, Evaluation},
    store,
};
use rusqlite::{OptionalExtension, params, params_from_iter};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub const METHOD: &str = "Version 1: latest 40 imported completed standard games matching the saved filters, ordered by end time then game ID. Results and game selection are frozen when the report is created. Engine analysis uses 100,000 nodes per position and full game history. All evaluations are from the scouted player's side. Opening quality is mean centipawn loss on that player's first 10 moves; short games contribute the moves available. Costly moves lose at least 200 cp or lose/allow a forced mate; this measures evaluation loss, not tactical motif recognition. An advantage/disadvantage means at least +150/−150 cp or a forced mate at any nonterminal mainline position before a move. Conversion is wins among games with an advantage; recovery is wins or draws among games with a disadvantage. A game can belong to both groups. An endgame has at most 13 points of non-pawn, non-king material across both sides (queen 9, rook 5, bishop/knight 3); its score is wins plus half draws among games reaching that phase before a move. Time pressure means a recorded clock at or below 10% of the initial time, after the player's move. Clock comparison uses both most recently recorded clocks after that move; missing intervening clocks are not carried forward. Only single-stage base+increment clocks qualify; daily games are excluded. Missing data is excluded with coverage shown. These are our definitions, with no Aimchess scores or peer benchmarks.";

pub fn create(path: &Path, filters: &StatsFilter) -> Result<Value> {
    if filters.from.zip(filters.to).is_some_and(|(a, b)| a >= b) {
        return Err("Choose an end date after the start date".into());
    }
    let mut db = store::pooled(path)?;
    let username: String = db
        .query_row(
            "SELECT username FROM chesscom_accounts WHERE id=?",
            [filters.account],
            |r| r.get(0),
        )
        .map_err(|_| "Select a linked player profile first")?;
    let mut clauses = vec!["c.account=?".to_string()];
    let mut args: Vec<rusqlite::types::Value> = vec![filters.account.into()];
    let time_classes = filters.effective_time_classes();
    if time_classes.len() == 1 {
        clauses.push("c.time_class=?".into());
        args.push(time_classes[0].clone().into());
    } else if time_classes.len() > 1 {
        let placeholders = vec!["?"; time_classes.len()].join(",");
        clauses.push(format!("c.time_class IN ({placeholders})"));
        for tc in time_classes {
            args.push(tc.into());
        }
    }
    if let Some(side) = filters.side.as_ref().filter(|v| !v.is_empty()) {
        clauses.push("c.side=?".into());
        args.push(side.clone().into());
    }
    for (op, value) in [(">=", filters.from), ("<", filters.to)] {
        if let Some(value) = value {
            clauses.push(format!("c.ended{op}?"));
            args.push(value.into());
        }
    }
    if let Some(rated) = filters.rated {
        clauses.push("c.rated=?".into());
        args.push((rated as i64).into());
    }
    // The date/speed indexes serve the ordering and LIMIT before reading any PGN.
    let sql = format!(
        "SELECT c.game_id,c.ended,c.side,c.opponent,c.outcome,c.opening,c.time_class,c.termination,c.rating,c.opponent_rating,c.accuracy FROM chesscom_games c WHERE {} ORDER BY c.ended DESC,c.game_id DESC LIMIT 40",
        clauses.join(" AND ")
    );
    let mut stmt = db.prepare(&sql).map_err(err)?;
    let mut games=stmt.query_map(params_from_iter(args),|r|Ok(json!({
        "id":r.get::<_,i64>(0)?,"ended":r.get::<_,i64>(1)?,"side":r.get::<_,String>(2)?,
        "opponent":r.get::<_,String>(3)?,"outcome":r.get::<_,String>(4)?,"opening":r.get::<_,String>(5)?,
        "time_class":r.get::<_,String>(6)?,"termination":r.get::<_,String>(7)?,
        "rating":r.get::<_,Option<i64>>(8)?,"opponent_rating":r.get::<_,Option<i64>>(9)?,"accuracy":r.get::<_,Option<f64>>(10)?,"analysis":null
    }))).map_err(err)?.collect::<std::result::Result<Vec<_>,_>>().map_err(err)?;
    if games.is_empty() {
        return Err("No matching games to scout. Sync this profile or widen the filters.".into());
    }
    drop(stmt);
    for row in &mut games {
        let game = store::load_game_conn(&db, row["id"].as_i64().unwrap())?;
        row["plies"] = json!(game.mainline().len().saturating_sub(1));
        row["clocks"] = clock_metrics(
            &game,
            row["side"].as_str().unwrap(),
            row["time_class"].as_str().unwrap(),
        );
    }
    let created = chesscom::now();
    let mut report = json!({"version":1,"account":filters.account,"username":username,"created":created,"updated":created,
        "filters":filters,"games":games,"status":"ready","error":null,"method":METHOD,"detail_method":crate::analytics::METHOD});
    report["summary"] = summarize(&report["games"]);
    let tx = store::write_transaction(&mut db)?;
    tx.execute(
        "INSERT INTO scout_reports(account,created,data) VALUES(?,?,?)",
        params![filters.account, created, report.to_string()],
    )
    .map_err(err)?;
    let id = tx.last_insert_rowid();
    report["id"] = json!(id);
    tx.execute(
        "UPDATE scout_reports SET data=? WHERE id=?",
        params![report.to_string(), id],
    )
    .map_err(err)?;
    tx.commit().map_err(err)?;
    Ok(report)
}

pub fn load(path: &Path, id: i64) -> Result<Value> {
    let db = store::pooled(path)?;
    let data: String = db
        .query_row("SELECT data FROM scout_reports WHERE id=?", [id], |r| {
            r.get(0)
        })
        .map_err(|_| "Scouting report not found")?;
    let mut report: Value = serde_json::from_str(&data).map_err(err)?;
    // Older report snapshots can recover this new measure only from matching engine findings.
    if let Some(games) = report["games"].as_array_mut() {
        for row in games {
            if row["analysis"].is_null() || row["analysis"].get("opening_exit").is_some() {
                continue;
            }
            let summary: Option<String> = db
                .query_row(
                    "SELECT summary FROM game_analyses WHERE game_id=? AND engine=? AND nodes=?",
                    params![
                        row["id"].as_i64(),
                        row["analysis"]["engine_sha256"].as_str(),
                        row["analysis"]["nodes"].as_i64()
                    ],
                    |r| r.get(0),
                )
                .optional()
                .map_err(err)?;
            if let Some(summary) = summary {
                let summary: Value = serde_json::from_str(&summary).map_err(err)?;
                row["analysis"]["opening_exit"] = crate::game_phase::for_side(
                    &summary["opening_exit"],
                    row["side"].as_str().unwrap_or(""),
                );
            }
        }
    }
    report["id"] = json!(id);
    Ok(report)
}
pub fn list(path: &Path, account: i64, offset: u64) -> Result<Value> {
    let db = store::open(path)?;
    let total: u64 = db
        .query_row(
            "SELECT COUNT(*) FROM scout_reports WHERE account=?",
            [account],
            |r| r.get(0),
        )
        .map_err(err)?;
    let offset = (offset / 25 * 25).min(total.saturating_sub(1) / 25 * 25);
    // Use the account/date index; read only this page's summaries, never all report bodies.
    let mut stmt=db.prepare("SELECT id,created,json_extract(data,'$.username'),json_extract(data,'$.summary.games'),json_extract(data,'$.summary.analyzed'),json_extract(data,'$.status'),json_extract(data,'$.filters.time_class'),json_extract(data,'$.filters.time_classes'),json_extract(data,'$.filters.side'),json_extract(data,'$.summary.wins'),json_extract(data,'$.summary.draws'),json_extract(data,'$.summary.losses') FROM scout_reports WHERE account=? ORDER BY created DESC,id DESC LIMIT 25 OFFSET ?").map_err(err)?;
    let rows = stmt
        .query_map(params![account, offset], |r| {
            let time_classes: Vec<String> = r
                .get::<_, Option<String>>(7)?
                .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
                .unwrap_or_default();
            Ok(json!({
                "id":r.get::<_,i64>(0)?,
                "created":r.get::<_,i64>(1)?,
                "username":r.get::<_,String>(2)?,
                "games":r.get::<_,i64>(3)?,
                "analyzed":r.get::<_,i64>(4)?,
                "status":r.get::<_,String>(5)?,
                "time_class":r.get::<_,Option<String>>(6)?,
                "time_classes":time_classes,
                "side":r.get::<_,Option<String>>(8)?,
                "wins":r.get::<_,i64>(9)?,
                "draws":r.get::<_,i64>(10)?,
                "losses":r.get::<_,i64>(11)?
            }))
        })
        .map_err(err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(err)?;
    Ok(json!({"reports":rows,"total":total,"offset":offset,"limit":25}))
}
fn save(path: &Path, report: &Value) -> Result<()> {
    store::open(path)?
        .execute(
            "UPDATE scout_reports SET data=? WHERE id=?",
            params![
                report.to_string(),
                report["id"].as_i64().ok_or("Missing report ID")?
            ],
        )
        .map_err(err)?;
    Ok(())
}
pub fn analyze(
    path: &Path,
    id: i64,
    engine: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize, usize, usize),
) -> Result<Value> {
    let mut session = None;
    analyze_with(path, id, cancel, |game_id, done, total| {
        personal_analysis::analyze_game_with_session(
            path,
            game_id,
            engine,
            &mut session,
            cancel,
            |position, positions| progress(done, total, position, positions),
        )
    })
}
fn analyze_with(
    path: &Path,
    id: i64,
    cancel: &AtomicBool,
    mut evaluate: impl FnMut(i64, usize, usize) -> Result<Value>,
) -> Result<Value> {
    let mut report = load(path, id)?;
    report["detail_method"] = json!(crate::analytics::METHOD);
    let total = report["games"].as_array().ok_or("Invalid report")?.len();
    // Save after each game. Completed report measurements remain stable if the engine changes.
    for i in 0..total {
        if !report["games"][i]["analysis"].is_null()
            && report["games"][i]["analysis"]["detail"]["version"] == crate::analytics::VERSION
        {
            continue;
        }
        let outcome: Result<()> = (|| {
            if cancel.load(Ordering::Relaxed) {
                return Err(
                    "Analysis stopped. Resume this report to continue with the remaining games."
                        .into(),
                );
            }
            let game_id = report["games"][i]["id"].as_i64().ok_or("Invalid game ID")?;
            let game = store::load_game(path, game_id)?;
            let analysis = evaluate(game_id, i, total)?;
            if cancel.load(Ordering::Relaxed) {
                return Err(
                    "Analysis stopped. Completed games remain saved; resume to continue.".into(),
                );
            }
            let moves: Vec<AssessedMove> =
                serde_json::from_value(analysis["moves"].clone()).map_err(err)?;
            let mut metrics = game_metrics(
                &game,
                &moves,
                report["games"][i]["side"]
                    .as_str()
                    .ok_or("Missing player side")?,
            )?;
            let side = report["games"][i]["side"].as_str().unwrap();
            metrics["detail"] =
                if analysis["analytics"][side]["version"] == crate::analytics::VERSION {
                    analysis["analytics"][side].clone()
                } else {
                    crate::analytics::game_detail(&game, &analysis, side)?
                };
            metrics["engine_sha256"] = analysis["engine_sha256"].clone();
            metrics["nodes"] = analysis["nodes"].clone();
            report["games"][i]["analysis"] = metrics;
            Ok(())
        })();
        report["summary"] = summarize(&report["games"]);
        report["updated"] = json!(chesscom::now());
        match outcome {
            Ok(()) => {
                report["status"] = json!("partial");
                report["error"] = Value::Null;
                save(path, &report)?;
            }
            Err(message) => {
                report["status"] = json!("paused");
                report["error"] = json!(message);
                save(path, &report)?;
                return Ok(report);
            }
        }
    }
    report["status"] = json!("complete");
    report["error"] = Value::Null;
    save(path, &report)?;
    Ok(report)
}

fn base_time(control: &str) -> Option<f64> {
    let parts = control.split('+').collect::<Vec<_>>();
    if parts.len() > 2
        || parts
            .iter()
            .any(|s| s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let base = parts[0].parse::<f64>().ok()?;
    (base.is_finite() && base > 0.0).then_some(base)
}
fn clock_metrics(game: &Game, side: &str, speed: &str) -> Value {
    let base = game
        .headers
        .get("TimeControl")
        .and_then(|v| base_time(v))
        .filter(|_| speed != "daily");
    let (mut eligible, mut recorded, mut pressure, mut compared, mut behind) = (0, 0, 0, 0, 0);
    let mut last: [Option<f64>; 2] = [None, None];
    for pair in game.mainline().windows(2) {
        let white = game.nodes[pair[0]].fen.split_whitespace().nth(1) == Some("w");
        let index = if white { 0 } else { 1 };
        last[index] = crate::analytics::parse_clock(&game.nodes[pair[1]].comment);
        if white != (side == "white") || base.is_none() {
            continue;
        }
        eligible += 1;
        if let Some(remaining) = last[index] {
            recorded += 1;
            if remaining <= base.unwrap() * 0.1 {
                pressure += 1;
            }
            if let Some(other) = last[1 - index] {
                compared += 1;
                if remaining < other {
                    behind += 1;
                }
            }
        }
    }
    json!({"eligible":eligible,"recorded":recorded,"pressure":pressure,"compared":compared,"behind":behind})
}
fn endgame(fen: &str) -> bool {
    fen.split_whitespace()
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            'q' => 9,
            'r' => 5,
            'b' | 'n' => 3,
            _ => 0,
        })
        .sum::<u32>()
        <= 13
}
fn advantage(e: &Evaluation, side: &str) -> Option<i32> {
    let sign = if side == "white" { 1 } else { -1 };
    e.cp_white.map(|cp| cp * sign).or_else(|| {
        e.mate_white
            .map(|m| if m.signum() == sign { 10_000 } else { -10_000 })
    })
}
fn game_metrics(game: &Game, moves: &[AssessedMove], side: &str) -> Result<Value> {
    let expected = game
        .mainline()
        .windows(2)
        .map(|p| (p[0], p[1]))
        .collect::<Vec<_>>();
    if expected.len() != moves.len()
        || expected
            .iter()
            .zip(moves)
            .any(|((a, b), m)| *a != m.node || *b != m.child)
    {
        return Err("Saved analysis does not match the game's main line".into());
    }
    let (
        mut compared,
        mut loss,
        mut costly,
        mut mate_errors,
        mut opening_compared,
        mut opening_loss,
    ) = (0, 0i64, 0, 0, 0, 0i64);
    let (mut ahead, mut worse, mut ending) = (false, false, false);
    let mut own = 0;
    let mut moments = vec![];
    for movement in moves {
        let position = &game.nodes[movement.node];
        ending |= endgame(&position.fen);
        if let Some(cp) = advantage(&movement.before, side) {
            ahead |= cp >= 150;
            worse |= cp <= -150;
        }
        if movement.side != side {
            continue;
        }
        own += 1;
        if let Some(cp) = movement.loss_cp {
            compared += 1;
            loss += cp as i64;
            if own <= 10 {
                opening_compared += 1;
                opening_loss += cp as i64;
            }
        }
        let mate = movement.label == "Lost forced mate" || movement.label == "Allowed forced mate";
        if mate {
            mate_errors += 1;
        }
        if mate || movement.loss_cp.is_some_and(|cp| cp >= 200) {
            costly += 1;
            moments.push(json!({"node":movement.node,"played":movement.played,"best":movement.best,"loss_cp":movement.loss_cp,"label":movement.label,"rank":if mate {10000}else{movement.loss_cp.unwrap_or(0)}}));
        }
    }
    moments.sort_by_key(|m| -m["rank"].as_i64().unwrap_or(0));
    moments.truncate(3);
    Ok(
        json!({"moves":own,"compared":compared,"cp_loss":loss,"costly":costly,"mate_errors":mate_errors,
        "opening_exit":crate::game_phase::for_side(&crate::game_phase::opening_evaluation(game,moves),side),"opening_compared":opening_compared,"opening_loss":opening_loss,"ahead":ahead,"worse":worse,"endgame":ending,"moments":moments}),
    )
}
fn n(v: &Value, key: &str) -> i64 {
    v[key].as_i64().unwrap_or(0)
}
fn summarize(games: &Value) -> Value {
    let rows = games.as_array().expect("Report games are an array");
    let mut s = json!({"games":rows.len(),"wins":0,"draws":0,"losses":0,"analyzed":0,"moves":0,"compared":0,"cp_loss":0,"costly":0,"mate_errors":0,"opening_compared":0,"opening_loss":0,"advantages":0,"converted":0,"disadvantages":0,"recovered":0,"endgames":0,"endgame_wins":0,"endgame_draws":0,"clock_eligible":0,"clock_recorded":0,"clock_pressure":0,"clock_compared":0,"clock_behind":0,"timeouts":0});
    let mut openings: BTreeMap<(String, String), Value> = BTreeMap::new();
    let mut months: BTreeMap<String, Value> = BTreeMap::new();
    let mut moments = vec![];
    let mut add = |key: &str, amount: i64| {
        s[key] = json!(n(&s, key) + amount);
    };
    for row in rows {
        let win = row["outcome"] == "win";
        let draw = row["outcome"] == "draw";
        if let Some(time) = row["ended"]
            .as_i64()
            .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        {
            let key = format!(
                "{} · {}",
                time.format("%Y-%m"),
                row["time_class"].as_str().unwrap_or("unknown")
            );
            let group = months
                .entry(key)
                .or_insert_with(|| json!({"games":0,"accuracy_games":0,"accuracy_sum":0.0}));
            group["games"] = json!(n(group, "games") + 1);
            if let Some(accuracy) = row["accuracy"].as_f64() {
                group["accuracy_games"] = json!(n(group, "accuracy_games") + 1);
                group["accuracy_sum"] =
                    json!(group["accuracy_sum"].as_f64().unwrap_or(0.0) + accuracy);
            }
        }
        add(
            if win {
                "wins"
            } else if draw {
                "draws"
            } else {
                "losses"
            },
            1,
        );
        if row["termination"] == "timeout" {
            add("timeouts", 1);
        }
        let key = (
            row["side"].as_str().unwrap_or("").into(),
            row["opening"].as_str().unwrap_or("").into(),
        );
        let group=openings.entry(key.clone()).or_insert_with(||json!({"side":key.0,"name":key.1,"games":0,"wins":0,"draws":0,"losses":0,"accuracy_sum":0.0,"accuracy_games":0}));
        for field in [
            "games",
            if win {
                "wins"
            } else if draw {
                "draws"
            } else {
                "losses"
            },
        ] {
            group[field] = json!(n(group, field) + 1);
        }
        if let Some(accuracy) = row["accuracy"].as_f64() {
            group["accuracy_sum"] = json!(group["accuracy_sum"].as_f64().unwrap_or(0.0) + accuracy);
            group["accuracy_games"] = json!(n(group, "accuracy_games") + 1);
        }
        for field in ["eligible", "recorded", "pressure", "compared", "behind"] {
            add(&format!("clock_{field}"), n(&row["clocks"], field));
        }
        let a = &row["analysis"];
        if a.is_null() {
            continue;
        }
        add("analyzed", 1);
        for field in [
            "moves",
            "compared",
            "cp_loss",
            "costly",
            "mate_errors",
            "opening_compared",
            "opening_loss",
        ] {
            add(field, n(a, field));
        }
        if a["ahead"] == true {
            add("advantages", 1);
            if win {
                add("converted", 1);
            }
        }
        if a["worse"] == true {
            add("disadvantages", 1);
            if win || draw {
                add("recovered", 1);
            }
        }
        if a["endgame"] == true {
            add("endgames", 1);
            if win {
                add("endgame_wins", 1);
            }
            if draw {
                add("endgame_draws", 1);
            }
        }
        if let Some(list) = a["moments"].as_array() {
            for m in list {
                let mut m = m.clone();
                m["game"] = row["id"].clone();
                m["opponent"] = row["opponent"].clone();
                m["side"] = row["side"].clone();
                moments.push(m);
            }
        }
    }
    let mut openings = openings.into_values().collect::<Vec<_>>();
    openings.sort_by_key(|g| -n(g, "games"));
    moments.sort_by_key(|m| -n(m, "rank"));
    moments.truncate(12);
    s["openings"] = json!(openings);
    s["months"] = json!(months);
    s["moments"] = json!(moments);
    s["detail"] = crate::analytics::report(games);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chess;
    #[test]
    fn history_is_paged_by_player_newest_first_with_stable_ties() {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/test-data/scout-pages-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("study.sqlite");
        store::initialize(&path).unwrap();
        let db = store::open(&path).unwrap();
        db.execute_batch("INSERT INTO chesscom_accounts(id,username,collection,profile) VALUES(7,'Alice','Alice','{}'),(8,'Bob','Bob','{}');").unwrap();
        for id in 1..=58 {
            let data = json!({"username":"Alice","summary":{"games":40,"analyzed":9,"wins":19,"draws":2,"losses":19},"filters":{"side":"black","time_class":"rapid"},"status":"partial"});
            db.execute(
                "INSERT INTO scout_reports(id,account,created,data) VALUES(?,?,?,?)",
                params![id, if id == 58 { 8 } else { 7 }, id / 3, data.to_string()],
            )
            .unwrap();
        }
        drop(db);
        let first = list(&path, 7, 0).unwrap();
        let second = list(&path, 7, 25).unwrap();
        let last = list(&path, 7, 50).unwrap();
        assert_eq!(first["total"], 57);
        assert_eq!(first["reports"].as_array().unwrap().len(), 25);
        assert_eq!(first["reports"][0]["id"], 57);
        assert_eq!(first["reports"][24]["id"], 33);
        assert_eq!(second["reports"][0]["id"], 32);
        assert_eq!(second["reports"][24]["id"], 8);
        assert_eq!(last["reports"].as_array().unwrap().len(), 7);
        assert_eq!(last["reports"][6]["id"], 1);
        assert_eq!(first["reports"][0]["side"], "black");
        assert_eq!(first["reports"][0]["analyzed"], 9);
        assert_eq!(first["reports"][0]["wins"], 19);
        assert_eq!(list(&path, 7, u64::MAX).unwrap(), last);
        assert_eq!(list(&path, 8, 0).unwrap()["total"], 1);
        assert_eq!(list(&path, 9, 25).unwrap()["reports"], json!([]));
        store::initialize(&path).unwrap();
        assert_eq!(list(&path, 7, 0).unwrap(), first);
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn opening_accuracy_uses_recorded_games_and_preserves_missing_old_values() {
        let s = summarize(&json!([
            {"side":"white","opening":"Ruy Lopez","outcome":"win","accuracy":90.0},
            {"side":"white","opening":"Ruy Lopez","outcome":"draw"},
            {"side":"white","opening":"Ruy Lopez","outcome":"loss","accuracy":70.0},
            {"side":"black","opening":"Ruy Lopez","outcome":"win","accuracy":0.0}
        ]));
        let rows = s["openings"].as_array().unwrap();
        let white = rows.iter().find(|r| r["side"] == "white").unwrap();
        let black = rows.iter().find(|r| r["side"] == "black").unwrap();
        assert_eq!(white["games"], 3);
        assert_eq!(white["accuracy_games"], 2);
        assert_eq!(white["accuracy_sum"], 160.0);
        assert_eq!(black["games"], 1);
        assert_eq!(black["accuracy_games"], 1);
        assert_eq!(black["accuracy_sum"], 0.0);
    }
    #[test]
    fn interrupted_reports_keep_completed_games_and_resume_without_reanalysis() {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/test-data/scout-resume-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("study.sqlite");
        store::initialize(&path).unwrap();
        let pgn = directory.join("games.pgn");
        std::fs::write(&pgn,(1..=3).map(|n|format!("[Event \"Game {n}\"]\n[White \"Tester\"]\n[Black \"Other\"]\n[Result \"1-0\"]\n\n1. e4 e5 1-0\n\n")).collect::<String>()).unwrap();
        store::import(&path, &pgn, "Personal", &AtomicBool::new(false), |_| {}).unwrap();
        let db = store::open(&path).unwrap();
        db.execute_batch("INSERT INTO chesscom_accounts(id,username,collection,profile) VALUES(7,'tester','Personal','{}'); INSERT INTO chesscom_games(account,url,game_id,ended,time_class,rated,side,opponent,outcome,termination,opening,raw) SELECT 7,CAST(id AS TEXT),id,id,'rapid',1,'white','Other','win','win','King pawn','{}' FROM games;").unwrap();
        drop(db);
        store::open(&path)
            .unwrap()
            .execute(
                "UPDATE chesscom_games SET accuracy=84.5 WHERE account=7",
                [],
            )
            .unwrap();
        let report = create(
            &path,
            &StatsFilter {
                account: 7,
                ..Default::default()
            },
        )
        .unwrap();
        let id = report["id"].as_i64().unwrap();
        assert_eq!(report["games"][0]["accuracy"], 84.5);
        assert_eq!(report["summary"]["openings"][0]["accuracy_games"], 3);
        let cancel = AtomicBool::new(false);
        let mut calls = vec![];
        let evaluate = |game_id| {
            let game = store::load_game(&path, game_id).unwrap();
            let ev = Evaluation {
                cp_white: Some(10),
                mate_white: None,
                best: "e2e4".into(),
                depth: 14,
            };
            let moves = game
                .mainline()
                .windows(2)
                .map(|p| {
                    personal_analysis::assess(
                        p[0],
                        p[1],
                        if p[0] % 2 == 0 { "white" } else { "black" },
                        &game.nodes[p[1]].uci,
                        &game.nodes[p[1]].san,
                        "e4",
                        ev.clone(),
                        ev.clone(),
                    )
                })
                .collect::<Vec<_>>();
            json!({"moves":moves,"engine_sha256":"fixture","nodes":100000})
        };
        let paused = analyze_with(&path, id, &cancel, |game_id, _, _| {
            calls.push(game_id);
            if calls.len() == 2 {
                cancel.store(true, Ordering::Relaxed);
                return Err("Stopped".into());
            }
            Ok(evaluate(game_id))
        })
        .unwrap();
        assert_eq!(paused["status"], "paused");
        assert_eq!(paused["summary"]["analyzed"], 1);
        assert_eq!(paused["summary"]["detail"]["games"], 1);
        store::initialize(&path).unwrap();
        assert_eq!(load(&path, id).unwrap(), paused);
        let completed = calls[0];
        calls.clear();
        cancel.store(false, Ordering::Relaxed);
        let resumed = analyze_with(&path, id, &cancel, |game_id, _, _| {
            calls.push(game_id);
            Ok(evaluate(game_id))
        })
        .unwrap();
        assert_eq!(resumed["status"], "complete");
        assert_eq!(resumed["summary"]["analyzed"], 3);
        assert_eq!(calls.len(), 2);
        assert!(!calls.contains(&completed));
        assert_eq!(
            analyze_with(&path, id, &cancel, |_, _, _| panic!(
                "Saved report should be stable"
            ))
            .unwrap(),
            resumed
        );
        let mut legacy = resumed.clone();
        for row in legacy["games"].as_array_mut().unwrap() {
            row["analysis"].as_object_mut().unwrap().remove("detail");
        }
        save(&path, &legacy).unwrap();
        calls.clear();
        let upgraded = analyze_with(&path, id, &cancel, |game_id, _, _| {
            calls.push(game_id);
            Ok(evaluate(game_id))
        })
        .unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(upgraded["summary"]["detail"]["games"], 3);
        assert_eq!(
            upgraded["summary"]["detail"]["months"]["1970-01 · rapid"]["games"],
            3
        );
        assert_eq!(
            upgraded["summary"]["months"]["1970-01 · rapid"]["accuracy_games"],
            3
        );
        assert_eq!(
            analyze_with(&path, id, &cancel, |_, _, _| panic!(
                "Detailed report should be stable"
            ))
            .unwrap(),
            upgraded
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn clocks_validate_missing_and_malformed_annotations() {
        assert_eq!(
            crate::analytics::parse_clock("note [%clk 0:01:02.5] text"),
            Some(62.5)
        );
        for c in ["", "[%clk NaN:00:00]", "[%clk 0:99:00]", "[%clk 0:00:-1]"] {
            assert_eq!(crate::analytics::parse_clock(c), None);
        }
        assert_eq!(base_time("300+2"), Some(300.0));
        for c in ["1/86400", "40/7200:3600", "300+-1", "0", "?"] {
            assert_eq!(base_time(c), None);
        }
        let game=chess::parse_games(&b"[TimeControl \"100\"]\n\n1. e4 {[%clk 0:00:05]} e5 {[%clk 0:01:00]} 2. Nf3 {[%clk 0:00:04]} Nc6 3. Bb5 {[%clk 0:00:03]} *"[..]).unwrap().remove(0);
        let c = clock_metrics(&game, "white", "rapid");
        assert_eq!(c["recorded"], 3);
        assert_eq!(c["pressure"], 3);
        assert_eq!(c["compared"], 1);
        assert_eq!(c["behind"], 1);
        assert_eq!(clock_metrics(&game, "white", "daily")["eligible"], 0);
    }
    #[test]
    fn metrics_are_from_selected_side_with_correct_denominators() {
        let game = chess::parse_games(&b"1. e4 e5 2. Nf3 *"[..])
            .unwrap()
            .remove(0);
        let cp = |cp| Evaluation {
            cp_white: Some(cp),
            mate_white: None,
            best: "".into(),
            depth: 12,
        };
        let mut moves = vec![];
        for (i, (side, a, b)) in [
            ("white", 200, -200),
            ("black", -200, 100),
            ("white", 100, 90),
        ]
        .into_iter()
        .enumerate()
        {
            moves.push(personal_analysis::assess(
                i,
                i + 1,
                side,
                "a2a3",
                "a3",
                "e4",
                cp(a),
                cp(b),
            ));
        }
        let a = game_metrics(&game, &moves, "black").unwrap();
        assert_eq!(a["moves"], 1);
        assert_eq!(a["cp_loss"], 300);
        assert_eq!(a["ahead"], true);
        assert_eq!(a["worse"], true);
        assert_eq!(a["endgame"], false);
        let s = summarize(
            &json!([{"id":1,"side":"black","opening":"King pawn","outcome":"draw","analysis":a,"clocks":{}},{"id":2,"side":"white","opening":"King pawn","outcome":"win","analysis":null,"clocks":{}}]),
        );
        assert_eq!(s["games"], 2);
        assert_eq!(s["analyzed"], 1);
        assert_eq!(s["advantages"], 1);
        assert_eq!(s["converted"], 0);
        assert_eq!(s["recovered"], 1);
        assert_eq!(s["openings"].as_array().unwrap().len(), 2);
        assert_eq!(s["moments"][0]["game"], 1);
        assert_eq!(s["moments"][0]["node"], 1);
        assert!(endgame("8/8/8/4k3/8/8/4K3/R7 w - - 0 1"));
        assert!(!endgame(chess::START_FEN));
        moves.pop();
        assert!(game_metrics(&game, &moves, "white").is_err());
    }
}
