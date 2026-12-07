//! A session scans a snapshot of at most forty recent games. Only verified
//! tactics enter the persistent pool; checked games with no tactics are cached too.
use super::*;
use sha2::{Digest, Sha256};
pub const SCHEMA: &str = include_str!("discovery.sql");
#[derive(Clone, Serialize, Deserialize)]
pub struct Source {
    pub key: String,
    pub game: Game,
    pub side: String,
    pub title: String,
    pub url: String,
    pub review: Option<Value>,
}
impl Source {
    pub fn revision(&self) -> String {
        format!(
            "tactics-2:{:x}",
            Sha256::digest(format!("{}:{}", self.side, self.game.to_pgn()))
        )
    }
}
#[derive(Serialize)]
pub struct Progress {
    pub state: String,
    pub done: usize,
    pub total: usize,
    pub saved: usize,
    pub error: String,
}
pub fn status(c: &Connection, owner: i64) -> Result<Option<Progress>> {
    c.query_row(
        "SELECT state,done,json_array_length(sources),saved,error FROM gym_scans WHERE owner=?1",
        [owner],
        |r| {
            Ok(Progress {
                state: r.get(0)?,
                done: r.get(1)?,
                total: r.get(2)?,
                saved: r.get(3)?,
                error: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(err)
}
pub fn start(c: &Connection, owner: i64, sources: &[Source], generation: &str) -> Result<()> {
    if sources.len() > 40 {
        return Err("A tactics search is limited to the latest 40 games.".into());
    }
    if status(c, owner)?.is_some_and(|s| s.state == "searching") {
        return Ok(());
    }
    c.execute("INSERT INTO gym_scans(owner,generation,state,sources) VALUES(?1,?2,?3,?4) ON CONFLICT(owner) DO UPDATE SET generation=excluded.generation,state=excluded.state,sources=excluded.sources,done=0,saved=0,error=''",params![owner,generation,if sources.is_empty(){"complete"}else{"searching"},serde_json::to_string(sources).map_err(err)?]).map_err(err)?;
    Ok(())
}
pub struct Work {
    pub owner: i64,
    pub generation: String,
    pub index: usize,
    pub source: Source,
    pub engine: String,
    pub cached: bool,
}
pub struct Output {
    pub work: Work,
    pub exercises: Vec<Exercise>,
}
pub fn engine_identity(executable: &Path) -> Result<String> {
    let bytes = std::fs::read(executable).map_err(err)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
pub fn next(c: &Connection, owner: i64, engine: &str) -> Result<Option<Work>> {
    let row: Option<(String, usize, String)> = c
        .query_row(
            "SELECT generation,done,sources FROM gym_scans WHERE owner=?1 AND state='searching'",
            [owner],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(err)?;
    let Some((generation, index, sources)) = row else {
        return Ok(None);
    };
    let sources: Vec<Source> = serde_json::from_str(&sources).map_err(err)?;
    let source = sources
        .into_iter()
        .nth(index)
        .ok_or("Invalid tactics search cursor")?;
    let cached=c.query_row(
        "SELECT EXISTS(SELECT 1 FROM gym_tactic_sources WHERE owner=?1 AND source_key=?2 AND revision=?3 AND engine=?4)",
        params![owner,source.key,source.revision(),engine],
        |r|r.get(0),
    ).map_err(err)?;
    Ok(Some(Work {
        owner,
        generation,
        index,
        source,
        engine: engine.to_owned(),
        cached,
    }))
}
pub fn search(work: Work, executable: &Path, cancel: &AtomicBool) -> Result<Output> {
    let mut session = None;
    search_with_session(work, executable, &mut session, cancel)
}
pub fn search_with_session(
    work: Work,
    executable: &Path,
    session: &mut Option<engine::EngineSession>,
    cancel: &AtomicBool,
) -> Result<Output> {
    let mut exercises = vec![];
    if !work.cached {
        let source = &work.source;
        let data = if let Some(review) = &source.review {
            review.clone()
        } else {
            review_game(&source.game, &source.side, executable, session, cancel)?
        };
        for mut e in extract(
            &source.game,
            &data,
            &source.side,
            &source.title,
            &source.url,
        )? {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("Tactics search stopped. Saved puzzles are still available.".into());
            }
            if !e.tactical() {
                continue;
            }
            if let Some(solution) = tactics::prepare_with_session(&e, executable, session, cancel)?
            {
                e.best = solution
                    .line
                    .first()
                    .cloned()
                    .ok_or("Empty tactical line")?;
                e.pv = solution.line.clone();
                e.tactic = Some(solution);
                exercises.push(e);
            }
        }
    }
    Ok(Output { work, exercises })
}
pub fn commit(c: &Connection, output: Output) -> Result<bool> {
    let Output { work, exercises } = output;
    let current:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM gym_scans WHERE owner=?1 AND generation=?2 AND done=?3 AND state='searching')",params![work.owner,work.generation,work.index],|r|r.get(0)).map_err(err)?;
    if !current {
        return Ok(false);
    }
    let key = format!("tactic:{}", work.source.key);
    let added: i64 = if !work.cached {
        c.execute(
            "UPDATE gym_cards SET active=0 WHERE owner=?1 AND source_key=?2",
            params![work.owner, key],
        )
        .map_err(err)?;
        let mut inserted = 0i64;
        for e in exercises {
            if e.tactic.is_none() {
                return Err("Only verified tactics can be saved.".into());
            }
            c.execute("INSERT INTO gym_cards(owner,source_key,node,tactical,avoidance,data) VALUES(?1,?2,?3,1,0,?4) ON CONFLICT(owner,source_key,node) DO UPDATE SET data=excluded.data,tactical=1,avoidance=0,active=1",params![work.owner,key,e.node,serde_json::to_string(&e).map_err(err)?]).map_err(err)?;
            inserted += 1;
        }
        c.execute(
            "INSERT INTO gym_tactic_sources(owner,source_key,revision,engine) VALUES(?1,?2,?3,?4) ON CONFLICT(owner,source_key) DO UPDATE SET revision=excluded.revision,engine=excluded.engine",
            params![work.owner,work.source.key,work.source.revision(),work.engine],
        ).map_err(err)?;
        inserted
    } else {
        0
    };
    let changed = c
        .execute(
            "UPDATE gym_scans SET done=done+1,saved=saved+?2,state=CASE WHEN done+1>=json_array_length(sources) THEN 'complete' ELSE 'searching' END WHERE owner=?1 AND generation=?3 AND done=?4 AND state='searching'",
            params![work.owner, added, work.generation, work.index],
        )
        .map_err(err)?;
    if changed == 0 {
        return Ok(false);
    }
    Ok(status(c, work.owner)?.is_some_and(|s| s.state == "searching"))
}
pub fn fail(c: &Connection, owner: i64, message: &str) -> Result<()> {
    c.execute(
        "UPDATE gym_scans SET state='failed',error=?2 WHERE owner=?1 AND state='searching'",
        params![owner, message],
    )
    .map_err(err)?;
    Ok(())
}
fn review_game(
    game: &Game,
    side: &str,
    executable: &Path,
    session: &mut Option<engine::EngineSession>,
    cancel: &AtomicBool,
) -> Result<Value> {
    let Some(root) = game.nodes.first() else {
        return Ok(serde_json::json!({"moves":[]}));
    };
    let mut request = EngineRequest {
        initial_fen: root.fen.clone(),
        moves: vec![],
        nodes: Some(100_000),
        elo: None,
    };
    let mut moves = vec![];
    let mut first_search = true;
    for pair in game.mainline().windows(2) {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("Tactics search stopped. Saved puzzles are still available.".into());
        }
        let (board, terminal) = evaluation_position(&request)?;
        if board.turn == side && terminal.is_none() {
            let found = engine::analyze_with_session(
                session,
                executable,
                &request,
                cancel,
                2,
                first_search,
            )?;
            first_search = false;
            let sign = if side == "white" { 1 } else { -1 };
            let before = Evaluation {
                cp_white: found.score_cp.map(|n| n.saturating_mul(sign)),
                mate_white: found.mate.map(|n| n.saturating_mul(sign)),
                best: found.best_move.clone(),
                depth: found.depth,
            };
            let mut actual = request.clone();
            actual.moves.push(game.nodes[pair[1]].uci.clone());
            let after = evaluate_with(&actual, &mut |r, _| {
                engine::analyze_with_session(session, executable, r, cancel, 1, false)
            })?;
            let assessed = crate::personal_analysis::assess(
                pair[0],
                pair[1],
                side,
                &game.nodes[pair[1]].uci,
                &game.nodes[pair[1]].san,
                &found.san,
                before,
                after,
            );
            let mut value = serde_json::to_value(assessed).map_err(err)?;
            value["pv"] = serde_json::json!(found.pv);
            value["alternatives"] =
                serde_json::json!(move_classification::candidates(&found, side));
            moves.push(value);
        }
        request.moves.push(game.nodes[pair[1]].uci.clone());
    }
    Ok(serde_json::json!({"moves":moves}))
}
