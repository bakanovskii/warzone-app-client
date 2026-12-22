//! Install compatible content while all writers are stopped. Never replay
//! historical grants, reopen audit blocks or settle an active battle here.
use super::{journal, migrate, write_state};
use crate::{db, params};
use anyhow::{Result, ensure};
use postgres::Transaction;
use warzone_app_client::{Scene, save::digest};

pub fn install(
    tx: &mut Transaction<'_>,
    scene: &Scene,
    source: &[u8],
    new: &str,
    wall: i64,
) -> Result<usize> {
    let old = digest(source);
    ensure!(
        old == new
            || scene.provenance["compatible_native_seeds"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| id == &old)),
        "Unrecognised source pack"
    );
    tx.query_one("SELECT pg_advisory_xact_lock(57241801)", &[])?;
    tx.batch_execute(db::SCHEMA)?;
    tx.batch_execute(
        "LOCK TABLE game_profiles,profile_action_receipts,active_raids IN ACCESS EXCLUSIVE MODE NOWAIT",
    )?;
    migrate::require_current(tx)?;
    // The operator may retry after the commit but before swapping the pack.
    let installed = tx.query_opt("SELECT scene_seed FROM profile_pack_installation", &[])?;
    let installed = installed.as_ref().map(|r| r.get::<_, &str>(0));
    ensure!(
        installed.is_none_or(|s| s == old || s == new),
        "Source pack differs from installed pack"
    );
    if installed.is_none()
        && tx
            .query_one(
                "SELECT to_regclass('pending_land_compensation') IS NOT NULL",
                &[],
            )?
            .get::<_, bool>(0)
    {
        ensure!(
            tx.query_opt("SELECT 1 FROM pending_land_compensation LIMIT 1", &[])?
                .is_none(),
            "Resolve outstanding land credits on the previous release before installing"
        );
    }
    let expected = installed.unwrap_or(&old);
    if installed == Some(new) {
        ensure!(
            tx.query_opt(
                "SELECT 1 FROM game_profiles WHERE scene_seed IS DISTINCT FROM $1 LIMIT 1",
                params![new]
            )?
            .is_none(),
            "Mixed profile seeds"
        );
        return Ok(0);
    }
    ensure!(
        tx.query_opt(
            "SELECT 1 FROM game_profiles WHERE scene_seed IS DISTINCT FROM $1
             OR (state::json->>'seed_sha256') IS DISTINCT FROM $1 LIMIT 1",
            params![expected],
        )?
        .is_none(),
        "Mixed or mismatched profile seeds"
    );
    if old != new {
        tx.execute(
            "UPDATE game_profiles SET scene_seed=$2, state=replace(state,$1,$2),
             view_state=replace(view_state,$1,$2) WHERE scene_seed=$1",
            params![old, new],
        )?;
        tx.execute(
            "UPDATE profile_action_receipts SET reply=replace(reply,$1,$2) WHERE strpos(reply,$1)>0",
            params![old,new],
        )?;
    }
    // Old, inactive accounts may never have logged in after a balance change.
    // Normalize once per pack. Only changed profiles invalidate their last reply.
    let mut validation_scene = scene.clone();
    let mut cursor = None::<String>;
    let mut changed = 0;
    loop {
        let rows = tx.query(
            "SELECT g.account_id,g.revision,g.state,g.raid_history,g.raid_progress,a.mission
             FROM game_profiles g LEFT JOIN active_raids a ON a.attacker=g.account_id
             WHERE ($1::text IS NULL OR g.account_id > $1)
             AND NOT EXISTS (SELECT 1 FROM pvp_bots b WHERE b.account_id=g.account_id)
             ORDER BY g.account_id LIMIT 32",
            params![cursor],
        )?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            let account: &str = row.get(0);
            cursor = Some(account.to_owned());
            let mut state = journal::decode(row.get(2), row.get(3), row.get(4))
                .map_err(|e| anyhow::anyhow!("Profile decode: {}", e.1))?;
            ensure!(state.profile_migrated(), "Incomplete v2 profile");
            let balance = state
                .adopt_balance(scene, wall)
                .map_err(anyhow::Error::msg)?;
            let defence = state.restore_defence_achievement();
            if balance || defence {
                migrate::prepare_saved_raid(&mut validation_scene, &state, row.try_get(5)?)?;
                state
                    .validate(&validation_scene)
                    .map_err(anyhow::Error::msg)?;
                let revision = u64::try_from(row.get::<_, i64>(1))? + 1;
                write_state(tx, account, revision, &state)
                    .map_err(|e| anyhow::anyhow!("Profile update: {}", e.1))?;
                tx.execute(
                    "DELETE FROM profile_action_receipts WHERE account_id=$1",
                    params![account],
                )?;
                changed += 1;
            }
        }
    }
    tx.execute(
        "INSERT INTO profile_pack_installation(singleton,scene_seed) VALUES(TRUE,$1)
         ON CONFLICT(singleton) DO UPDATE SET scene_seed=excluded.scene_seed",
        params![new],
    )?;
    Ok(changed)
}
