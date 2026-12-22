-- Pause packing on every writer before downgrading. Each call restores up
-- to 50 replays in a single transaction. Repeat until the notice reports zero.
BEGIN;
SET LOCAL lock_timeout = '500ms';
SET LOCAL statement_timeout = '30s';
DO $restore$
DECLARE
    battle RECORD;
    restored INTEGER := 0;
BEGIN
    FOR battle IN
        SELECT battle_id, packed_steps FROM raid_replays
        WHERE packed_steps IS NOT NULL ORDER BY battle_id LIMIT 50 FOR UPDATE
    LOOP
        INSERT INTO raid_replay_steps
        SELECT * FROM jsonb_populate_recordset(NULL::raid_replay_steps, battle.packed_steps);
        IF battle.packed_steps IS DISTINCT FROM (
            SELECT jsonb_agg(s ORDER BY s.revision)
            FROM raid_replay_steps s WHERE s.battle_id = battle.battle_id
        ) THEN
            RAISE EXCEPTION 'Cannot restore replay % without loss', battle.battle_id;
        END IF;
        UPDATE raid_replays SET packed_steps = NULL WHERE battle_id = battle.battle_id;
        restored := restored + 1;
    END LOOP;
    RAISE NOTICE 'Restored % battles', restored;
END
$restore$;
COMMIT;
