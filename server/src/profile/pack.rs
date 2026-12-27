//! Check the installed rules at startup. Upgrades require the offline installer
//! with all writers stopped. Never replay historical grants or settle raids here.
use super::{journal, migrate, write_state};
use crate::{db, params};
use anyhow::{Result, ensure};
use postgres::{Row, Transaction};
use warzone_shared::{
    Scene,
    save::digest,
    tuning::{BALANCE_HASH, CONTRACT_HASH},
    world::migration::HomeMigration,
};

fn receipt(tx: &mut Transaction<'_>) -> Result<Option<Row>> {
    Ok(tx.query_opt(
        "SELECT scene_seed,balance_hash,contract_hash FROM profile_pack_installation",
        &[],
    )?)
}

fn matches_release(row: &Row, seed: &str) -> bool {
    row.get::<_, &str>(0) == seed
        && row.get::<_, Option<&str>>(1) == Some(BALANCE_HASH)
        && row.get::<_, Option<&str>>(2) == Some(CONTRACT_HASH)
}

fn record_release(tx: &mut Transaction<'_>, seed: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO profile_pack_installation(singleton,scene_seed,balance_hash,contract_hash)
         VALUES(TRUE,$1,$2,$3)
         ON CONFLICT(singleton) DO UPDATE SET scene_seed=excluded.scene_seed,
             balance_hash=excluded.balance_hash,contract_hash=excluded.contract_hash",
        params![seed, BALANCE_HASH, CONTRACT_HASH],
    )?;
    Ok(())
}

fn check_land_credits(tx: &mut Transaction<'_>) -> Result<()> {
    if tx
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
    Ok(())
}

/// Call under the schema advisory lock, before any writer starts. Only a
/// pristine store may acquire its first receipt without an offline install.
pub(crate) fn require_ready(tx: &mut Transaction<'_>, seed: &str) -> Result<()> {
    const INSTALL: &str =
        "Stop writers and run --preview-pack OLD_PACK before --install-pack OLD_PACK";
    migrate::require_current(tx)?;
    if let Some(row) = receipt(tx)? {
        ensure!(
            matches_release(&row, seed),
            "Installed scene, balance or contract differs from this release. {INSTALL}"
        );
        // Check the indexed projection. Only the offline installer decodes
        // every embedded scene seed and validates complete saves.
        ensure!(
            tx.query_opt(
                "SELECT 1 FROM game_profiles WHERE scene_seed IS DISTINCT FROM $1 LIMIT 1",
                params![seed],
            )?
            .is_none(),
            "Mixed or mismatched profile seeds. Restore the matching pack and database"
        );
    } else {
        ensure!(
            tx.query_opt("SELECT 1 FROM game_profiles LIMIT 1", &[])?
                .is_none(),
            "Existing profiles have no installation receipt. {INSTALL}"
        );
        check_land_credits(tx)?;
        record_release(tx, seed)?;
    }
    Ok(())
}

pub fn install(
    tx: &mut Transaction<'_>,
    scene: &Scene,
    source: &[u8],
    new: &str,
    wall: i64,
) -> Result<usize> {
    // A caller can keep using its transaction after a failed preview. Do not
    // leave even the first batch converted if a later account blocks the map.
    let mut stage = tx.transaction()?;
    let count = install_checked(&mut stage, scene, source, new, wall)?;
    stage.commit()?;
    Ok(count)
}

fn install_checked(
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
    let receipt = receipt(tx)?;
    let installed = receipt.as_ref().map(|r| r.get::<_, &str>(0));
    ensure!(
        installed.is_none_or(|s| s == old || s == new),
        "Source pack differs from installed pack"
    );
    if installed.is_none() {
        check_land_credits(tx)?;
    }
    let expected = installed.unwrap_or(&old);
    ensure!(
        tx.query_opt(
            "SELECT 1 FROM game_profiles WHERE scene_seed IS DISTINCT FROM $1
             OR (state::json->>'seed_sha256') IS DISTINCT FROM $1 LIMIT 1",
            params![expected],
        )?
        .is_none(),
        "Mixed or mismatched profile seeds"
    );
    // Both rules and receipt formats can now change independently of the map.
    // Never stamp an old scene-only installation without checking its saves.
    if receipt
        .as_ref()
        .is_some_and(|row| matches_release(row, new))
    {
        return Ok(0);
    }
    let geometry = if expected == new {
        None
    } else {
        HomeMigration::from_pack(scene, expected, source).map_err(anyhow::Error::msg)?
    };
    if geometry.is_some() {
        ensure!(
            tx.query_opt("SELECT 1 FROM active_raids LIMIT 1", &[])?
                .is_none(),
            "Finish active raids before a home map upgrade"
        );
    } else if expected != new {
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
    // Validate once per release identity. Only changed profiles invalidate their last reply.
    let mut scenes = migrate::validation_scenes(scene)?;
    let mut cursor = None::<String>;
    let mut changed = 0;
    loop {
        let rows = tx.query(
            "SELECT g.account_id,g.revision,g.state,g.raid_history,g.raid_progress,a.mission,
                    b.account_id IS NOT NULL
             FROM game_profiles g LEFT JOIN active_raids a ON a.attacker=g.account_id
             LEFT JOIN pvp_bots b ON b.account_id=g.account_id
             WHERE ($1::text IS NULL OR g.account_id > $1)
             AND ($2 OR b.account_id IS NULL)
             ORDER BY g.account_id LIMIT 32",
            params![cursor, geometry.is_some()],
        )?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            let account: &str = row.get(0);
            cursor = Some(account.to_owned());
            let mut state = journal::decode(row.get(2), row.get(3), row.get(4))
                .map_err(|e| anyhow::anyhow!("Profile decode: {}", e.1))?;
            let bot: bool = row.try_get(6)?;
            ensure!(bot || state.profile_migrated(), "Incomplete v2 profile");
            if let Some(plan) = &geometry {
                ensure!(state.seed_sha256 == expected, "Unexpected journal seed");
                plan.apply(scene, &mut state).map_err(anyhow::Error::msg)?;
                state.seed_sha256 = new.into();
            }
            let balance = !bot
                && state
                    .adopt_balance(scene, wall)
                    .map_err(anyhow::Error::msg)?;
            let defence = !bot && state.restore_defence_achievement();
            let validation_scene = &mut scenes[state.language_id() as usize];
            migrate::prepare_saved_raid(validation_scene, &state, row.try_get(5)?)?;
            state
                .validate(validation_scene)
                .map_err(anyhow::Error::msg)?;
            if geometry.is_some() || balance || defence {
                let revision: i64 = row.try_get(1)?;
                ensure!(
                    (0..i64::MAX).contains(&revision),
                    "Invalid profile revision"
                );
                let revision = u64::try_from(revision + 1)?;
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
    if geometry.is_some() {
        tx.execute(
            "UPDATE game_profiles SET defence_snapshot=NULL WHERE defence_snapshot IS NOT NULL",
            &[],
        )?;
        tx.execute(
            "UPDATE pvp_bots SET geometry_revision=geometry_revision+1",
            &[],
        )?;
    }
    record_release(tx, new)?;
    Ok(changed)
}
