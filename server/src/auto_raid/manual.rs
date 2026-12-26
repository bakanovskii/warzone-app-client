//! One local battle using the same checkpoint and command path as the worker.
//! Never expose the bypass for shield, presence and cooldowns over HTTP.
use super::*;
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn test_attack(
    pack: &Path,
    seed: &str,
    rollout: raid::ai::Rollout,
    account: &str,
) -> anyhow::Result<Value> {
    let pool = crate::db::pool()?;
    let mut db = pool.get()?;
    let local: bool = db
        .query_one(
            "SELECT current_database()='warzone_test' AND inet_server_addr() IS NULL
          AND to_regclass('local_test_grants') IS NOT NULL",
            &[],
        )?
        .try_get(0)?;
    anyhow::ensure!(
        local,
        "Use a local warzone_test database initialized with WARZONE_TEST=1"
    );
    let scene = Scene::load(pack).map_err(anyhow::Error::msg)?;
    let rules = warzone_app_client::save::digest(&std::fs::read(env::current_exe()?)?);
    // The test-only command runs once and never enables the background worker.
    let name = env::var("WARZONE_PVP_ATTACK_MODEL").unwrap_or_default();
    let trial = env::var("WARZONE_PVP_ATTACK_TRIAL").unwrap_or_default();
    let name = if name.is_empty() { evo::NAME } else { &name };
    let attacks = configured_model("1", trial_selector("1", name, &trial)?)?
        .ok_or_else(|| anyhow::anyhow!("Missing test attacker"))?;
    run_once(&mut db, &scene, seed, rollout, account, &rules, &attacks)
        .map_err(|e| anyhow::anyhow!("Test attack: {}", e.1))
}

pub(super) fn select_pair(
    db: &mut impl GenericClient,
    seed: &str,
    defender: &str,
    exact: Option<&str>,
) -> Result<Option<Pair>> {
    // Skip every active raid (including previews) on both sides. Recheck
    // eligibility and both xmin values under the same locks as the worker.
    let query="SELECT d.account_id,a.account_id,d.xmin::text,a.xmin::text,d.base_level,
                coalesce(n.nickname,'Командир '||substr(u.base_code,1,4))
        FROM game_profiles d
        JOIN accounts u ON u.id=d.account_id
        LEFT JOIN account_nicknames n ON n.account_id=d.account_id
        JOIN pvp_bots b ON b.level=d.base_level AND b.enabled
        JOIN game_profiles a ON a.account_id=b.account_id AND a.base_level=d.base_level
        WHERE d.account_id=$1 AND d.base_level BETWEEN 5 AND 40
          AND d.scene_seed=$2 AND a.scene_seed=$2 AND ($3::text IS NULL OR a.account_id=$3)
          AND NOT EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=d.account_id)
          AND NOT EXISTS(SELECT 1 FROM active_raids r WHERE r.attacker IN (d.account_id,a.account_id)
                         OR r.defender IN (d.account_id,a.account_id))
        ORDER BY random() LIMIT 1";
    let locked;
    let query = if exact.is_some() {
        locked = format!("{query} FOR UPDATE OF d,a,b SKIP LOCKED");
        &locked
    } else {
        query
    };
    db.query_opt(query, params![defender, seed, exact])?
        .map(|row| pair_from_row(row, true))
        .transpose()
}

pub(super) fn run_once(
    db: &mut postgres::Client,
    scene: &Scene,
    seed: &str,
    rollout: raid::ai::Rollout,
    account: &str,
    rules: &str,
    attacks: &AttackRollout,
) -> Result<Value> {
    let models = raid::ai::Models::load().map_err(Error::internal)?;
    let pair=select_pair(db,seed,account,None)?.ok_or_else(|| Error::bad("Нужны свободная база уровня 5–40 и активный бот того же уровня. Заверши бой и выйди из разведки."))?;
    let game = prepare(db, scene, seed, rollout, pair, profile::clock())?.ok_or_else(|| {
        Error::bad(
            "На базе активна миссия или профиль изменился. Вернись на базу и повтори команду.",
        )
    })?;
    let policy = attacks.at_start()?;
    let out = simulate(scene, &models, policy, &game, Instant::now() + DEADLINE)?;
    let defender = game.pair.name.clone();
    let mut tx = db.transaction()?;
    let id = settle(
        &mut tx,
        scene,
        rules,
        policy.name(),
        game,
        out,
        profile::clock(),
    )?
    .ok_or_else(|| Error::bad("Во время теста изменилось состояние базы. Повтори команду."))?;
    let row = tx.query_one(
        "SELECT attacker_name,NOT won,coins,fuel,iron FROM raid_results WHERE id=$1",
        params![id],
    )?;
    let loot = [
        row.try_get::<_, i64>(2)?,
        row.try_get::<_, i64>(3)?,
        row.try_get::<_, i64>(4)?,
    ];
    let steps = raid::replay::recording(&mut tx, account, id)?.steps.len();
    if steps == 0 {
        return Err(Error::bad(
            "У бота не осталось ходов. Повтори с другим ботом.",
        ));
    }
    let report = json!({"id":id,"model":policy.name(),"attacker":row.try_get::<_,String>(0)?,"defender":defender,
        "won":row.try_get::<_,bool>(1)?,"loot":loot,"steps":steps});
    tx.commit()?;
    Ok(report)
}
