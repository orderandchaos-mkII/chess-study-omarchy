ALTER TABLE gym_attempts ADD COLUMN replay_of INTEGER REFERENCES gym_attempts(id) ON DELETE CASCADE;
DROP INDEX gym_one_pending;
CREATE UNIQUE INDEX gym_one_pending ON gym_attempts(owner,mode)
 WHERE replay_of IS NULL AND state IN ('preparing','choosing','checking','failed');
CREATE UNIQUE INDEX gym_pending_replay ON gym_attempts(replay_of)
 WHERE replay_of IS NOT NULL AND state IN ('preparing','choosing','checking','failed');
