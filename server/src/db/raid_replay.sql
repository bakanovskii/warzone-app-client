-- Applied inside the schema initialization transaction. Only Start allocates an ID.
CREATE TABLE IF NOT EXISTS raid_replays (
    battle_id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    attacker TEXT NOT NULL REFERENCES accounts(id),
    defender TEXT NOT NULL REFERENCES accounts(id),
    started_ms BIGINT NOT NULL,
    format_version INTEGER NOT NULL,
    rules_version TEXT NOT NULL,
    scene_seed TEXT NOT NULL,
    mission JSONB NOT NULL,
    deployment JSONB NOT NULL,
    result_id BIGINT UNIQUE REFERENCES raid_results(id),
    attacker_honor_delta BIGINT,
    CHECK ((result_id IS NULL) = (attacker_honor_delta IS NULL))
);
ALTER TABLE active_raids ADD COLUMN IF NOT EXISTS defence_ai_memory JSONB;
ALTER TABLE active_raids ADD COLUMN IF NOT EXISTS defence_ai TEXT;
ALTER TABLE active_raids ADD COLUMN IF NOT EXISTS battle_id BIGINT REFERENCES raid_replays(battle_id);
ALTER TABLE raid_replays ADD COLUMN IF NOT EXISTS defence_ai TEXT NOT NULL DEFAULT 'rule-based';
ALTER TABLE raid_replays ADD COLUMN IF NOT EXISTS attacker_ai TEXT;
ALTER TABLE raid_replays ADD COLUMN IF NOT EXISTS defence_ai_memory JSONB;
ALTER TABLE raid_replays ADD COLUMN IF NOT EXISTS defence_trial TEXT;
ALTER TABLE raid_replays ADD COLUMN IF NOT EXISTS defender_is_bot BOOLEAN;
CREATE UNIQUE INDEX IF NOT EXISTS active_raids_battle_id ON active_raids(battle_id) WHERE battle_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS raid_replay_steps (
    battle_id BIGINT NOT NULL REFERENCES raid_replays(battle_id),
    revision BIGINT NOT NULL,
    committed_ms BIGINT NOT NULL,
    rules_version TEXT NOT NULL,
    command JSONB NOT NULL,
    events JSONB NOT NULL,
    battle_delta JSONB,
    PRIMARY KEY (battle_id, revision)
);
ALTER TABLE raid_replay_steps ADD COLUMN IF NOT EXISTS defence_ai TEXT;
ALTER TABLE raid_replay_steps ADD COLUMN IF NOT EXISTS defence_ai_micros BIGINT;

-- Negative IDs use the existing result sequence for historical summaries.
-- An absent detail row means the star count is unknown.
CREATE OR REPLACE VIEW raid_battle_history AS
SELECT b.battle_id, b.attacker, b.defender, b.started_ms,
       CASE WHEN r.id IS NOT NULL THEN 'complete'
            WHEN a.battle_id IS NOT NULL THEN 'in_progress' ELSE 'interrupted' END AS replay_status,
       b.result_id, r.finished AS finished_ms, NOT r.won AS attacker_won, d.stars,
       b.attacker_honor_delta, r.honor AS defender_honor_delta
FROM raid_replays b
LEFT JOIN active_raids a ON a.battle_id=b.battle_id
LEFT JOIN raid_results r ON r.id=b.result_id
LEFT JOIN raid_details d ON d.result_id=r.id
UNION ALL
SELECT -r.id, r.attacker, r.defender, NULL, 'result_only', r.id, r.finished,
       NOT r.won, d.stars, NULL, r.honor
FROM raid_results r
LEFT JOIN raid_details d ON d.result_id=r.id
WHERE NOT EXISTS (SELECT 1 FROM raid_replays b WHERE b.result_id=r.id);
REVOKE ALL ON raid_replays, raid_replay_steps, raid_battle_history FROM PUBLIC;

CREATE OR REPLACE VIEW raid_battle_ai_history AS
SELECT h.*, b.defence_ai
FROM raid_battle_history h
LEFT JOIN raid_replays b ON b.battle_id = h.battle_id;
REVOKE ALL ON raid_battle_ai_history FROM PUBLIC;
