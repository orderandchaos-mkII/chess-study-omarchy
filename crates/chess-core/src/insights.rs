//! Evidence-backed repertoire strength and recurring mistake patterns computed
//! from saved personal engine reviews (`game_analyses`).
//!
//! Reads never start an engine. Call `unreviewed_ids` to obtain up to `MAX_BATCH`
//! (40) unreviewed matching games in the latest `WINDOW` (200) for explicit
//! batch analysis via `personal_analysis::analyze_game_with_session`.

use crate::{
    chess::{self, Game},
    chesscom::StatsFilter,
    game_phase, openings,
    personal_analysis::AssessedMove,
    store,
};
use chrono::DateTime;
use rusqlite::{OptionalExtension, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub const WINDOW: usize = 200;
pub const MAX_BATCH: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountSummary {
    pub id: i64,
    pub username: String,
    pub collection: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Insights {
    pub account: AccountSummary,
    pub matching: i64,
    pub sampled: usize,
    pub reviewed: usize,
    pub missing: usize,
    pub excluded: usize,
    pub openings: Vec<Opening>,
    pub patterns: Vec<Pattern>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Opening {
    pub name: String,
    pub side: String,
    pub speed: String,
    pub reviewed: usize,
    pub eligible: usize,
    pub equal: usize,
    pub ahead: usize,
    pub worse: usize,
    pub examples: Vec<Example>,
}

impl Opening {
    pub fn rate(&self) -> String {
        if self.eligible == 0 {
            "—".into()
        } else {
            format!(
                "{:.0}%",
                100.0 * (self.equal + self.ahead) as f64 / self.eligible as f64
            )
        }
    }

    /// 95% Wilson lower bound of equal-or-better middlegame exits. Prevents a
    /// single lucky game from outranking a well-supported opening.
    pub fn confidence(&self) -> f64 {
        if self.eligible == 0 {
            return 0.0;
        }
        let n = self.eligible as f64;
        let ok = self.equal.saturating_add(self.ahead).min(self.eligible);
        let p = ok as f64 / n;
        let z = 1.96_f64;
        let disc = (p * (1.0 - p) / n + z * z / (4.0 * n * n)).max(0.0);
        ((p + z * z / (2.0 * n) - z * disc.sqrt()) / (1.0 + z * z / n)).clamp(0.0, 1.0)
    }

    pub fn verdict(&self) -> &'static str {
        if self.name == "Unclassified opening" {
            "Opening not classified"
        } else if self.eligible < 5 {
            "More games needed"
        } else if self.eligible >= 10 && self.confidence() >= 0.5 {
            "Consistent strength"
        } else if (self.equal + self.ahead) * 10 >= self.eligible * 7 {
            "Promising opening"
        } else {
            "Worth reviewing"
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Example {
    pub game: i64,
    pub ply: usize,
    pub before: bool,
    pub title: String,
    pub date: String,
    pub outcome: String,
    pub position: String,
    pub evaluation: String,
    pub played: String,
    pub best: String,
    pub continuation: String,
    pub loss: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pattern {
    pub title: String,
    pub advice: String,
    pub games: BTreeSet<i64>,
    pub examples: Vec<Example>,
}

struct Sample {
    id: i64,
    name: String,
    side: String,
    speed: String,
    title: String,
    ended: i64,
    outcome: String,
    game: Option<Game>,
    data: Option<String>,
}

fn filter_sql(f: &StatsFilter) -> Result<(String, Vec<SqlValue>), String> {
    if f.from.zip(f.to).is_some_and(|(a, b)| a >= b) {
        return Err("Choose an end date after the start date".into());
    }
    let mut clauses = vec![
        "c.account=?".to_string(),
        "c.side IN ('white','black')".to_string(),
        "g.plies>0".to_string(),
    ];
    let mut args: Vec<SqlValue> = vec![f.account.into()];
    let time_classes = f.effective_time_classes();
    if time_classes.len() == 1 {
        clauses.push("c.time_class=?".into());
        args.push(time_classes[0].clone().into());
    } else if time_classes.len() > 1 {
        let placeholders = vec!["?"; time_classes.len()].join(",");
        clauses.push(format!("c.time_class IN ({placeholders})"));
        for speed in time_classes {
            args.push(speed.into());
        }
    }
    if let Some(side) = f.side.as_ref().filter(|s| !s.is_empty()) {
        clauses.push("c.side=?".into());
        args.push(side.clone().into());
    }
    if let Some(from) = f.from {
        clauses.push("c.ended>=?".into());
        args.push(from.into());
    }
    if let Some(to) = f.to {
        clauses.push("c.ended<?".into());
        args.push(to.into());
    }
    if let Some(rated) = f.rated {
        clauses.push("c.rated=?".into());
        args.push(i64::from(rated).into());
    }
    Ok((clauses.join(" AND "), args))
}

fn load_account(db: &rusqlite::Connection, id: i64) -> Result<AccountSummary, String> {
    db.query_row(
        "SELECT id,username,collection FROM chesscom_accounts WHERE id=?1",
        [id],
        |r| {
            Ok(AccountSummary {
                id: r.get(0)?,
                username: r.get(1)?,
                collection: r.get(2)?,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Chess.com account not found".into())
}

fn format_date(ended: i64) -> String {
    if ended <= 0 {
        return "Undated".into();
    }
    DateTime::from_timestamp(ended, 0)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "Undated".into())
}

fn display_opening(raw_opening: &str, eco: &str, by_line: bool) -> String {
    let trimmed = raw_opening.trim();
    if by_line {
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unclassified") {
            trimmed.into()
        } else if !eco.trim().is_empty() {
            eco.trim().into()
        } else {
            "Unclassified opening".into()
        }
    } else if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unclassified") {
        openings::family(trimmed)
    } else if !eco.trim().is_empty() {
        eco.trim().into()
    } else {
        "Unclassified opening".into()
    }
}

fn review_matches_game(game: &Game, review: &Json) -> Option<Vec<AssessedMove>> {
    let moves = serde_json::from_value::<Vec<AssessedMove>>(review["moves"].clone()).ok()?;
    let line = game.mainline();
    if line.len() != moves.len() + 1 {
        return None;
    }
    if line
        .windows(2)
        .zip(&moves)
        .any(|(p, m)| p[0] != m.node || p[1] != m.child || game.nodes[p[1]].san != m.played)
    {
        return None;
    }
    Some(moves)
}

/// Computes Repertoire Insights across the latest `WINDOW` (200) matching games
/// for the selected Chess.com account without starting an engine.
pub fn compute(path: &Path, filters: &StatsFilter, by_line: bool) -> Result<Insights, String> {
    let db = store::pooled(path)?;
    let account = load_account(&db, filters.account)?;
    let (condition, args) = filter_sql(filters)?;
    let matching: i64 = db
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM chesscom_games c JOIN games g ON g.id=c.game_id WHERE {condition}"
            ),
            params_from_iter(args.iter()),
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let mut stmt = db
        .prepare(&format!(
            "SELECT c.game_id,c.opening,g.eco,c.side,c.time_class,g.white,g.black,c.ended,c.outcome,CASE WHEN a.data IS NOT NULL THEN g.pgn ELSE '' END,a.data
             FROM chesscom_games c
             JOIN games g ON g.id=c.game_id
             LEFT JOIN game_analyses a ON a.game_id=c.game_id
             WHERE {condition}
             ORDER BY c.ended DESC, c.game_id DESC
             LIMIT {WINDOW}"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params_from_iter(args.iter()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, Option<String>>(10)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let samples = rows
        .into_iter()
        .map(
            |(id, opening, eco, side, speed, white, black, ended, outcome, pgn, data)| {
                let parsed_game = data.as_ref().and_then(|_| {
                    chess::parse_games(pgn.as_bytes())
                        .ok()
                        .and_then(|mut list| list.drain(..).next())
                });
                Sample {
                    id,
                    name: display_opening(&opening, &eco, by_line),
                    side,
                    speed,
                    title: format!("{white} – {black}"),
                    ended,
                    outcome,
                    game: parsed_game,
                    data,
                }
            },
        )
        .collect();
    Ok(aggregate(account, matching, samples))
}

/// Returns up to `limit.clamp(1, MAX_BATCH)` game IDs from the latest `WINDOW`
/// matching games that do not yet have a valid matching review in `game_analyses`.
pub fn unreviewed_ids(
    path: &Path,
    filters: &StatsFilter,
    limit: usize,
) -> Result<Vec<i64>, String> {
    let cap = limit.clamp(1, MAX_BATCH);
    let db = store::pooled(path)?;
    load_account(&db, filters.account)?;
    let (condition, args) = filter_sql(filters)?;
    let mut stmt = db
        .prepare(&format!(
            "SELECT c.game_id,CASE WHEN a.data IS NOT NULL THEN g.pgn ELSE '' END,a.data
             FROM chesscom_games c
             JOIN games g ON g.id=c.game_id
             LEFT JOIN game_analyses a ON a.game_id=c.game_id
             WHERE {condition}
             ORDER BY c.ended DESC, c.game_id DESC
             LIMIT {WINDOW}"
        ))
        .map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map(params_from_iter(args.iter()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().transpose().map_err(|e| e.to_string())? {
        let (id, pgn, data) = row;
        let has_valid = data.as_deref().is_some_and(|raw| {
            let Ok(review) = serde_json::from_str::<Json>(raw) else {
                return false;
            };
            let Ok(mut parsed) = chess::parse_games(pgn.as_bytes()) else {
                return false;
            };
            parsed
                .drain(..)
                .next()
                .is_some_and(|g| review_matches_game(&g, &review).is_some())
        });
        if !has_valid {
            out.push(id);
            if out.len() == cap {
                break;
            }
        }
    }
    Ok(out)
}

fn example(s: &Sample, ply: usize, position: String) -> Example {
    Example {
        game: s.id,
        ply,
        before: false,
        title: s.title.clone(),
        date: format_date(s.ended),
        outcome: s.outcome.clone(),
        position,
        evaluation: String::new(),
        played: String::new(),
        best: String::new(),
        continuation: String::new(),
        loss: String::new(),
    }
}

fn add_pattern(
    patterns: &mut BTreeMap<String, Pattern>,
    key: String,
    title: String,
    advice: &str,
    e: &Example,
) {
    let p = patterns.entry(key).or_insert_with(|| Pattern {
        title,
        advice: advice.into(),
        games: BTreeSet::new(),
        examples: vec![],
    });
    // Repeated chances in one game cannot establish a recurring habit.
    if p.games.insert(e.game) && p.examples.len() < 8 {
        p.examples.push(e.clone());
    }
}

fn aggregate(account: AccountSummary, matching: i64, samples: Vec<Sample>) -> Insights {
    let mut report = Insights {
        account,
        matching,
        sampled: samples.len(),
        reviewed: 0,
        missing: 0,
        excluded: 0,
        openings: vec![],
        patterns: vec![],
    };
    let mut openings = BTreeMap::<(String, String, String), Opening>::new();
    let mut patterns = BTreeMap::<String, Pattern>::new();
    for s in samples {
        let Some(raw_data) = s.data.as_deref() else {
            report.missing += 1;
            continue;
        };
        let Some(game) = s.game.as_ref() else {
            report.excluded += 1;
            continue;
        };
        let Ok(review) = serde_json::from_str::<Json>(raw_data) else {
            report.excluded += 1;
            continue;
        };
        let Some(moves) = review_matches_game(game, &review) else {
            report.excluded += 1;
            continue;
        };
        let line = game.mainline();
        report.reviewed += 1;
        let o = openings
            .entry((s.name.clone(), s.side.clone(), s.speed.clone()))
            .or_insert_with(|| Opening {
                name: s.name.clone(),
                side: s.side.clone(),
                speed: s.speed.clone(),
                reviewed: 0,
                eligible: 0,
                equal: 0,
                ahead: 0,
                worse: 0,
                examples: vec![],
            });
        o.reviewed += 1;
        let phases = game_phase::divide(game, &line);
        let exit = game_phase::for_side(&game_phase::opening_evaluation(game, &moves), &s.side);
        // Direct opening-to-endgame transitions do not provide a middlegame sample.
        if exit["phase"] == "middlegame"
            && let Some(status) = exit["status"].as_str()
        {
            o.eligible += 1;
            match status {
                "equal" => o.equal += 1,
                "advantage" => o.ahead += 1,
                _ => o.worse += 1,
            }
            if matches!(status, "equal" | "advantage") && o.examples.len() < 20 {
                let mut e = example(
                    &s,
                    exit["ply"].as_u64().unwrap_or(0) as usize,
                    exit["label"].as_str().unwrap_or("").into(),
                );
                e.evaluation = if let Some(m) = exit["mate"].as_i64() {
                    format!("{}M{}", if m >= 0 { "+" } else { "−" }, m.abs())
                } else {
                    format!("{:+.2}", exit["cp"].as_i64().unwrap_or(0) as f64 / 100.0)
                };
                o.examples.push(e);
            }
        }
        for (i, m) in moves.iter().enumerate().filter(|(_, m)| m.side == s.side) {
            let grade = review["moves"][i]["classification"]["name"].as_str();
            let mistake = grade.map_or_else(
                || {
                    m.loss_cp.is_some_and(|n| n >= 100)
                        || matches!(m.label.as_str(), "Lost forced mate" | "Allowed forced mate")
                },
                |g| matches!(g, "Mistake" | "Blunder"),
            );
            if !mistake {
                continue;
            }
            let Ok(board) = chess::board_state(&game.nodes[m.node].fen) else {
                continue;
            };
            let Some(best) = board
                .legal_moves
                .iter()
                .find(|b| b.uci == m.before.best && b.uci != game.nodes[m.child].uci)
            else {
                continue;
            };
            let mut e = example(&s, i + 1, game_phase::move_label(game, m.child));
            e.before = true;
            e.played = m.played.clone();
            e.best = best.san.clone();
            e.loss = m
                .loss_cp
                .map(|n| format!("{:.2} pawns", n as f64 / 100.0))
                .unwrap_or_else(|| m.label.clone());
            let Ok(mut variation) = Game::new(&game.nodes[m.node].fen) else {
                continue;
            };
            let mut at = 0;
            let mut sans = vec![];
            for uci in review["moves"][i]["pv"]
                .as_array()
                .into_iter()
                .flatten()
                .take(8)
                .filter_map(Json::as_str)
            {
                if sans.is_empty() && uci != best.uci {
                    break;
                }
                let Ok(next) = variation.add_move(at, uci) else {
                    break;
                };
                sans.push(game_phase::move_label(&variation, next));
                at = next;
            }
            e.continuation = sans.join(" ");
            if let Ok(key) = chess::position_key(&game.nodes[m.node].fen) {
                add_pattern(
                    &mut patterns,
                    format!(
                        "position:{key:?}:{}:{}:{}",
                        game.nodes[m.child].uci, s.side, s.speed
                    ),
                    format!(
                        "Repeated {} in the same position · {} · {}",
                        m.played, s.side, s.speed
                    ),
                    "Compare the engine continuation with your played move, then rehearse the alternative from this position.",
                    &e,
                );
            }
            let phase = if phases["end"]["ply"]
                .as_u64()
                .is_some_and(|p| i >= p as usize)
            {
                "Endgame"
            } else if phases["middle"]["ply"]
                .as_u64()
                .is_some_and(|p| i >= p as usize)
            {
                "Middlegame"
            } else {
                "Opening"
            };
            add_pattern(
                &mut patterns,
                format!("phase:{phase}:{}:{}", s.side, s.speed),
                format!("{phase} mistakes · {} · {}", s.side, s.speed),
                "Before committing, compare checks, captures and threats for both sides. Use these saved alternatives to test your calculation.",
                &e,
            );
            for event in review["analytics"][&s.side]["events"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["node"].as_u64() == Some(m.node as u64))
            {
                let kind = event["kind"].as_str().unwrap_or("");
                let tag = event["key"].as_str().unwrap_or("");
                if (kind == "tactics" || kind == "mates") && event["status"] == "missed" {
                    add_pattern(
                        &mut patterns,
                        format!("motif:{kind}:{tag}:{}:{}", s.side, s.speed),
                        format!("Missed {tag} · {} · {}", s.side, s.speed),
                        "Look for the forcing idea in the engine line. Play through the opponent’s replies before deciding the idea works.",
                        &e,
                    );
                }
            }
        }
    }
    report.openings = openings.into_values().collect();
    report.openings.sort_by(|a, b| {
        b.confidence()
            .total_cmp(&a.confidence())
            .then(b.eligible.cmp(&a.eligible))
            .then(a.name.cmp(&b.name))
    });
    report.patterns = patterns
        .into_values()
        .filter(|p| p.games.len() >= 2)
        .collect();
    report.patterns.sort_by(|a, b| {
        b.games
            .len()
            .cmp(&a.games.len())
            .then(a.title.cmp(&b.title))
    });
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::personal_analysis::{Evaluation, assess};
    use rusqlite::params;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    const PGN: &str = "1. e4 e5 2. Nf3 Nc6 3. Bb5 Nf6 4. O-O Nxe4 5. d4 Nd6 6. Bxc6 dxc6 7. dxe5 Nf5 8. Qxd8+ Kxd8 9. Nc3 Be6 *";

    fn game(pgn: &str) -> Game {
        chess::parse_games(pgn.as_bytes()).unwrap().remove(0)
    }

    fn account() -> AccountSummary {
        AccountSummary {
            id: 1,
            username: "player".into(),
            collection: "Chess.com · player".into(),
        }
    }

    fn data(g: &Game, cp: i32) -> Json {
        let moves = g
            .mainline()
            .windows(2)
            .map(|p| {
                let side = chess::board_state(&g.nodes[p[0]].fen).unwrap().turn;
                let e = Evaluation {
                    cp_white: Some(cp),
                    mate_white: None,
                    best: g.nodes[p[1]].uci.clone(),
                    depth: 18,
                };
                assess(
                    p[0],
                    p[1],
                    &side,
                    &g.nodes[p[1]].uci,
                    &g.nodes[p[1]].san,
                    &g.nodes[p[1]].san,
                    e.clone(),
                    e,
                )
            })
            .collect::<Vec<_>>();
        json!({"moves": moves})
    }

    fn sample(id: i64, side: &str, g: &Game, d: Json) -> Sample {
        Sample {
            id,
            name: "Ruy Lopez".into(),
            side: side.into(),
            speed: "rapid".into(),
            title: format!("Player – Opponent {id}"),
            ended: 1_700_000_000,
            outcome: "loss".into(),
            game: Some(g.clone()),
            data: Some(d.to_string()),
        }
    }

    fn mistake(d: &mut Json, i: usize, best: &str) {
        d["moves"][i]["before"]["best"] = json!(best);
        d["moves"][i]["loss_cp"] = json!(150);
        d["moves"][i]["classification"] = json!({"name": "Mistake"});
        d["moves"][i]["pv"] = json!([best, "e7e5", "g1f3", "e8e8"]);
    }

    fn temp_db() -> std::path::PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "chess-core-insights-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("study.sqlite");
        store::initialize(&path).unwrap();
        path
    }

    fn seed_db(path: &Path, count: i64) -> (i64, Vec<i64>) {
        let mut db = store::open(path).unwrap();
        db.execute(
            "INSERT INTO chesscom_accounts(id,username,collection,profile) VALUES(7,'player','Chess.com · player','{}')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT OR IGNORE INTO databases(name) VALUES('Chess.com · player')",
            [],
        )
        .unwrap();
        let mut ids = Vec::new();
        for n in 1..=count {
            let pgn = format!(
                "[Event \"Live {n}\"]\n[White \"player\"]\n[Black \"other{n}\"]\n[ECO \"C65\"]\n\n{PGN}"
            );
            let parsed = game(&pgn);
            let game_id =
                store::insert_online_game(&mut db, "Chess.com · player", &parsed).unwrap();
            db.execute(
                "INSERT INTO chesscom_games(account,url,game_id,ended,time_class,rated,side,opponent,rating,opponent_rating,outcome,termination,opening,accuracy,raw)
                 VALUES(7,?1,?2,?3,'rapid',1,'white',?4,1500,1500,'loss','resigned','Ruy Lopez: Berlin Defense',75.0,'{}')",
                params![
                    format!("https://www.chess.com/game/live/{n}"),
                    game_id,
                    1_700_000_000 + n,
                    format!("other{n}"),
                ],
            )
            .unwrap();
            ids.push(game_id);
        }
        (7, ids)
    }

    #[test]
    fn opening_strength_uses_players_side_at_boundary_not_final_result() {
        let g = game(PGN);
        let r = aggregate(
            account(),
            3,
            vec![
                sample(1, "black", &g, data(&g, -75)),
                sample(2, "white", &g, data(&g, -75)),
                sample(3, "white", &g, data(&g, 50)),
            ],
        );
        let black = r.openings.iter().find(|o| o.side == "black").unwrap();
        assert_eq!((black.ahead, black.equal, black.worse), (1, 0, 0));
        assert_eq!(black.examples[0].outcome, "loss");
        assert_eq!(black.examples[0].evaluation, "+0.75");
        assert_eq!(black.verdict(), "More games needed");
        let white = r.openings.iter().find(|o| o.side == "white").unwrap();
        assert_eq!((white.eligible, white.equal, white.worse), (2, 1, 1));
    }

    #[test]
    fn missing_scores_short_custom_and_incomplete_reviews_are_not_equal_samples() {
        let g = game(PGN);
        let mut d = data(&g, 0);
        for m in d["moves"].as_array_mut().unwrap() {
            m["after"]["cp_white"] = Json::Null;
        }
        let short = game("1. e4 e5 2. Nf3 *");
        let custom = game("[SetUp \"1\"]\n[FEN \"8/7k/8/8/8/8/2R5/7K w - - 0 31\"]\n\n31. Rc3 *");
        let r = aggregate(
            account(),
            4,
            vec![
                sample(1, "white", &g, d),
                sample(2, "white", &short, data(&short, 0)),
                sample(3, "white", &custom, data(&custom, 0)),
                sample(4, "white", &g, json!({"moves": []})),
            ],
        );
        assert_eq!(r.reviewed, 3);
        assert_eq!(r.excluded, 1);
        assert_eq!(r.openings[0].eligible, 0);
        assert_eq!(r.openings[0].rate(), "—");
    }

    #[test]
    fn repeated_mistakes_require_distinct_games_and_legal_alternatives() {
        let g = game(PGN);
        let mut d = data(&g, 0);
        mistake(&mut d, 0, "d2d4");
        mistake(&mut d, 2, "b1c3");
        assert!(
            aggregate(account(), 1, vec![sample(1, "white", &g, d.clone())])
                .patterns
                .is_empty()
        );
        let r = aggregate(
            account(),
            2,
            vec![
                sample(1, "white", &g, d.clone()),
                sample(2, "white", &g, d.clone()),
            ],
        );
        let p = r
            .patterns
            .iter()
            .find(|p| p.title.starts_with("Repeated e4"))
            .unwrap();
        assert_eq!(p.games.len(), 2);
        assert_eq!(p.examples[0].best, "d4");
        assert_eq!(p.examples[0].ply, 1);
        assert!(p.examples[0].before);
        assert!(p.examples[0].continuation.contains("Nf3"));
        assert!(!p.examples[0].continuation.contains("e8e8"));
        let phase = r
            .patterns
            .iter()
            .find(|p| p.title.starts_with("Opening mistakes"))
            .unwrap();
        assert_eq!(phase.examples.len(), 2);
        let mut other = sample(2, "white", &g, d.clone());
        other.speed = "blitz".into();
        assert!(
            aggregate(account(), 2, vec![sample(1, "white", &g, d.clone()), other])
                .patterns
                .is_empty()
        );
        mistake(&mut d, 0, "e2e5");
        mistake(&mut d, 2, "e2e5");
        assert!(
            aggregate(
                account(),
                2,
                vec![sample(1, "white", &g, d.clone()), sample(2, "white", &g, d)]
            )
            .patterns
            .is_empty()
        );
    }

    #[test]
    fn ranking_rewards_evidence_and_does_not_merge_colours_or_speeds() {
        let g = game(PGN);
        let mut samples = (1..=10)
            .map(|id| sample(id, "white", &g, data(&g, 0)))
            .collect::<Vec<_>>();
        let mut single = sample(11, "white", &g, data(&g, 100));
        single.name = "One-off win".into();
        samples.push(single);
        let mut blitz = sample(12, "white", &g, data(&g, 0));
        blitz.speed = "blitz".into();
        samples.push(blitz);
        samples.push(sample(13, "black", &g, data(&g, 0)));
        let r = aggregate(account(), 13, samples);
        assert_eq!(r.openings.len(), 4);
        assert_eq!(r.openings[0].eligible, 10);
        assert_eq!(r.openings[0].verdict(), "Consistent strength");
        assert!(
            r.openings[1..]
                .iter()
                .all(|o| o.verdict() == "More games needed")
        );
    }

    #[test]
    fn transpositions_share_a_repeated_decision_without_sharing_move_order() {
        let a = game("1. Nf3 d5 2. d4 Nf6 3. e3 *");
        let b = game("1. d4 Nf6 2. Nf3 d5 3. e3 *");
        let mut da = data(&a, 0);
        let mut db = data(&b, 0);
        mistake(&mut da, 4, "c2c4");
        mistake(&mut db, 4, "c2c4");
        let r = aggregate(
            account(),
            2,
            vec![sample(1, "white", &a, da), sample(2, "white", &b, db)],
        );
        let repeated = r
            .patterns
            .iter()
            .find(|p| p.title.starts_with("Repeated e3"))
            .unwrap();
        assert_eq!(repeated.games.len(), 2);
        assert!(
            repeated
                .examples
                .iter()
                .all(|e| e.best == "c4" && e.ply == 5)
        );
    }

    #[test]
    fn variations_do_not_turn_internal_nodes_into_incorrect_review_links() {
        let g = game(&PGN.replacen("1. e4", "1. e4 (1. d4 d5)", 1));
        let boundary = game_phase::divide(&g, &g.mainline())["middle"].clone();
        assert_ne!(boundary["node"], boundary["ply"]);
        let r = aggregate(account(), 1, vec![sample(1, "white", &g, data(&g, 0))]);
        assert_eq!(
            r.openings[0].examples[0].ply,
            boundary["ply"].as_u64().unwrap() as usize
        );
    }

    #[test]
    fn sqlite_batch_selection_caps_at_40_and_respects_filters() {
        let db_path = temp_db();
        let (acc, ids) = seed_db(&db_path, 45);
        let black_only = StatsFilter {
            account: acc,
            side: Some("black".into()),
            ..Default::default()
        };
        assert!(
            unreviewed_ids(&db_path, &black_only, 40)
                .unwrap()
                .is_empty()
        );

        let all = StatsFilter {
            account: acc,
            ..Default::default()
        };
        let batch = unreviewed_ids(&db_path, &all, 99).unwrap();
        assert_eq!(batch.len(), MAX_BATCH);
        // Latest ended game comes first.
        assert_eq!(batch[0], *ids.last().unwrap());

        let initial = compute(&db_path, &all, false).unwrap();
        assert_eq!(
            (
                initial.matching,
                initial.sampled,
                initial.reviewed,
                initial.missing
            ),
            (45, 45, 0, 45)
        );

        // Save valid review for newest 40 games; only 5 should remain.
        let g = game(PGN);
        let review_json = data(&g, 0).to_string();
        let conn = store::open(&db_path).unwrap();
        for id in &batch {
            conn.execute(
                "INSERT INTO game_analyses(game_id,engine,nodes,version,summary,data,updated) VALUES(?1,'sf',100000,1,'{}',?2,1)",
                params![id, review_json],
            )
            .unwrap();
        }
        drop(conn);
        let remaining = unreviewed_ids(&db_path, &all, 40).unwrap();
        assert_eq!(remaining.len(), 5);

        let family_report = compute(&db_path, &all, false).unwrap();
        assert_eq!((family_report.reviewed, family_report.missing), (40, 5));
        assert_eq!(family_report.openings[0].name, "Ruy Lopez");
        let line_report = compute(&db_path, &all, true).unwrap();
        assert_eq!(line_report.openings[0].name, "Ruy Lopez: Berlin Defense");

        std::fs::remove_dir_all(db_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn sqlite_replaced_pgn_invalidates_stale_review_and_requeues_game() {
        let db_path = temp_db();
        let (acc, ids) = seed_db(&db_path, 2);
        let g = game(PGN);
        let mut d = data(&g, -75);
        mistake(&mut d, 0, "d2d4");
        d["analytics"] = json!({
            "white": {
                "events": [{"node": 0, "kind": "tactics", "key": "fork", "status": "missed"}]
            }
        });
        let conn = store::open(&db_path).unwrap();
        for id in &ids {
            conn.execute(
                "INSERT INTO game_analyses(game_id,engine,nodes,version,summary,data,updated) VALUES(?1,'sf',100000,1,'{}',?2,1)",
                params![id, d.to_string()],
            )
            .unwrap();
        }
        let all = StatsFilter {
            account: acc,
            ..Default::default()
        };
        let before = compute(&db_path, &all, false).unwrap();
        assert_eq!(before.reviewed, 2);
        assert_eq!(before.openings[0].worse, 2);
        assert!(
            before
                .patterns
                .iter()
                .any(|p| p.title.starts_with("Missed fork"))
        );
        assert!(unreviewed_ids(&db_path, &all, 10).unwrap().is_empty());

        // Replace PGN for one game: stale analysis must be excluded and requeued.
        conn.execute(
            "UPDATE games SET pgn='1. d4 d5 *', plies=2 WHERE id=?1",
            [ids[0]],
        )
        .unwrap();
        drop(conn);
        let after = compute(&db_path, &all, false).unwrap();
        assert_eq!((after.reviewed, after.excluded), (1, 1));
        assert!(after.patterns.is_empty());
        assert_eq!(unreviewed_ids(&db_path, &all, 10).unwrap(), vec![ids[0]]);

        std::fs::remove_dir_all(db_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn wilson_confidence_stays_clamped_on_boundary_counts() {
        let zero = Opening {
            name: "Zero".into(),
            side: "white".into(),
            speed: "rapid".into(),
            reviewed: 5,
            eligible: 5,
            equal: 0,
            ahead: 0,
            worse: 5,
            examples: vec![],
        };
        assert_eq!(zero.confidence(), 0.0);

        let overflow = Opening {
            eligible: 2,
            equal: 5,
            ahead: 5,
            worse: 0,
            ..zero
        };
        let c = overflow.confidence();
        assert!(c.is_finite() && (0.0..=1.0).contains(&c));
    }
}
