SELECT replay_status, count(*) AS battles
FROM raid_battle_history
GROUP BY replay_status
ORDER BY replay_status;

SELECT h.battle_id,
       to_char(to_timestamp(h.started_ms / 1000.0) AT TIME ZONE 'Europe/Moscow',
               'DD.MM HH24:MI') AS start_msk,
       coalesce(an.nickname, 'Командир ' || left(a.base_code, 4)) AS attacker,
       coalesce(dn.nickname, 'Командир ' || left(d.base_code, 4)) AS defender,
       (bot.account_id IS NOT NULL) AS bot_base,
       h.replay_status, h.stars
FROM raid_battle_history h
JOIN accounts a ON a.id = h.attacker
JOIN accounts d ON d.id = h.defender
LEFT JOIN account_nicknames an ON an.account_id = a.id
LEFT JOIN account_nicknames dn ON dn.account_id = d.id
LEFT JOIN pvp_bots bot ON bot.account_id = d.id
WHERE h.battle_id > 0
ORDER BY h.battle_id DESC
LIMIT 10;
