-- psql -X -v days=7 -v tactics=1 < tools/pvp/pvp_metrics.sql
-- psql -X -v days=60 -v cohorts=1 < tools/pvp/pvp_metrics.sql
-- Full Moscow calendar days by raid START. Historical result-only rows
-- have no start time and cannot be assigned to these cohorts.
\set ON_ERROR_STOP on
\if :{?days}
\else
\set days 7
\endif
\if :{?tactics}
\else
\set tactics 0
\endif
\if :{?cohorts}
\else
\set cohorts 0
\endif
\if :{?army}
\else
\set army 0
\endif

BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SET LOCAL TIME ZONE 'Europe/Moscow';
SET LOCAL statement_timeout = '30s';
SET LOCAL lock_timeout = '2s';

-- Invalid days values yield no row and make gset stop before any scans.
SELECT (extract(epoch FROM (current_date - :'days'::int)::timestamptz) * 1000)::bigint AS first_ms,
       (extract(epoch FROM current_date::timestamptz) * 1000)::bigint AS end_ms,
       floor(extract(epoch FROM now()) * 1000)::bigint AS observed_ms
WHERE :'days'::int BETWEEN 1 AND 365
\gset

\echo Daily PvP starts by human attackers (MSK). Durations include pauses. Blank rates have no denominator.
WITH days AS (
    SELECT current_date - n AS day_msk FROM generate_series(1, :'days'::int) AS n
), raids AS (
    SELECT to_timestamp(h.started_ms / 1000.0)::date AS day_msk,
           h.attacker, h.replay_status, h.attacker_won, h.stars,
           CASE WHEN h.finished_ms >= h.started_ms
                THEN (h.finished_ms - h.started_ms) / 1000.0 END AS seconds
    FROM raid_battle_history h
    WHERE h.started_ms >= :first_ms AND h.started_ms < :end_ms
      AND NOT EXISTS (SELECT FROM pvp_bots b WHERE b.account_id = h.attacker)
), daily AS (
    SELECT *, count(*) OVER (PARTITION BY day_msk, attacker) AS player_starts
    FROM raids
)
SELECT day_msk, count(DISTINCT attacker) AS attackers,
       count(DISTINCT attacker) FILTER (WHERE player_starts >= 2) AS attackers_2plus,
       count(attacker) AS starts,
       count(*) FILTER (WHERE replay_status = 'complete') AS complete,
       count(*) FILTER (WHERE replay_status = 'in_progress') AS in_progress,
       count(*) FILTER (WHERE replay_status = 'interrupted') AS interrupted,
       round(100 * avg(attacker_won::int), 1) AS win_pct,
       count(stars) AS scored, round(avg(stars), 2) AS avg_stars,
       round(100 * avg((stars = 3)::int), 1) AS three_star_pct,
       round(percentile_cont(0.5) WITHIN GROUP (ORDER BY seconds)) AS median_s,
       round(percentile_cont(0.9) WITHIN GROUP (ORDER BY seconds)) AS p90_s
FROM days LEFT JOIN daily USING (day_msk)
GROUP BY day_msk ORDER BY day_msk;

\echo Next raid start after settlement. Each completed raid with a fully observed window counts once.
-- Include starts today when looking forward, then restrict the index raids.
WITH ordered AS (
    SELECT attacker, started_ms, finished_ms, attacker_won,
           lead(started_ms) OVER (PARTITION BY attacker ORDER BY started_ms, battle_id) AS next_ms
    FROM raid_battle_history h
    WHERE h.started_ms >= :first_ms AND h.started_ms <= :observed_ms
      AND NOT EXISTS (SELECT FROM pvp_bots b WHERE b.account_id = h.attacker)
), outcomes AS (
    SELECT CASE WHEN attacker_won THEN 'win' ELSE 'loss' END AS outcome,
           attacker, minutes, coalesce(next_ms - finished_ms BETWEEN 0 AND minutes * 60000, false) AS repeated
    FROM ordered CROSS JOIN (VALUES (30), (1440)) AS windows(minutes)
    WHERE started_ms < :end_ms AND finished_ms >= started_ms
      AND finished_ms <= :observed_ms - minutes * 60000
)
SELECT outcome, minutes AS window_min, count(DISTINCT attacker) AS attackers,
       count(*) AS eligible_raids, count(*) FILTER (WHERE repeated) AS repeated_raids,
       round(100 * avg(repeated::int), 1) AS repeat_pct
FROM outcomes GROUP BY outcome, minutes ORDER BY minutes, outcome;

\if :cohorts
\echo Exact-day PvP return by first observed raid start. Only mature cells. ALL pools eligible players per age.
-- Compute the first known start over all history BEFORE filtering cohorts.
-- Historic battles without a start timestamp cannot establish this date.
WITH played AS MATERIALIZED (
    SELECT DISTINCT r.attacker, to_timestamp(r.started_ms / 1000.0)::date AS day_msk
    FROM raid_replays r
    WHERE r.started_ms < :end_ms
      AND NOT EXISTS (SELECT FROM pvp_bots b WHERE b.account_id = r.attacker)
), cohorts AS (
    SELECT attacker, min(day_msk) AS first_day
    FROM played GROUP BY attacker
    HAVING min(day_msk) >= current_date - :'days'::int
), eligible AS (
    SELECT attacker, first_day, age, first_day + age AS day_msk
    FROM cohorts CROSS JOIN (VALUES (1), (3), (7), (14), (30)) AS ages(age)
    WHERE first_day + age < current_date
)
SELECT coalesce(first_day::text, 'ALL') AS first_raid_msk, 'D' || age AS age_day,
       count(*) AS eligible_players, count(p.attacker) AS returned_players,
       round(100.0 * count(p.attacker) / count(*), 1) AS pvp_return_pct
FROM eligible LEFT JOIN played p USING (attacker, day_msk)
GROUP BY age, ROLLUP(first_day) ORDER BY first_day NULLS LAST, age;
\endif

\if :tactics
\echo Completed raids with tactical orders. AttackAll and Skip take turns but identify no individual actor.
-- Only command JSON is needed. No deployment, event or delta decoding.
WITH orders AS (
    SELECT s.battle_id, s.revision, s.command ? 'Move' AS moved,
           s.command = '"Skip"'::jsonb AS skipped, s.command ? 'AttackAll' AS volley,
           coalesce(s.command #>> '{Move,0}', s.command #>> '{Attack,0}',
                    s.command #>> '{AttackFrom,0}') AS actor
    FROM raid_replays r JOIN raid_replay_all_steps s USING (battle_id)
    WHERE r.started_ms >= :first_ms AND r.started_ms < :end_ms
      AND r.result_id IS NOT NULL
      AND NOT EXISTS (SELECT FROM pvp_bots b WHERE b.account_id = r.attacker)
      AND s.command ?| ARRAY['Move','Attack','AttackFrom','AttackAll','Skip']
), ranked AS (
    SELECT *, row_number() OVER (PARTITION BY battle_id ORDER BY revision) AS turn,
           count(*) OVER (PARTITION BY battle_id, actor) AS actor_orders
    FROM orders
), battles AS (
    SELECT battle_id, count(*) AS turns,
           count(*) FILTER (WHERE moved) AS moves, count(*) FILTER (WHERE skipped) AS skips,
           count(*) FILTER (WHERE volley) AS volleys, count(actor) AS direct,
           count(DISTINCT actor) FILTER (WHERE turn <= 5) AS distinct_first5,
           max(actor_orders) FILTER (WHERE actor IS NOT NULL) AS busiest
    FROM ranked GROUP BY battle_id
)
SELECT count(*) AS raids, round(avg(turns), 2) AS avg_turns,
       round(100 * sum(moves) / nullif(sum(turns), 0), 1) AS move_pct,
       round(100 * sum(skips) / nullif(sum(turns), 0), 1) AS skip_pct,
       round(100 * sum(volleys) / nullif(sum(turns), 0), 1) AS attack_all_pct,
       count(*) FILTER (WHERE turns >= 5) AS raids_5plus,
       round(avg(distinct_first5) FILTER (WHERE turns >= 5), 2) AS avg_units_first5,
       count(*) FILTER (WHERE direct > 0) AS raids_with_direct,
       round(avg(100.0 * busiest / nullif(direct, 0)), 1) AS avg_top_unit_pct
FROM battles;
\endif

\if :army
\echo Direct orders to deployed units by army size. Up to 300 completed raids sampled by battle ID.
-- Limit deployment decoding. Group attacks do not identify their participants.
WITH sample AS MATERIALIZED (
    SELECT battle_id
    FROM raid_replays r
    WHERE r.started_ms >= :first_ms AND r.started_ms < :end_ms
      AND r.result_id IS NOT NULL
      AND NOT EXISTS (SELECT FROM pvp_bots b WHERE b.account_id = r.attacker)
    ORDER BY md5(battle_id::text) LIMIT 300
), deployed AS (
    SELECT battle_id, u->>'uid' AS actor
    FROM sample JOIN raid_replays USING (battle_id)
    CROSS JOIN LATERAL jsonb_array_elements(deployment->'units') u
    WHERE u->>'own' = 'true' AND u->>'profile' IS NOT NULL
), commanded AS (
    SELECT DISTINCT battle_id, coalesce(command #>> '{Move,0}', command #>> '{Attack,0}',
                                       command #>> '{AttackFrom,0}') AS actor
    FROM sample JOIN raid_replay_all_steps USING (battle_id)
    WHERE command ?| ARRAY['Move','Attack','AttackFrom']
), per_raid AS (
    SELECT battle_id, count(*) AS deployed_count, count(c.actor) AS commanded_count
    FROM deployed LEFT JOIN commanded c USING (battle_id, actor) GROUP BY battle_id
), sizes AS (
    SELECT *, CASE WHEN deployed_count < 5 THEN '1-4'
                   WHEN deployed_count < 10 THEN '5-9' ELSE '10+' END AS army_size
    FROM per_raid
)
SELECT army_size, count(*) AS raids, round(avg(deployed_count), 2) AS avg_deployed,
       round(avg(commanded_count), 2) AS avg_directly_ordered,
       round(avg(100.0 * commanded_count / deployed_count), 1) AS avg_direct_pct
FROM sizes GROUP BY army_size ORDER BY min(deployed_count);
\endif
COMMIT;
