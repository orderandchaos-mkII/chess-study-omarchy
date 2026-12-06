use chess_core::{chess, store};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str){
        Some("restore-tournament-clocks") if args.len()==4=>{
            let db=PathBuf::from(&args[1]);store::initialize(&db)?;
            println!("{}",serde_json::json!({"restored":store::restore_tournament_clocks(&db,&args[2],&PathBuf::from(&args[3]))?}));
        },
        Some("popular-lines") if args.len()==3=>{
            let filters:store::Filters=serde_json::from_str(&args[2]).map_err(|e|e.to_string())?;
            println!("{}",serde_json::to_string(&store::popular_lines(&PathBuf::from(&args[1]),&filters,Arc::new(AtomicBool::new(false)))?).unwrap());
        },
        Some("initialize") if args.len()==2=>{
            store::initialize(&PathBuf::from(&args[1]))?;
            println!("Database ready");
        },
        Some("query") if args.len()==3=>{
            let filters:store::Filters=serde_json::from_str(&args[2]).map_err(|e|e.to_string())?;
            println!("{}",serde_json::to_string(&store::search(&PathBuf::from(&args[1]),&filters,Arc::new(AtomicBool::new(false)))?).unwrap());
        },
        Some("warm") if args.len()>=3=>{
            let db=PathBuf::from(&args[1]);
            store::initialize(&db)?;
            let connection=store::open(&db)?;
            let limit=args.get(3).and_then(|n|n.parse::<i64>().ok()).unwrap_or(64).clamp(1,256);
            let mut statement=connection.prepare("SELECT position FROM occurrences INDEXED BY occurrence_position WHERE mainline=1 GROUP BY position ORDER BY COUNT(*) DESC LIMIT ?").map_err(|e|e.to_string())?;
            let keys=statement.query_map([limit],|r|r.get::<_,Vec<u8>>(0)).map_err(|e|e.to_string())?.collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
            let mut reports=vec![];
            for (i,key) in keys.iter().enumerate(){
                let (id,node)=connection.query_row("SELECT game_id,node FROM occurrences WHERE position=? AND mainline=1 LIMIT 1",[key],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,usize>(1)?))).map_err(|e|e.to_string())?;
                let game=store::load_game(&db,id)?;
                let fen=game.nodes.get(node).ok_or("Indexed position not in restored game")?.fen.clone();
                if chess::position_key(&fen)?!=*key{return Err(format!("Indexed position mismatch in game {id}, node {node}"));}
                for variations in [false,true]{
                    let filters=store::Filters{collection:args[2].clone(),fen:Some(fen.clone()),variations,..Default::default()};
                    let cold=store::search(&db,&filters,Arc::new(AtomicBool::new(false)))?;
                    let warm=store::search(&db,&filters,Arc::new(AtomicBool::new(false)))?;
                    if cold.total!=warm.total||serde_json::to_value(&cold.continuations).unwrap()!=serde_json::to_value(&warm.continuations).unwrap(){return Err("Cached explorer statistics differ".into());}
                    reports.push(serde_json::json!({"fen":fen,"variations":variations,"games":cold.total,"initial_ms":cold.elapsed_ms,"cached_ms":warm.elapsed_ms,"cache_hit":warm.cache_hit}));
                }
                println!("{}",serde_json::json!({"done":i+1,"total":keys.len()}));
            }
            println!("{}",serde_json::json!({"complete":true,"positions":reports}));
        },
        Some("repair-import") if args.len()==4||args.len()==5=>{
            let db=PathBuf::from(&args[1]);store::initialize(&db)?;
            let result=store::repair_import(&db,&PathBuf::from(&args[2]),&args[3])?;
            let removed=if args.len()==5 && result.failed==0 {store::remove_export_fragments(&db,&PathBuf::from(&args[4]),&args[3])?}else{0};
            println!("{}",serde_json::json!({"repair":result,"removed_export_fragments":removed}));
        },
        Some("import") if args.len()==4=>{
            let db=PathBuf::from(&args[1]);store::initialize(&db)?;
            let result=store::import(&db,&PathBuf::from(&args[2]),&args[3],&AtomicBool::new(false),|p|eprintln!("{} games, {} imported, {} failed",p.read,p.imported,p.failed))?;
            println!("{}",serde_json::to_string_pretty(&result).unwrap());
        },
        Some("search") if args.len()>=3=>{
            let filters=store::Filters{collection:args[2].clone(),fen:Some(args.get(3).cloned().unwrap_or(chess::START_FEN.into())),..Default::default()};
            println!("{}",serde_json::to_string_pretty(&store::search(&PathBuf::from(&args[1]),&filters,Arc::new(AtomicBool::new(false)))?).unwrap());
        },
        Some("validate") if args.len()==2=>{
            let file=std::fs::File::open(&args[1]).map_err(|e|e.to_string())?;
            let mut reader=pgn_reader::Reader::new(file);let mut games=0;let mut nodes=0;
            while let Some(game)=reader.read_game(&mut chess::GameReader).map_err(|e|e.to_string())? {let game=game?;games+=1;nodes+=game.nodes.len();}
            println!("{{\"games\":{games},\"nodes\":{nodes}}}");
        },
        _=>return Err("Usage: study initialize DB | import DB PGN COLLECTION | search DB COLLECTION [FEN] | query DB FILTERS_JSON | popular-lines DB FILTERS_JSON | validate PGN".into()),
    }
    Ok(())
}
