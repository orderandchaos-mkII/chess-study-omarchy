//! Desktop adapter: the account selected by the user supplies player attribution.
use super::*;
pub fn recent(c: &Connection, account: i64) -> Result<Vec<discovery::Source>> {
    let rows=c.prepare("SELECT cg.game_id,cg.side,g.pgn,a.data FROM chesscom_games cg JOIN games g ON g.id=cg.game_id LEFT JOIN game_analyses a ON a.game_id=g.id WHERE cg.account=?1 ORDER BY cg.ended DESC,cg.game_id DESC LIMIT 40").map_err(err)?.query_map([account],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?))).map_err(err)?.collect::<std::result::Result<Vec<_>,_>>().map_err(err)?;
    rows.into_iter()
        .map(|(id, side, pgn, data)| {
            let game = chess::parse_games(pgn.as_bytes())?
                .into_iter()
                .next()
                .ok_or("Saved game is empty")?;
            let title = format!(
                "{} – {}",
                game.headers
                    .get("White")
                    .map(String::as_str)
                    .unwrap_or("White"),
                game.headers
                    .get("Black")
                    .map(String::as_str)
                    .unwrap_or("Black")
            );
            Ok(discovery::Source {
                key: format!("game:{id}"),
                game,
                side,
                title,
                url: String::new(),
                review: data
                    .map(|v| serde_json::from_str(&v).map_err(err))
                    .transpose()?,
            })
        })
        .collect()
}
pub fn refresh(c: &Connection, account: i64) -> Result<()> {
    let exists: bool = c
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM chesscom_accounts WHERE id=?1)",
            [account],
            |r| r.get(0),
        )
        .map_err(err)?;
    if !exists {
        return Err("Choose your personal game account first.".into());
    }
    let rows=c.prepare("SELECT DISTINCT g.id,cg.side,g.pgn,a.data,CAST(a.updated AS TEXT)||':'||a.version||':'||cg.side||':gym-1' FROM chesscom_games cg JOIN games g ON g.id=cg.game_id JOIN game_analyses a ON a.game_id=g.id LEFT JOIN gym_sources s ON s.owner=cg.account AND s.source_key='game:'||g.id WHERE cg.account=?1 AND (s.revision IS NULL OR s.revision<>CAST(a.updated AS TEXT)||':'||a.version||':'||cg.side||':gym-1')").map_err(err)?.query_map([account],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?))).map_err(err)?.collect::<std::result::Result<Vec<_>,_>>().map_err(err)?;
    for (id, side, pgn, data, revision) in rows {
        let game = chess::parse_games(pgn.as_bytes())?
            .into_iter()
            .next()
            .ok_or("Saved game is empty")?;
        let title = format!(
            "{} – {} · {}",
            game.headers
                .get("White")
                .map(String::as_str)
                .unwrap_or("White"),
            game.headers
                .get("Black")
                .map(String::as_str)
                .unwrap_or("Black"),
            game.headers.get("Date").map(String::as_str).unwrap_or("")
        );
        let exercises = extract(
            &game,
            &serde_json::from_str(&data).map_err(err)?,
            &side,
            &title,
            "",
        )?;
        sync(c, account, &format!("game:{id}"), &revision, &exercises)?;
    }
    Ok(())
}
