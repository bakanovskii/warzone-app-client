use super::{journal, write_state};
use crate::{Error, Result, db::QueryRows, params};
use postgres::GenericClient;
use warzone_app_client::{
    Scene, expansions::LandCompensation, online::SeasonReward, production::State,
};

pub fn migrate(
    db: &mut impl GenericClient,
    scene: &Scene,
    seed: &str,
    now: i64,
) -> Result<Option<usize>> {
    let inserted = db.execute(
        "INSERT INTO land_price_migrations(scene_seed) VALUES($1) ON CONFLICT DO NOTHING",
        params![seed],
    )?;
    if inserted == 0 {
        return Ok(None);
    }
    // The migration and all wallet changes share the startup transaction.
    // Drain in-flight writers before taking the price-cut snapshot.
    db.batch_execute("LOCK TABLE game_profiles IN ACCESS EXCLUSIVE MODE")?;
    let mut cursor = String::new();
    let mut paid = 0;
    loop {
        let rows = db.query_rows(
            "SELECT g.account_id,g.revision,g.state,g.raid_history,g.raid_progress FROM game_profiles g
             WHERE g.scene_seed=$1 AND g.account_id>$2
                AND NOT EXISTS (SELECT 1 FROM pvp_bots b WHERE b.account_id=g.account_id)
             ORDER BY g.account_id LIMIT 64",
            params![seed, cursor],
            |r| {
                Ok((
                    r.try_get::<_, String>(0)?,
                    r.try_get::<_, i64>(1)?,
                    r.try_get::<_, String>(2)?,
                    r.try_get::<_, Option<String>>(3)?,
                    r.try_get::<_, Option<String>>(4)?,
                ))
            },
        )?;
        if rows.is_empty() {
            break;
        }
        for (account, revision, raw, history, progress) in rows {
            cursor = account;
            if !raw.contains("\"land_buy_")
                && !history
                    .as_deref()
                    .is_some_and(|past| past.contains("\"land_buy_"))
            {
                continue;
            }
            let mut state = journal::decode(&raw, history.as_deref(), progress.as_deref())?;
            let plots = state.compensable_land_purchases();
            if plots == 0 {
                continue;
            }
            state.validate_expansions(scene).map_err(Error::internal)?;
            let grant = LandCompensation { plots };
            if credit(db, scene, &cursor, &mut state, now, grant)? {
                let revision = u64::try_from(revision).map_err(Error::internal)?;
                write_state(db, &cursor, revision + 1, &state)?;
                paid += 1;
            } else {
                db.execute(
                    "INSERT INTO pending_land_compensation(account_id,plots) VALUES($1,$2)",
                    params![cursor, i64::from(plots)],
                )?;
            }
        }
    }
    Ok(Some(paid))
}

pub fn credit(
    db: &mut impl GenericClient,
    scene: &Scene,
    account: &str,
    state: &mut State,
    now: i64,
    grant: LandCompensation,
) -> Result<bool> {
    if !state
        .grant_land_compensation(scene, now, grant)
        .map_err(Error::internal)?
    {
        return Ok(false);
    }
    db.execute(
        "INSERT INTO league_notices(account_id,league,rank,reward,land_plots)
         VALUES($1,0,0,$2,$3)",
        params![
            account,
            serde_json::to_string(&SeasonReward::default())?,
            i64::from(grant.plots)
        ],
    )?;
    Ok(true)
}

pub fn deliver_pending(
    db: &mut impl GenericClient,
    scene: &Scene,
    account: &str,
    state: &mut State,
    now: i64,
) -> Result<bool> {
    if state.mission.is_some() {
        return Ok(false);
    }
    let Some(count) = db.query_optional(
        "SELECT plots FROM pending_land_compensation WHERE account_id=$1",
        params![account],
        |r| r.try_get::<_, i64>(0),
    )?
    else {
        return Ok(false);
    };
    let plots = u32::try_from(count).map_err(Error::internal)?;
    if !credit(db, scene, account, state, now, LandCompensation { plots })? {
        return Ok(false);
    }
    db.execute(
        "DELETE FROM pending_land_compensation WHERE account_id=$1",
        params![account],
    )?;
    Ok(true)
}
