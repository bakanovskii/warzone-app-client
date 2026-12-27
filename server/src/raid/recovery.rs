//! Counterattacks use the invader's layout at deployment, never their live wallet.
use super::{NAME, PVP_MIN_LEVEL, bot_target, target};
use crate::{Error, Result, params};
use postgres::GenericClient;
use warzone_shared::{Scene, battle::Mission, production::State, pvp::RESOURCES};

pub(crate) fn store_counter_snapshot(
    db: &mut impl GenericClient,
    scene: &Scene,
    attacker: &str,
    before: &State,
    defender: &str,
    now_ms: i64,
) -> Result<()> {
    // Bots do not claim losses. Avoid projecting a second base in those battles.
    let Some(row) = db.query_opt(
        &format!(
            "SELECT {NAME},g.base_level,EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=a.id)
            FROM accounts a
            LEFT JOIN account_nicknames n ON n.account_id=a.id
            JOIN game_profiles g ON g.account_id=$2
            WHERE a.id=$1 AND NOT EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=$2)"
        ),
        params![attacker, defender],
    )?
    else {
        return Ok(());
    };
    // Freeze the same landing perimeter as an ordinary raid against this
    // invader. A bot's HQ buffer is independent of its purchased plots.
    let project = if row.try_get::<_, bool>(2)? {
        bot_target
    } else {
        target
    };
    let mut snapshot = project(
        scene,
        row.try_get(0)?,
        before,
        row.try_get(1)?,
        now_ms / 1000,
    )?;
    let terms = snapshot.opponent.as_mut().expect("projected opponent");
    // Prevent normal per-hit loot and both victory and defeat honor transfers.
    // The true refundable amount is known only after the original raid settles.
    terms.resources = [0; 3];
    terms.honor = [0; 4];
    db.execute(
        "UPDATE active_raids SET counter_snapshot=$3
         WHERE attacker=$1 AND defender=$2 AND revenge_of IS NULL",
        params![attacker, defender, serde_json::to_string(&snapshot)?],
    )?;
    Ok(())
}

pub(crate) fn revenge(
    db: &mut impl GenericClient,
    account: &str,
    state: &State,
    result: i64,
    now: i64,
) -> Result<(String, Mission)> {
    if state.resources["level"] < PVP_MIN_LEVEL || state.mission.is_some() {
        return Err(Error::bad(format!(
            api_text!(ru, revenge.min_level),
            level = PVP_MIN_LEVEL,
        )));
    }
    let row = db
        .query_opt(
            "SELECT r.attacker,r.counter_snapshot,r.coins,r.fuel,r.iron FROM raid_results r
         JOIN game_profiles g ON g.account_id=r.attacker
         WHERE r.id=$1 AND r.defender=$2 AND r.revenge_of IS NULL AND r.counter_snapshot IS NOT NULL
           AND NOT EXISTS(SELECT 1 FROM raid_revenges WHERE result_id=r.id)
           AND (r.coins>0 OR r.fuel>0 OR r.iron>0)
           AND g.scene_seed=$3 AND g.base_level>=$5 AND r.revenge_until_ms>=$4",
            params![result, account, state.seed_sha256, now, PVP_MIN_LEVEL],
        )?
        .ok_or_else(|| Error::bad(api_text!(ru, revenge.unavailable)))?;
    let mut mission: Mission = serde_json::from_str(row.try_get(1)?)?;
    let terms = mission
        .opponent
        .as_mut()
        .ok_or_else(|| Error::internal("Missing counterattack terms"))?;
    let mut refund = [0; 3];
    for (i, value) in refund.iter_mut().enumerate() {
        *value = i32::try_from(row.try_get::<_, i64>(i + 2)?).map_err(Error::internal)?;
    }
    terms.recovery = Some(refund);
    db.execute(
        "INSERT INTO active_revenges(account_id,result_id) VALUES($1,$2)",
        params![account, result],
    )?;
    Ok((row.try_get(0)?, mission))
}

/// The start transaction consumes the one attempt. A separate unique index
/// on the result protects a successful payout even across retries/restarts.
pub(crate) fn settle_recovery(
    db: &mut impl GenericClient,
    account: &str,
    invader: &str,
    state: &mut State,
    losses: [i32; 3],
    now_ms: i64,
) -> Result<(i64, Option<[i32; 3]>)> {
    let battle = &state
        .mission
        .as_ref()
        .ok_or_else(|| Error::internal("Missing counterattack"))?
        .battle;
    let (arena, score) = battle
        .pvp
        .as_ref()
        .zip(battle.pvp_score())
        .ok_or_else(|| Error::internal("Missing counterattack score"))?;
    // The final volley or timeout can end the battle before the UI updates last_stars.
    let stars = match battle.result.as_deref() {
        Some("win") if score.stars > 0 => score.stars,
        Some("lose") => 0,
        _ => return Err(Error::internal("Invalid counterattack result")),
    };
    let mut refund = arena
        .revenge_refund(losses, stars)
        .map_err(Error::internal)?;
    let player = crate::db::ProfileLookup::from(&*state);
    // Verify the full losses against the original raid. The defender loses nothing
    // in the rematch, so their history records stars but zero stolen resources.
    let row = db.query_one(
        &format!(
            "WITH reply AS (
            INSERT INTO raid_results(attacker,defender,attacker_name,finished,won,honor,
            coins,fuel,iron,revenge_of,recovery)
            SELECT $1,$2,{NAME},$3,$4,0,0,0,0,r.id,true FROM active_raids ar
            JOIN raid_results r ON r.id=ar.revenge_of
            JOIN raid_revenges used ON used.result_id=r.id
            JOIN accounts a ON a.id=ar.attacker LEFT JOIN account_nicknames n ON n.account_id=a.id
            WHERE ar.attacker=$1 AND ar.defender=$2 AND r.defender=$1 AND r.attacker=$2
              AND r.coins=$5 AND r.fuel=$6 AND r.iron=$7
            RETURNING id)
            INSERT INTO raid_details(result_id,attacker_level,attacker_honor,stars)
            SELECT id,$8,$9,$10 FROM reply RETURNING result_id"
        ),
        params![
            account,
            invader,
            now_ms,
            stars == 0,
            i64::from(losses[0]),
            i64::from(losses[1]),
            i64::from(losses[2]),
            player.level,
            player.honor,
            i64::from(stars)
        ],
    )?;
    if stars > 0 {
        for (resource, amount) in RESOURCES.into_iter().zip(&mut refund) {
            let balance = state
                .resources
                .get_mut(resource)
                .ok_or_else(|| Error::internal("Missing refund balance"))?;
            let room = (i64::from(i32::MAX) - 1 - *balance).max(0);
            *amount = i64::from(*amount).min(room) as i32;
            *balance += i64::from(*amount);
        }
        state.sync_preferences();
    }
    Ok((row.try_get(0)?, (stars > 0).then_some(refund)))
}
