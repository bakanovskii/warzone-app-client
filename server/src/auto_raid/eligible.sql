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
WHERE d.scene_seed=$1 AND a.scene_seed=$1 AND d.base_level BETWEEN $8 AND $9
  AND ($5::text IS NULL OR d.account_id=$5)
  AND ($6::text IS NULL OR a.account_id=$6)
  AND NOT EXISTS (SELECT 1 FROM pvp_bots WHERE account_id=d.account_id)
  -- Presence only filters inactive accounts. Online players are eligible.
  AND p.expires_ms > $10::bigint
  -- A creation date has day precision. Count only full days for new accounts.
  AND (d.profile_created_on IS NULL OR d.profile_created_on <
       (to_timestamp($2::bigint/1000.0) AT TIME ZONE 'Europe/Moscow')::date-$11::integer)
  AND d.truce_until <= $2::bigint/1000 AND a.truce_until <= $2::bigint/1000
  -- Bound both index scans by the longest bot cooldown. The defender and the
  -- last event time fix the extra wait across polls, candidate bots and retries.
  -- Automated raids record their start and settlement at the same instant.
  AND NOT EXISTS (
    SELECT 1 FROM (
      SELECT c.attacker, c.started_ms AS at_ms FROM raid_cooldowns c
      WHERE c.defender=d.account_id AND c.started_ms>$3::bigint-$12::bigint
      UNION ALL
      SELECT r.attacker, r.finished FROM raid_results r
      WHERE r.defender=d.account_id AND r.finished>$3::bigint-$12::bigint
        AND NOT r.recovery AND NOT r.shielded
    ) recent
    WHERE recent.at_ms>$7 OR (
      recent.at_ms>$3-abs(hashtextextended(d.account_id,recent.at_ms) % ($12+1))
      AND EXISTS (SELECT 1 FROM pvp_bots bot WHERE bot.account_id=recent.attacker)
    )
  )
  AND NOT EXISTS (SELECT 1 FROM active_raids r WHERE r.attacker IN (d.account_id,a.account_id)
                  OR (r.defender IN (d.account_id,a.account_id) AND r.battle_id IS NOT NULL
                      AND r.protected_until_ms>$2))
ORDER BY d.account_id <= $4, d.account_id, hashtextextended(a.account_id,$2::bigint)
LIMIT 1
