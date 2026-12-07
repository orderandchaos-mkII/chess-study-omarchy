CREATE TABLE IF NOT EXISTS games (
 id INTEGER PRIMARY KEY,collection TEXT NOT NULL,fingerprint BLOB NOT NULL,
 white TEXT NOT NULL,black TEXT NOT NULL,white_key TEXT NOT NULL,black_key TEXT NOT NULL,
 event TEXT NOT NULL,date TEXT NOT NULL,eco TEXT NOT NULL,white_elo INTEGER,black_elo INTEGER,
 result TEXT NOT NULL,plies INTEGER NOT NULL,annotations TEXT NOT NULL,pgn TEXT NOT NULL,source_record INTEGER,
 UNIQUE(collection,fingerprint)
);
CREATE INDEX IF NOT EXISTS game_white ON games(collection,white_key,date,eco);
CREATE INDEX IF NOT EXISTS game_black ON games(collection,black_key,date,eco);
CREATE INDEX IF NOT EXISTS game_eco ON games(collection,eco,date);
CREATE INDEX IF NOT EXISTS game_date ON games(collection,date DESC,id DESC);
CREATE INDEX IF NOT EXISTS game_summary ON games(id,collection,date,result,white,black,event,eco,white_elo,black_elo,plies,white_key,black_key);
CREATE TABLE IF NOT EXISTS occurrences (
 game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,node INTEGER NOT NULL,
 parent INTEGER,position BLOB NOT NULL,mainline INTEGER NOT NULL,PRIMARY KEY(game_id,node)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS occurrence_position ON occurrences(position,mainline,game_id,node);
CREATE TABLE IF NOT EXISTS continuations (
 game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,node INTEGER NOT NULL,
 child INTEGER NOT NULL,uci TEXT NOT NULL,mainline INTEGER NOT NULL,PRIMARY KEY(game_id,child)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS continuation_node ON continuations(game_id,node,mainline,uci);
CREATE TABLE IF NOT EXISTS chapters(id INTEGER PRIMARY KEY,title TEXT NOT NULL,side TEXT NOT NULL,revision INTEGER NOT NULL,pgn TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS reviews(id TEXT PRIMARY KEY,data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS settings(name TEXT PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS databases(name TEXT PRIMARY KEY,game_count INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS explorer_summaries(collection TEXT NOT NULL,position BLOB NOT NULL,variations INTEGER NOT NULL,game_count INTEGER NOT NULL,data TEXT NOT NULL,PRIMARY KEY(collection,position,variations)) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS database_game_added AFTER INSERT ON games BEGIN
 INSERT INTO databases(name,game_count) VALUES(NEW.collection,1) ON CONFLICT(name) DO UPDATE SET game_count=game_count+1;
END;
CREATE TRIGGER IF NOT EXISTS database_game_removed AFTER DELETE ON games BEGIN
 UPDATE databases SET game_count=game_count-1 WHERE name=OLD.collection;
 DELETE FROM explorer_summaries WHERE collection=OLD.collection;
 DELETE FROM filtered_summaries WHERE collection=OLD.collection;
END;
CREATE TRIGGER IF NOT EXISTS database_game_moved AFTER UPDATE OF collection ON games WHEN NEW.collection<>OLD.collection BEGIN
 UPDATE databases SET game_count=game_count-1 WHERE name=OLD.collection;
 INSERT INTO databases(name,game_count) VALUES(NEW.collection,1) ON CONFLICT(name) DO UPDATE SET game_count=game_count+1;
END;
CREATE TABLE IF NOT EXISTS game_time_controls (
 game_id INTEGER PRIMARY KEY REFERENCES games(id) ON DELETE CASCADE,
 category TEXT NOT NULL,source TEXT NOT NULL,time_control TEXT,event_time_control TEXT,
 collection TEXT NOT NULL DEFAULT '',date TEXT NOT NULL DEFAULT '',result TEXT NOT NULL DEFAULT '*'
);
CREATE INDEX IF NOT EXISTS game_time_category ON game_time_controls(category,game_id);
CREATE TABLE IF NOT EXISTS filtered_summaries(collection TEXT NOT NULL,filter TEXT NOT NULL,game_count INTEGER NOT NULL,data TEXT NOT NULL,PRIMARY KEY(collection,filter));
CREATE TABLE IF NOT EXISTS chesscom_accounts (
 id INTEGER PRIMARY KEY,username TEXT NOT NULL UNIQUE,collection TEXT NOT NULL,
 connected INTEGER NOT NULL DEFAULT 1,profile TEXT NOT NULL,stats TEXT,
 last_sync INTEGER,last_error TEXT
);
CREATE TABLE IF NOT EXISTS chesscom_archives (
 account INTEGER NOT NULL REFERENCES chesscom_accounts(id),month TEXT NOT NULL,
 etag TEXT,modified TEXT,checked INTEGER NOT NULL,complete INTEGER NOT NULL,issues TEXT NOT NULL,
 PRIMARY KEY(account,month)
);
CREATE TABLE IF NOT EXISTS chesscom_games (
 account INTEGER NOT NULL REFERENCES chesscom_accounts(id),url TEXT NOT NULL,
 game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
 ended INTEGER NOT NULL,time_class TEXT NOT NULL,rated INTEGER NOT NULL,side TEXT NOT NULL,
 opponent TEXT NOT NULL,rating INTEGER,opponent_rating INTEGER,outcome TEXT NOT NULL,
 termination TEXT NOT NULL,opening TEXT NOT NULL,accuracy REAL,raw TEXT NOT NULL,
 PRIMARY KEY(account,url)
);
CREATE INDEX IF NOT EXISTS chesscom_games_date ON chesscom_games(account,ended DESC,game_id DESC);
CREATE INDEX IF NOT EXISTS chesscom_games_speed ON chesscom_games(account,time_class,ended DESC,game_id DESC);
CREATE TABLE IF NOT EXISTS chesscom_snapshots (
 account INTEGER NOT NULL REFERENCES chesscom_accounts(id),recorded INTEGER NOT NULL,stats TEXT NOT NULL,
 PRIMARY KEY(account,recorded)
);
CREATE TABLE IF NOT EXISTS game_analyses (
 game_id INTEGER PRIMARY KEY REFERENCES games(id) ON DELETE CASCADE,
 engine TEXT NOT NULL,nodes INTEGER NOT NULL,version INTEGER NOT NULL,summary TEXT NOT NULL,data TEXT NOT NULL,updated INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS personal_analysis_summary ON game_analyses(game_id,summary);
CREATE TABLE IF NOT EXISTS scout_reports (
 id INTEGER PRIMARY KEY,account INTEGER NOT NULL REFERENCES chesscom_accounts(id),
 created INTEGER NOT NULL,data TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS scout_account_created ON scout_reports(account,created DESC,id DESC);
PRAGMA user_version=10;
