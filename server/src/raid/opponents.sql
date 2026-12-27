-- Only the shortlisted accounts need their display names. A scalar lookup
-- lets PostgreSQL evaluate it after ranking instead of joining every profile.
-- $10 restricts to unvisited targets. Only the nearby pass combines new targets
-- with revisits. Keep the distant shuffle first so it can be sorted before
-- the joins when $11 selects a side.
SELECT g.account_id,
       (SELECT {NAME} FROM accounts a
        LEFT JOIN account_nicknames n ON n.account_id=a.id WHERE a.id=g.account_id),
       b.account_id IS NOT NULL, g.xmin::text::bigint, g.defence_snapshot IS NOT NULL
FROM game_profiles g
LEFT JOIN pvp_bots b ON b.account_id=g.account_id
LEFT JOIN opponent_visits v ON v.attacker=$1 AND v.defender=g.account_id
WHERE g.account_id<>$1
  AND g.base_level>=greatest({MIN_LEVEL},$2::bigint-$8::bigint)
  AND g.base_level<=$2::bigint+$8::bigint
  AND (b.account_id IS NULL OR b.enabled)
  AND ($4::text IS NULL OR g.account_id<>$4) AND g.scene_seed=$5
  AND g.truce_until<=$6::bigint/1000
  AND NOT(g.account_id=ANY($9::text[]))
  AND (NOT $10::boolean OR v.attacker IS NULL)
  AND ($11::bigint=0 OR ($11>0 AND g.base_level>=$2+{FAR}) OR ($11<0 AND g.base_level<=$2-{FAR}))
  AND (b.account_id IS NOT NULL OR NOT EXISTS(
    SELECT 1 FROM active_raids r WHERE r.protected_until_ms>$6
       AND r.defender=g.account_id AND r.battle_id IS NOT NULL))
  AND NOT EXISTS(SELECT 1 FROM raid_cooldowns c WHERE c.attacker=$1 AND c.defender=g.account_id AND c.started_ms>$7)
ORDER BY CASE WHEN $11<>0 THEN md5(g.account_id||$1||$12::bigint::text) END,
    CASE WHEN {PREFER_UNSEEN} AND $8={NEAR} THEN v.attacker IS NOT NULL END,
    CASE WHEN $11=0 AND ($10 OR ($8={NEAR} AND (NOT {PREFER_UNSEEN} OR v.attacker IS NULL))) THEN abs(g.base_level-$2) END,
    CASE WHEN {PREFER_HUMANS} AND ($10 OR ($8={NEAR} AND (NOT {PREFER_UNSEEN} OR v.attacker IS NULL))) THEN b.account_id IS NOT NULL END,
    coalesce(v.last_seen,0),abs(g.base_level-$2),abs(g.base_honor-$3),g.account_id
-- The combined nearby pass replaces three shortlists. Preserve its search
-- depth when high-ranked profiles have no usable HQ or a locked wallet.
LIMIT CASE WHEN $8={NEAR} AND NOT $10 THEN 48 ELSE 16 END
