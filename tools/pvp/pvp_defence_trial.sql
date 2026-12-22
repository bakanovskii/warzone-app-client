-- Run with psql -X -v ON_ERROR_STOP=1 -f tools/pvp/pvp_defence_trial.sql
-- Keep every raid in its assigned arm, including fallbacks and raids without a reply.
-- Assignment shares use all starts per trial and target. Win rates use official results.
-- Star averages use settled raids with a recorded star count.
WITH trials(defence_trial, first_arm, challenger) AS (
    VALUES ('thirds-v1', 'rule-based', 'siege-mix-v4-131226'),
           ('thirds-v2', 'rule-based', 'siege-g2-131226'),
           ('thirds-v3', 'siege-g15-171226', 'siege-g2-131226')
), expected AS (
    SELECT defence_trial, target, defence_ai
    FROM trials
    CROSS JOIN (VALUES ('bot'), ('player')) AS targets(target)
    CROSS JOIN LATERAL (VALUES (first_arm), ('siege-mini-v2-puct24'), (challenger)) AS arms(defence_ai)
), raids AS (
    SELECT b.defence_trial,
           CASE b.defender_is_bot WHEN true THEN 'bot' WHEN false THEN 'player' ELSE 'unknown' END AS target,
           b.defence_ai, b.battle_id, b.attacker, b.defender,
           r.won AS defence_won, d.stars, a.battle_id IS NOT NULL AS active,
           steps.replies, steps.fallbacks, steps.unexpected, steps.slowest_us
    FROM raid_replays b
    JOIN trials USING (defence_trial)
    LEFT JOIN raid_results r ON r.id = b.result_id
    LEFT JOIN raid_details d ON d.result_id = r.id
    LEFT JOIN active_raids a ON a.battle_id = b.battle_id
    CROSS JOIN LATERAL (
        SELECT count(*) AS replies,
               count(*) FILTER (WHERE s.defence_ai = 'rule-based'
                                    AND b.defence_ai <> 'rule-based') AS fallbacks,
               count(*) FILTER (WHERE s.defence_ai NOT IN (b.defence_ai, 'rule-based')) AS unexpected,
               max(s.defence_ai_micros) AS slowest_us
        FROM raid_replay_all_steps s
        WHERE s.battle_id = b.battle_id AND s.defence_ai IS NOT NULL
    ) steps
)
SELECT defence_trial, target, defence_ai,
       count(battle_id) AS assigned,
       round(100.0 * count(battle_id) / nullif(sum(count(battle_id)) OVER (PARTITION BY defence_trial, target), 0), 2) AS assigned_pct,
       count(DISTINCT attacker) AS attackers,
       count(DISTINCT defender) AS bases,
       count(defence_won) AS settled,
       count(*) FILTER (WHERE defence_won IS NULL AND active) AS in_progress,
       count(*) FILTER (WHERE defence_won IS NULL AND NOT active) AS interrupted,
       count(*) FILTER (WHERE defence_won) AS defence_wins,
       round(100 * avg(defence_won::int), 2) AS defence_win_pct,
       round(avg(stars), 3) AS avg_stars_conceded,
       count(*) FILTER (WHERE stars = 0) AS stars_0,
       count(*) FILTER (WHERE stars = 1) AS stars_1,
       count(*) FILTER (WHERE stars = 2) AS stars_2,
       count(*) FILTER (WHERE stars = 3) AS stars_3,
       count(defence_won) - count(stars) AS missing_stars,
       count(*) FILTER (WHERE replies = 0) AS no_reply_raids,
       count(*) FILTER (WHERE fallbacks > 0) AS fallback_raids,
       coalesce(sum(replies), 0) AS replies,
       coalesce(sum(fallbacks), 0) AS fallback_replies,
       coalesce(sum(unexpected), 0) AS unexpected_replies,
       round(max(slowest_us) / 1000.0, 3) AS max_reply_ms
FROM expected FULL JOIN raids USING (defence_trial, target, defence_ai)
GROUP BY defence_trial, target, defence_ai
ORDER BY defence_trial DESC, target, defence_ai;
