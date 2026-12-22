-- psql -v hours=4 shows all battles started in the last four hours.
-- Without hours, keep the all-time summary and ten most recent battles.
\if :{?hours}
SELECT floor(extract(epoch FROM now()) * 1000)::bigint
       - :'hours'::integer * 3600000::bigint AS history_since_ms
\gset
\set history_limit ALL
\else
\set history_limit 10
\endif

SELECT replay_status, count(*) AS battles
FROM raid_battle_history
\if :{?hours}
WHERE started_ms >= :history_since_ms
\endif
GROUP BY replay_status
ORDER BY replay_status;

\if :{?attacker}
\else
\set attacker ''
\endif
\if :{?defence_ai}
\else
\set defence_ai ''
\endif

WITH recent AS (
    SELECT h.battle_id,
           to_char(to_timestamp(h.started_ms / 1000.0) AT TIME ZONE 'Europe/Moscow',
                   'DD.MM HH24:MI') AS start_msk,
           coalesce(an.nickname, 'Командир ' || left(a.base_code, 4)) AS attacker,
           coalesce(nullif(r.mission->'opponent'->>'name', ''), dn.nickname,
                    'Командир ' || left(d.base_code, 4)) AS defender,
           (bot.account_id IS NOT NULL) AS bot_base,
           r.defence_ai,
           h.replay_status, h.stars
    FROM raid_battle_history h
    JOIN raid_replays r ON r.battle_id = h.battle_id
    JOIN accounts a ON a.id = h.attacker
    JOIN accounts d ON d.id = h.defender
    LEFT JOIN account_nicknames an ON an.account_id = a.id
    LEFT JOIN account_nicknames dn ON dn.account_id = d.id
    LEFT JOIN pvp_bots bot ON bot.account_id = d.id
    WHERE (:'attacker' = '' OR lower(coalesce(an.nickname, 'Командир ' || left(a.base_code, 4))) = lower(:'attacker'))
      AND (:'defence_ai' = '' OR r.defence_ai = :'defence_ai')
\if :{?hours}
      AND h.started_ms >= :history_since_ms
\endif
    ORDER BY h.battle_id DESC
    LIMIT :history_limit
)
SELECT r.battle_id, r.start_msk, r.attacker, r.defender, r.bot_base, r.defence_ai,
       coalesce((
           SELECT string_agg(DISTINCT s.defence_ai, ', ' ORDER BY s.defence_ai)
           FROM raid_replay_all_steps s
           WHERE s.battle_id = r.battle_id
       ), '—') AS used_ai,
       r.replay_status, r.stars
FROM recent r
ORDER BY r.battle_id DESC;
