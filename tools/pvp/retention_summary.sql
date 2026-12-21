-- psql -X -v days=60 < tools/pvp/retention_summary.sql
-- Pool players across complete cohorts. Each age has its own denominator.
\set ON_ERROR_STOP on
\if :{?days}
\else
\set days 60
\endif

BEGIN READ ONLY;
SET LOCAL TIME ZONE 'Europe/Moscow';
SET LOCAL statement_timeout = '30s';
SET LOCAL lock_timeout = '2s';

WITH bounds AS (
    SELECT current_date AS today, started_at::date + 1 AS first_full_day,
           least(365, :'days'::int) AS days
    FROM player_activity_start
), cohorts AS (
    -- Check earlier visits before filtering the first play to the report range.
    SELECT a.account_id, a.active_day AS first_day
    FROM bounds b
    JOIN player_active_days a
      ON a.active_day >= greatest(b.first_full_day, b.today - b.days)
     AND a.active_day < b.today - 1
    JOIN game_profiles g ON g.account_id = a.account_id
    WHERE g.profile_created_on IS NOT NULL
      AND NOT EXISTS (SELECT FROM player_active_days earlier
                      WHERE earlier.account_id = a.account_id
                        AND earlier.active_day < a.active_day)
      AND NOT EXISTS (SELECT FROM pvp_bots bot WHERE bot.account_id = a.account_id)
)
SELECT 'D' || n AS age_day,
       min(c.first_day) AS first_cohort_msk,
       max(c.first_day) AS last_cohort_msk,
       count(c.account_id) AS eligible_players,
       count(r.account_id) AS returned_players,
       round(100.0 * count(r.account_id) / nullif(count(c.account_id), 0), 1) AS return_pct,
       CASE WHEN b.days <= n THEN 'increase days to ' || (n + 1)
            WHEN b.today <= b.first_full_day + n
                THEN 'first full result from ' || to_char(b.first_full_day + n + 1, 'YYYY-MM-DD')
            WHEN count(c.account_id) = 0 THEN 'no eligible players'
            ELSE 'measured' END AS status
FROM bounds b
CROSS JOIN (VALUES (1), (3), (7), (14), (30)) AS ages(n)
LEFT JOIN cohorts c ON c.first_day + n < b.today
LEFT JOIN player_active_days r ON r.account_id = c.account_id
                              AND r.active_day = c.first_day + n
GROUP BY n, b.days, b.today, b.first_full_day
ORDER BY n;
COMMIT;
