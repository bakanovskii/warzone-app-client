-- psql -v days=90 < tools/pvp/retention.sql
-- Moscow calendar days, excluding today by default. The first collection day is partial.
-- DAU/WAU/MAU count distinct active profiles over trailing 1/7/30 days.
-- Dn is the percent returning exactly n days after first active use of a
-- new profile. NULL means incomplete coverage, no cohort, or not mature.
-- Legacy profiles count towards activity only. No raw identifiers are shown.
-- With -v weekly=1, show complete Mon-Sun cohorts with activity as of Sunday.
\set ON_ERROR_STOP on
\if :{?days}
\else
\set days 60
\endif
-- Include today in the requested daily window. Dn still uses closed days.
\if :{?include_today}
\else
\set include_today 0
\endif
\if :{?weekly}
\else
\set weekly 0
\endif

WITH bounds AS (
    SELECT (now() AT TIME ZONE 'Europe/Moscow')::date AS today,
           (started_at AT TIME ZONE 'Europe/Moscow')::date AS since,
           least(365, :'days'::integer) AS days,
           CASE WHEN :'include_today'::boolean AND NOT :'weekly'::boolean
                THEN 0 ELSE 1 END AS first_offset
    FROM player_activity_start
), calendar AS (
    SELECT b.today - i AS day, b.today, b.since
    FROM bounds b
    CROSS JOIN LATERAL generate_series(b.first_offset, least(b.days - 1 + b.first_offset, b.today - b.since)) i
), first_days AS (
    -- Find the true first active day before restricting the displayed dates.
    -- A passive profile fetch may have created the save before it was played.
    SELECT g.account_id, first_day.day
    FROM game_profiles g
    CROSS JOIN LATERAL (
        SELECT active_day AS day FROM player_active_days a
        WHERE a.account_id = g.account_id
        ORDER BY active_day LIMIT 1
    ) first_day
    WHERE g.profile_created_on IS NOT NULL
), cohorts AS (
    SELECT f.day, count(DISTINCT f.account_id) AS size,
           count(*) FILTER (WHERE a.active_day = f.day + 1) AS d1,
           count(*) FILTER (WHERE a.active_day = f.day + 3) AS d3,
           count(*) FILTER (WHERE a.active_day = f.day + 7) AS d7,
           count(*) FILTER (WHERE a.active_day = f.day + 14) AS d14,
           count(*) FILTER (WHERE a.active_day = f.day + 30) AS d30
    FROM first_days f
    JOIN calendar c ON c.day = f.day
    JOIN player_active_days a ON a.account_id = f.account_id
                             AND a.active_day BETWEEN f.day AND f.day + 30
    GROUP BY f.day
), periods AS (
    -- Pool counts before rounding. Only show Dn once everyone has had n days.
    SELECT max(c.day) AS day, c.today, c.since, sum(r.size) AS size,
           sum(r.d1) AS d1, sum(r.d3) AS d3, sum(r.d7) AS d7,
           sum(r.d14) AS d14, sum(r.d30) AS d30
    FROM calendar c LEFT JOIN cohorts r ON r.day = c.day
    GROUP BY c.today, c.since,
             CASE WHEN :'weekly'::boolean THEN date_trunc('week', c.day::timestamp)::date ELSE c.day END
    HAVING NOT :'weekly'::boolean OR (count(*) = 7 AND min(c.day) > c.since)
)
SELECT c.day AS day_msk, c.day IN (c.since, c.today) AS partial_day, activity.dau,
       CASE WHEN c.day - 6 > c.since THEN activity.wau END AS wau,
       CASE WHEN c.day - 29 > c.since THEN activity.mau END AS mau,
       coalesce(c.size, 0)::bigint AS new_players,
       CASE WHEN c.day + 1 < c.today THEN round(100.0*c.d1/c.size, 1) END AS d1_pct,
       CASE WHEN c.day + 3 < c.today THEN round(100.0*c.d3/c.size, 1) END AS d3_pct,
       CASE WHEN c.day + 7 < c.today THEN round(100.0*c.d7/c.size, 1) END AS d7_pct,
       CASE WHEN c.day + 14 < c.today THEN round(100.0*c.d14/c.size, 1) END AS d14_pct,
       CASE WHEN c.day + 30 < c.today THEN round(100.0*c.d30/c.size, 1) END AS d30_pct
FROM periods c
CROSS JOIN LATERAL (
    SELECT count(*) FILTER (WHERE active_day = c.day) AS dau,
           count(DISTINCT account_id) FILTER (WHERE active_day >= c.day - 6) AS wau,
           count(DISTINCT account_id) AS mau
    FROM player_active_days
    WHERE active_day BETWEEN c.day - 29 AND c.day
) activity
ORDER BY c.day DESC;
