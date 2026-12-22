-- Private offline export, one committed battle per call. No profile writes.
-- Use psql -X -qAt -v battle_id=... and protect the output like a backup.
\set ON_ERROR_STOP on
BEGIN READ ONLY;
SET LOCAL statement_timeout = '5s';
SET LOCAL lock_timeout = '250ms';
SET LOCAL TIME ZONE 'UTC';
SELECT (to_jsonb(b) - 'packed_steps' - 'pack_after_ms') || jsonb_build_object(
    'replay_status', 'complete',
    'defender_won', r.won,
    'finished_ms', r.finished,
    'stars', d.stars,
    -- Same fallback as the player-facing reader for pre-model deployments.
    -- Do not export the rest of the counterattack snapshot.
    'legacy_upgraded_guards', CASE WHEN NOT (b.deployment ? 'attacker_models')
        THEN r.counter_snapshot::jsonb #> '{opponent,upgraded_guards}' END,
    'steps', (SELECT jsonb_agg(to_jsonb(s) ORDER BY s.revision)
              FROM raid_replay_all_steps s WHERE s.battle_id = b.battle_id)
)
FROM raid_replays b
JOIN raid_results r ON r.id = b.result_id AND r.defender = b.defender AND r.attacker = b.attacker
LEFT JOIN raid_details d ON d.result_id = b.result_id
WHERE b.battle_id = :'battle_id'::bigint AND b.format_version = 1
  AND NOT EXISTS (SELECT FROM active_raids a WHERE a.battle_id = b.battle_id);
ROLLBACK;
