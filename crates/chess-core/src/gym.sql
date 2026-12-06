CREATE TABLE IF NOT EXISTS gym_sources (
 owner INTEGER NOT NULL, source_key TEXT NOT NULL, revision TEXT NOT NULL,
 PRIMARY KEY(owner,source_key)
);
CREATE TABLE IF NOT EXISTS gym_cards (
 id INTEGER PRIMARY KEY, owner INTEGER NOT NULL, source_key TEXT NOT NULL,
 node INTEGER NOT NULL, tactical INTEGER NOT NULL, avoidance INTEGER NOT NULL, active INTEGER NOT NULL DEFAULT 1,
 data TEXT NOT NULL, UNIQUE(owner,source_key,node)
);
CREATE INDEX IF NOT EXISTS gym_card_pool ON gym_cards(owner,active,tactical);
CREATE TABLE IF NOT EXISTS gym_attempts (
 id INTEGER PRIMARY KEY, owner INTEGER NOT NULL,
 card INTEGER NOT NULL REFERENCES gym_cards(id) ON DELETE CASCADE,
 mode TEXT NOT NULL CHECK(mode IN ('tactics','avoidance')),
 state TEXT NOT NULL DEFAULT 'choosing' CHECK(state IN ('preparing','choosing','checking','complete','failed','unavailable')),
 data TEXT NOT NULL, cursor INTEGER NOT NULL DEFAULT 0, uci TEXT NOT NULL DEFAULT '', feedback TEXT,
 created INTEGER NOT NULL, completed INTEGER, error TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS gym_attempt_progress ON gym_attempts(owner,mode,card,completed);
CREATE UNIQUE INDEX IF NOT EXISTS gym_one_pending ON gym_attempts(owner,mode) WHERE state IN ('preparing','choosing','checking','failed');
