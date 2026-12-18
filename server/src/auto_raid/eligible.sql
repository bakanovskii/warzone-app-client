-- The first pass finds one pair. Reuse exactly the same predicates against
-- that pair under both account locks immediately before committing a result.
SELECT d.account_id, a.account_id, d.xmin::text, a.xmin::text, d.base_level,
       coalesce(n.nickname, 'Командир ' || substr(u.base_code,1,4))
FROM game_profiles d
JOIN accounts u ON u.id=d.account_id
LEFT JOIN account_nicknames n ON n.account_id=d.account_id
JOIN player_presence p ON p.account_id=d.account_id
JOIN pvp_bots b ON b.level=d.base_level AND b.enabled
JOIN game_profiles a ON a.account_id=b.account_id AND a.base_level=d.base_level
WHERE d.scene_seed=$1 AND a.scene_seed=$1 AND d.base_level BETWEEN 5 AND 40
  AND ($5::text IS NULL OR d.account_id=$5)
  AND ($6::text IS NULL OR a.account_id=$6)
  AND NOT EXISTS (SELECT 1 FROM pvp_bots WHERE account_id=d.account_id)
  -- Presence only filters inactive accounts. Online players are eligible.
  AND p.expires_ms > $2::bigint-604800000
  -- A creation date has day precision. Leave a full day for new accounts.
  AND (d.profile_created_on IS NULL OR d.profile_created_on <
       (to_timestamp($2::bigint/1000.0) AT TIME ZONE 'Europe/Moscow')::date-1)
  AND d.truce_until <= $2::bigint/1000 AND a.truce_until <= $2::bigint/1000
  -- Keep the indexed 24-hour bound. Only bots block the full day. A human
  -- attack blocks for 16 hours from its start and again from settlement.
  AND NOT EXISTS (SELECT 1 FROM raid_cooldowns c
                  WHERE c.defender=d.account_id AND c.started_ms>$3
                    AND (c.started_ms>$7 OR EXISTS (
                        SELECT 1 FROM pvp_bots bot WHERE bot.account_id=c.attacker)))
  AND NOT EXISTS (SELECT 1 FROM raid_results r
                  WHERE r.defender=d.account_id AND r.finished>$3
                    AND NOT r.recovery AND NOT r.shielded
                    AND (r.finished>$7 OR EXISTS (
                        SELECT 1 FROM pvp_bots bot WHERE bot.account_id=r.attacker)))
  AND NOT EXISTS (SELECT 1 FROM active_raids r WHERE r.attacker IN (d.account_id,a.account_id)
                  OR (r.defender IN (d.account_id,a.account_id) AND r.battle_id IS NOT NULL
                      AND r.protected_until_ms>$2))
ORDER BY d.account_id <= $4, d.account_id, hashtextextended(a.account_id,$2::bigint)
LIMIT 1
