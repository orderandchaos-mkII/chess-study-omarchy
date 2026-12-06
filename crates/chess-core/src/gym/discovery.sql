CREATE TABLE IF NOT EXISTS gym_scans (
 owner INTEGER PRIMARY KEY, generation TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('searching','complete','failed')),
 sources TEXT NOT NULL, done INTEGER NOT NULL DEFAULT 0,
 saved INTEGER NOT NULL DEFAULT 0, error TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS gym_tactic_sources (
 owner INTEGER NOT NULL, source_key TEXT NOT NULL, revision TEXT NOT NULL,
 engine TEXT NOT NULL DEFAULT '',
 PRIMARY KEY(owner,source_key)
);
