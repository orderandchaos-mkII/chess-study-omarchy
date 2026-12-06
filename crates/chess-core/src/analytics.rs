//! Cached review measurements. Reading the dashboard never invokes an engine.
use crate::{
    chess::{self, Game},
    personal_analysis::AssessedMove,
};
use pgn_reader::shakmaty::{Position, Role, uci::UciMove};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const VERSION: u32 = 1;
pub const METHOD: &str = "Detailed metrics v1. Move quality uses the saved, versioned winning-chance and sacrifice grades; phase quality is mean cp loss, not Chess.com Accuracy. Tactical motifs are conservative patterns in the engine's legal best continuation, requiring a sustained material gain or checkmate. They are not an exhaustive list of all possible tactics. Found means the played line exhibits the motif without a significant evaluation loss; sound alternatives are recorded separately. Missed means the engine line contained the motif and the played move lost at least 50 cp or a forced mate. Rates exclude sound alternatives. Mate-in-1 is checked against every legal move; longer mates use the saved engine search, not an exhaustive proof. Each decision position is counted, including repeated chances. Clock buckets use the clock before the player's move; think time uses consecutive clocks plus increment. Missing clocks and unsupported time controls are excluded. Endgame type is measured on first entry into the position-based endgame phase. Training attempts are local activity and are not inferred for a scouted player.";
fn inc(v: &mut Value, key: &str, n: i64) {
    if !v.is_object() {
        *v = json!({});
    }
    v[key] = json!(v[key].as_i64().unwrap_or(0) + n);
}
pub fn empty() -> Value {
    json!({"version":VERSION,"games":0,"moves":0,"pv_positions":0,"quality":{},"phases":{},"pieces":{},"clock":{},"think_time":{},"tactics":{},"allowed":{},"mates":{},"endgames":{},"opening_exits":{},"conversion":{},"recovery":{},"events":[]})
}
pub fn compact(v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        o.remove("events");
    }
    v
}
pub fn merge(target: &mut Value, source: &Value) {
    if let Some(object) = source.as_object() {
        if !target.is_object() {
            *target = json!({});
        }
        for (k, v) in object {
            if k == "version" || k == "events" {
                continue;
            }
            merge(&mut target[k], v);
        }
    } else if let Some(n) = source.as_i64() {
        *target = json!(target.as_i64().unwrap_or(0) + n);
    }
}
fn bucket(v: &mut Value, m: &AssessedMove) {
    inc(v, "moves", 1);
    if let Some(cp) = m.loss_cp {
        inc(v, "compared", 1);
        inc(v, "cp_loss", cp as i64);
    }
    if m.loss_cp.is_some_and(|n| n >= 200)
        || ["Lost forced mate", "Allowed forced mate"].contains(&m.label.as_str())
    {
        inc(v, "costly", 1);
    }
}
fn outcome(v: &mut Value, result: &str, side: &str) {
    inc(v, "games", 1);
    inc(
        v,
        match (result, side) {
            ("1-0", "white") | ("0-1", "black") => "wins",
            ("1/2-1/2", _) => "draws",
            ("1-0", _) | ("0-1", _) => "losses",
            _ => "unknown",
        },
        1,
    );
}
fn score(e: &crate::personal_analysis::Evaluation, side: &str) -> Option<i32> {
    let sign = if side == "white" { 1 } else { -1 };
    e.mate_white
        .map(|n| if n.signum() == sign { 10000 } else { -10000 })
        .or(e.cp_white.map(|n| n * sign))
}
pub(crate) fn parse_clock(comment: &str) -> Option<f64> {
    let fields = comment
        .split("[%clk")
        .nth(1)?
        .split(']')
        .next()?
        .trim()
        .split(':')
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    (fields.len() == 3
        && fields.iter().all(|n| n.is_finite() && *n >= 0.)
        && fields[1] < 60.
        && fields[2] < 60.)
        .then(|| fields[0] * 3600. + fields[1] * 60. + fields[2])
}
fn control(game: &Game) -> Option<(f64, f64)> {
    let fields = game
        .headers
        .get("TimeControl")?
        .split('+')
        .collect::<Vec<_>>();
    if fields.len() > 2
        || fields
            .iter()
            .any(|s| s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let base = fields[0].parse::<f64>().ok()?;
    let increment = fields.get(1).map_or(Some(0.), |s| s.parse::<f64>().ok())?;
    (base > 0. && base.is_finite() && increment.is_finite()).then_some((base, increment))
}
fn ending(fen: &str) -> &'static str {
    let pieces = fen
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let (q, r, b, n) = (
        pieces.contains('q'),
        pieces.contains('r'),
        pieces.contains('b'),
        pieces.contains('n'),
    );
    match (q, r, b || n) {
        (false, false, false) => "Pawn / king",
        (false, true, false) => "Rook",
        (true, false, false) => "Queen",
        (false, false, true) => "Minor pieces",
        _ => "Mixed pieces",
    }
}
fn pv(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}
fn event(
    events: &mut Vec<Value>,
    m: &AssessedMove,
    kind: &str,
    key: &str,
    status: &str,
    line: Value,
) {
    events.push(json!({"node":m.node,"child":m.child,"played":m.played,"best":m.best,"loss_cp":m.loss_cp,"kind":kind,"key":key,"status":status,"line":line}));
}

pub fn game_detail(game: &Game, review: &Value, side: &str) -> Result<Value, String> {
    let moves: Vec<AssessedMove> =
        serde_json::from_value(review["moves"].clone()).map_err(|e| e.to_string())?;
    let line = game.mainline();
    if line.len() != moves.len() + 1
        || line
            .windows(2)
            .zip(&moves)
            .any(|(p, m)| p[0] != m.node || p[1] != m.child)
    {
        return Err("Review does not match the game main line".into());
    }
    let mut d = empty();
    d["games"] = json!(1);
    let mut events = vec![];
    let phases = crate::game_phase::divide(game, &line);
    let end = phases["end"]["ply"].as_u64().map(|n| n as usize);
    let middle = phases["middle"]["ply"].as_u64().map(|n| n as usize);
    let sign = if side == "white" { 1 } else { -1 };
    let result = game
        .headers
        .get("Result")
        .map(String::as_str)
        .unwrap_or("*");
    let mut ahead = false;
    let mut worse = false;
    let ctrl = control(game);
    let full_start = game.nodes[0].fen == chess::START_FEN;
    let mut previous = if full_start { ctrl.map(|c| c.0) } else { None };
    for (i, m) in moves.iter().enumerate() {
        let before = &game.nodes[m.node].fen;
        if let Some(cp) = score(&m.before, side) {
            ahead |= cp >= 150;
            worse |= cp <= -150;
        }
        if m.side != side {
            continue;
        }
        inc(&mut d, "moves", 1);
        let phase = if end.is_some_and(|n| i >= n) {
            "Endgame"
        } else if middle.is_some_and(|n| i >= n) {
            "Middlegame"
        } else {
            "Opening"
        };
        bucket(&mut d["phases"][phase], m);
        let pos = chess::position(before)?;
        let movement = game.nodes[m.child]
            .uci
            .parse::<UciMove>()
            .map_err(|e| e.to_string())?
            .to_move(&pos)
            .map_err(|e| e.to_string())?;
        let piece = match movement.role() {
            Role::Pawn => "Pawn",
            Role::Knight => "Knight",
            Role::Bishop => "Bishop",
            Role::Rook => "Rook",
            Role::Queen => "Queen",
            Role::King => "King",
        };
        bucket(&mut d["pieces"][piece], m);
        let grade = review["moves"][i]["classification"]["name"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| {
                crate::move_classification::classify(game, m, &[])["name"]
                    .as_str()
                    .unwrap_or("Unclassified")
                    .to_owned()
            });
        inc(&mut d["quality"], &grade, 1);
        if ["Inaccuracy", "Mistake", "Blunder"].contains(&grade.as_str()) {
            event(&mut events, m, "quality", &grade, phase, Value::Null);
        }
        let after_clock = parse_clock(&game.nodes[m.child].comment);
        if let (Some((base, increment)), Some(prior)) = (ctrl, previous) {
            let key = if prior <= base * 0.1 {
                "0–10%"
            } else if prior <= base * 0.25 {
                "10–25%"
            } else if prior <= base * 0.5 {
                "25–50%"
            } else {
                "Over 50%"
            };
            bucket(&mut d["clock"][key], m);
            if let Some(after) = after_clock {
                let spent = prior + increment - after;
                if spent >= 0. && spent.is_finite() {
                    let key = if spent < 2. {
                        "Under 2s"
                    } else if spent < 10. {
                        "2–10s"
                    } else if spent < 30. {
                        "10–30s"
                    } else {
                        "30s+"
                    };
                    bucket(&mut d["think_time"][key], m);
                }
            }
        }
        previous = after_clock;
        let mates = crate::tactics::mate_in_one(before);
        let distance = if !mates.is_empty() {
            Some(1)
        } else {
            m.before
                .mate_white
                .filter(|n| n.signum() == sign)
                .map(i32::abs)
        };
        if let Some(distance) = distance {
            let key = match distance {
                1 => "Mate in 1",
                2 => "Mate in 2",
                3 => "Mate in 3",
                _ => "Longer mate",
            };
            let checkmate = chess::position(&game.nodes[m.child].fen)?.is_checkmate();
            let kept = m
                .after
                .mate_white
                .filter(|n| n.signum() == sign)
                .map(i32::abs);
            let status = if checkmate
                || mates.contains(&game.nodes[m.child].uci)
                || kept.is_some_and(|n| n < distance)
            {
                "found"
            } else if kept.is_some() {
                "delayed"
            } else {
                "missed"
            };
            inc(&mut d["mates"][key], status, 1);
            event(&mut events, m, "mates", key, status, Value::Null);
        }
        let before_pv = pv(&review["moves"][i]["pv"]);
        let next_pv = pv(&review["moves"][i]["reply_pv"]);
        if before_pv.first() == Some(&m.before.best) {
            inc(&mut d, "pv_positions", 1);
        }
        if let Some(best) = before_pv
            .first()
            .filter(|uci| *uci == &m.before.best)
            .and_then(|_| crate::tactics::line(before, &before_pv))
        {
            let mut played_pv = vec![game.nodes[m.child].uci.clone()];
            played_pv.extend(next_pv.clone());
            let played = crate::tactics::line(before, &played_pv);
            for tag in best["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let found = game.nodes[m.child].uci == m.before.best
                    || played.as_ref().is_some_and(|p| {
                        p["tags"]
                            .as_array()
                            .is_some_and(|t| t.contains(&json!(tag)))
                    });
                let loss = m.loss_cp.is_some_and(|n| n >= 50)
                    || m.label == "Lost forced mate"
                    || m.label == "Allowed forced mate";
                let status = if found && !loss {
                    "found"
                } else if loss {
                    "missed"
                } else {
                    "alternative"
                };
                inc(&mut d["tactics"][tag], status, 1);
                event(&mut events, m, "tactics", tag, status, best["line"].clone());
            }
        }
        if m.loss_cp.is_some_and(|n| n >= 50) || m.label == "Allowed forced mate" {
            if let Some(threat) = crate::tactics::line(&game.nodes[m.child].fen, &next_pv) {
                for tag in threat["tags"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    let punished = moves
                        .get(i + 1)
                        .is_some_and(|op| game.nodes[op.child].uci == op.before.best);
                    let status = if punished { "played" } else { "not_played" };
                    inc(&mut d["allowed"][tag], status, 1);
                    event(
                        &mut events,
                        m,
                        "allowed",
                        tag,
                        status,
                        threat["line"].clone(),
                    );
                }
            }
            if m.label == "Allowed forced mate" {
                inc(&mut d["allowed"]["mate"], "played", 0);
                inc(&mut d["allowed"]["mate"], "positions", 1);
                event(&mut events, m, "allowed", "mate", "allowed", Value::Null);
            }
        }
    }
    if ahead {
        outcome(&mut d["conversion"], result, side);
    }
    if worse {
        outcome(&mut d["recovery"], result, side);
    }
    if let Some(index) = end.filter(|&i| i < moves.len()) {
        let key = ending(&game.nodes[line[index]].fen);
        outcome(&mut d["endgames"][key], result, side);
        if let Some(cp) = score(&moves[index].before, side) {
            if cp >= 150 {
                outcome(&mut d["endgames"][key]["advantage"], result, side);
            }
            if cp <= -150 {
                outcome(&mut d["endgames"][key]["disadvantage"], result, side);
            }
        }
    }
    let exit =
        crate::game_phase::for_side(&crate::game_phase::opening_evaluation(game, &moves), side);
    if let Some(status) = exit["status"].as_str() {
        outcome(&mut d["opening_exits"][status], result, side);
    }
    d["events"] = json!(events);
    Ok(d)
}

pub fn report(games: &Value) -> Value {
    let mut result = empty();
    let mut events = vec![];
    let mut seen = BTreeSet::new();
    for row in games.as_array().into_iter().flatten() {
        if !seen.insert(row["id"].as_i64()) {
            continue;
        }
        let d = &row["analysis"]["detail"];
        if d["version"] != VERSION {
            continue;
        }
        merge(&mut result, d);
        if let Some(time) = row["ended"]
            .as_i64()
            .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        {
            let key = format!(
                "{} · {}",
                time.format("%Y-%m"),
                row["time_class"].as_str().unwrap_or("unknown")
            );
            merge(&mut result["months"][&key], d);
        }
        for e in d["events"].as_array().into_iter().flatten() {
            let mut e = e.clone();
            e["game"] = row["id"].clone();
            e["side"] = row["side"].clone();
            e["opponent"] = row["opponent"].clone();
            events.push(e);
        }
    }
    result["events"] = json!(events);
    result
}

/// Local practice is deliberately independent of linked public profiles. Read
/// only attempt arrays, never PGNs/audio, and count each saved session once.
pub fn training_statistics(path: &std::path::Path) -> Result<Value, String> {
    let db = crate::store::open(path)?;
    let mut stmt=db.prepare("SELECT id,json_extract(data,'$.mode'),json_extract(data,'$.title'),json_extract(data,'$.entries') FROM reviews").map_err(|e|e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut groups = json!({"months":{},"chapters":{},"sessions":0});
    for row in rows {
        let (id, mode, title, entries) = row.map_err(|e| e.to_string())?;
        let Some(mode) = mode.filter(|m| ["master", "repertoire"].contains(&m.as_str())) else {
            continue;
        };
        let Some(entries) = entries.and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok())
        else {
            continue;
        };
        let month = id
            .parse::<i64>()
            .ok()
            .and_then(|ns| chrono::DateTime::from_timestamp(ns / 1_000_000_000, 0))
            .map(|t| t.format("%Y-%m").to_string())
            .unwrap_or_else(|| "Undated".into());
        let key = format!(
            "{month} · {}",
            if mode == "master" {
                "Guess the Move"
            } else {
                "Repertoire"
            }
        );
        inc(&mut groups, "sessions", 1);
        inc(&mut groups["months"][&key], "sessions", 1);
        for entry in entries {
            let (correct, half) = if mode == "repertoire" {
                let Some(correct) = entry["correct"].as_bool() else {
                    continue;
                };
                (correct, if correct { 2 } else { 0 })
            } else {
                match entry["verdict"].as_str() {
                    Some("PlayedMove") => (true, 2),
                    Some("EngineBest") => (false, 1),
                    Some("Incorrect") => (false, 0),
                    _ => continue,
                }
            };
            let chapter = title
                .as_deref()
                .filter(|_| mode == "repertoire")
                .map(|title| {
                    format!(
                        "{title} · chapter {} · revision {}",
                        entry["chapter"].as_str().unwrap_or("unknown"),
                        entry["revision"]
                            .as_u64()
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| "unknown".into())
                    )
                });
            for group in [
                Some(("months", key.as_str())),
                chapter.as_deref().map(|label| ("chapters", label)),
            ]
            .into_iter()
            .flatten()
            {
                inc(&mut groups[group.0][group.1], "attempts", 1);
                inc(&mut groups[group.0][group.1], "correct", i64::from(correct));
                inc(&mut groups[group.0][group.1], "half_points", half);
            }
        }
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::personal_analysis::{Evaluation, assess};
    fn review(game: &Game) -> Value {
        let moves = game
            .mainline()
            .windows(2)
            .map(|p| {
                let side = if game.nodes[p[0]].fen.split_whitespace().nth(1) == Some("w") {
                    "white"
                } else {
                    "black"
                };
                let e = Evaluation {
                    cp_white: Some(0),
                    mate_white: None,
                    best: game.nodes[p[1]].uci.clone(),
                    depth: 18,
                };
                assess(
                    p[0],
                    p[1],
                    side,
                    &game.nodes[p[1]].uci,
                    &game.nodes[p[1]].san,
                    &game.nodes[p[1]].san,
                    e.clone(),
                    e,
                )
            })
            .collect::<Vec<_>>();
        json!({"moves":moves})
    }
    #[test]
    fn clocks_use_pre_move_time_and_increment_and_missing_readings_break_the_chain() {
        let game=chess::parse_games(b"[TimeControl \"100+2\"]\n\n1. e4 {[%clk 0:00:10]} e5 2. Nf3 {[%clk 0:00:05]} Nc6 3. Bb5 a6 4. Ba4 {[%clk 0:00:04]} *".as_slice()).unwrap().remove(0);
        let d = game_detail(&game, &review(&game), "white").unwrap();
        assert_eq!(d["moves"], 4);
        assert_eq!(d["clock"]["Over 50%"]["moves"], 1);
        assert_eq!(d["clock"]["0–10%"]["moves"], 2);
        assert_eq!(d["think_time"]["30s+"]["moves"], 1);
        assert_eq!(d["think_time"]["2–10s"]["moves"], 1);
        assert_eq!(d["phases"]["Opening"]["moves"], 4);
        assert_eq!(d["pieces"]["Bishop"]["moves"], 2);
    }
    #[test]
    fn found_delayed_and_lost_mates_are_distinct_and_terminal_moves_are_counted() {
        for (uci, after, status) in [
            ("f7g7", Some(1), "found"),
            ("f7f6", Some(2), "delayed"),
            ("f7a7", None, "missed"),
        ] {
            let mut game = Game::new("7k/5Q2/6K1/8/8/8/8/8 w - - 0 1").unwrap();
            game.add_move(0, uci).unwrap();
            let mut r = review(&game);
            r["moves"][0]["before"]["mate_white"] = json!(1);
            r["moves"][0]["before"]["cp_white"] = Value::Null;
            r["moves"][0]["after"]["mate_white"] = json!(after);
            let d = game_detail(&game, &r, "white").unwrap();
            assert_eq!(d["mates"]["Mate in 1"][status], 1, "{uci}");
        }
        let mut game = Game::new("8/8/8/8/8/6k1/5q2/7K b - - 0 1").unwrap();
        game.add_move(0, "f2g2").unwrap();
        let d = game_detail(&game, &review(&game), "black").unwrap();
        assert_eq!(d["mates"]["Mate in 1"]["found"], 1);
    }
    #[test]
    fn a_sound_alternative_is_not_a_missed_tactic_and_old_reviews_keep_unknown_coverage() {
        let mut game = Game::new("6k1/8/8/8/3q4/8/8/3R2K1 w - - 0 1").unwrap();
        game.add_move(0, "g1h2").unwrap();
        let mut r = review(&game);
        r["moves"][0]["before"]["best"] = json!("d1d4");
        r["moves"][0]["pv"] = json!(["d1d4", "g8f7", "g1f2"]);
        let good = game_detail(&game, &r, "white").unwrap();
        assert_eq!(good["tactics"]["hanging_piece"]["alternative"], 1);
        assert!(good["tactics"]["hanging_piece"]["missed"].is_null());
        r["moves"][0]["loss_cp"] = json!(300);
        let missed = game_detail(&game, &r, "white").unwrap();
        assert_eq!(missed["tactics"]["hanging_piece"]["missed"], 1);
        let old = game_detail(&game, &review(&game), "white").unwrap();
        assert_eq!(old["pv_positions"], 0);
        assert!(old["tactics"].as_object().unwrap().is_empty());
    }
    #[test]
    fn compact_summaries_exclude_positions_and_report_aggregation_deduplicates_games() {
        let mut game = Game::new("7k/5Q2/6K1/8/8/8/8/8 w - - 0 1").unwrap();
        game.add_move(0, "f7g7").unwrap();
        let detail = game_detail(&game, &review(&game), "white").unwrap();
        assert!(compact(&detail).get("events").is_none());
        let row = json!({"id":4,"side":"white","opponent":"Other","analysis":{"detail":detail}});
        let combined = report(&json!([row.clone(),row,{"id":8,"analysis":null}]));
        assert_eq!(combined["games"], 1);
        assert_eq!(combined["events"][0]["game"], 4);
        let mut corrupt = review(&game);
        corrupt["moves"][0]["child"] = json!(100);
        assert!(game_detail(&game, &corrupt, "white").is_err());
    }
}
