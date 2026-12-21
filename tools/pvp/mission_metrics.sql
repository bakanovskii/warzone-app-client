-- psql -X -v days=60 < tools/pvp/mission_metrics.sql
-- Calendar days in Moscow. Counts are aggregate and limited to completed days.
\set ON_ERROR_STOP on
\if :{?days}
\else
\set days 60
\endif

BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;
SET LOCAL TIME ZONE 'Europe/Moscow';
SET LOCAL statement_timeout = '30s';
SET LOCAL lock_timeout = '2s';

\echo Assignment day. A queued mission becomes actionable only when it reaches the front.
SELECT issued_on AS day_msk,
       count(*) FILTER (WHERE NOT queued) AS direct,
       count(*) FILTER (WHERE queued) AS banked,
       count(*) FILTER (WHERE queued AND active_on < current_date) AS promoted,
       count(*) FILTER (WHERE queued AND (active_on IS NULL OR active_on >= current_date)) AS waiting
FROM daily_mission_activity
WHERE issued_on >= current_date - least(365, :'days'::int)
  AND issued_on < current_date
GROUP BY issued_on ORDER BY issued_on DESC;

\echo Activation day. These are counts of missions through yesterday. Older groups have had more time.
SELECT active_on AS day_msk, count(*) AS active, count(DISTINCT account_id) AS players,
       count(*) FILTER (WHERE opened_on < current_date) AS opened,
       count(*) FILTER (WHERE played_on < current_date) AS fought,
       count(*) FILTER (WHERE played_on < current_date AND
                       (opened_on IS NULL OR opened_on >= current_date)) AS fought_unopened,
       count(*) FILTER (WHERE completed_on < current_date) AS completed,
       count(*) FILTER (WHERE claimed_on < current_date AND NOT auto_claimed) AS manual,
       count(*) FILTER (WHERE claimed_on < current_date AND auto_claimed) AS automatic
FROM daily_mission_activity
WHERE active_on >= current_date - least(365, :'days'::int)
  AND active_on < current_date
GROUP BY active_on ORDER BY active_on DESC;

\echo D1 by first activation per player. Groups use only visits on the activation day.
-- Passive profile reads can issue a mission without entering the game.
-- Require measured activity on the first activation date for the D1 denominator.
WITH first_day AS (
    SELECT account_id, min(active_on) AS day
    FROM daily_mission_activity WHERE active_on IS NOT NULL
    GROUP BY account_id
    HAVING min(active_on) >= current_date - least(365, :'days'::int)
       AND min(active_on) + 1 < current_date
), visits AS (
    SELECT f.day, f.account_id,
           bool_or(m.opened_on = f.day) IS TRUE AS opened
    FROM first_day f JOIN daily_mission_activity m
      ON m.account_id = f.account_id AND m.active_on = f.day
    JOIN player_active_days a ON a.account_id = f.account_id AND a.active_day = f.day
    GROUP BY f.day, f.account_id
)
SELECT coalesce(v.opened::text,'ALL') AS opened_on_day_0, count(*) AS eligible_players,
       count(a.account_id) AS returned_players,
       round(100.0 * count(a.account_id) / nullif(count(*),0),1) AS d1_pct
FROM visits v LEFT JOIN player_active_days a
  ON a.account_id = v.account_id AND a.active_day = v.day + 1
GROUP BY ROLLUP(v.opened) ORDER BY v.opened NULLS LAST;
COMMIT;
