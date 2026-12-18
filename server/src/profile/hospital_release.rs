//! Compatible content updates and one-time recovery for pre-hospital profiles.
//! The operator runs this with the API stopped, before publishing the web manifest.
use super::recovery_compensation::{self, Report};
use crate::{db, params};
use anyhow::ensure;
use postgres::Transaction;
use warzone_app_client::{
    Scene,
    save::digest,
    unit_recovery::{HOSPITAL, hospital_enabled},
};

// Some test stands already ran a hospital pack before the release marker
// existed. Inspect only the old building IDs, even if its other rules changed.
fn had_hospital(raw: &[u8]) -> anyhow::Result<bool> {
    #[derive(serde::Deserialize)]
    struct Source {
        construction: Option<Buildings>,
    }
    #[derive(serde::Deserialize)]
    struct Buildings {
        buildings: std::collections::BTreeMap<u32, serde::de::IgnoredAny>,
    }
    Ok(serde_json::from_slice::<Source>(raw)?
        .construction
        .is_some_and(|c| c.buildings.contains_key(&HOSPITAL)))
}

pub fn install(
    tx: &mut Transaction<'_>,
    scene: &Scene,
    source: &[u8],
    new: &str,
    wall: i64,
) -> anyhow::Result<Option<Report>> {
    let old: &str = &digest(source);
    ensure!(hospital_enabled(scene), "Missing field hospital");
    ensure!(
        old == new
            || scene.provenance["compatible_native_seeds"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| id == old)),
        "Unrecognised source pack"
    );
    tx.query_one("SELECT pg_advisory_xact_lock(57241801)", &[])?;
    tx.batch_execute(db::SCHEMA)?;
    tx.batch_execute(super::archive::SCHEMA)?;
    tx.batch_execute("LOCK TABLE game_profiles,profile_action_archive IN ACCESS EXCLUSIVE MODE;
        CREATE TABLE IF NOT EXISTS hospital_release(
            singleton BOOLEAN PRIMARY KEY CHECK(singleton), old_seed TEXT NOT NULL, new_seed TEXT NOT NULL
        )")?;
    if let Some(row) = tx.query_opt("SELECT new_seed FROM hospital_release", &[])? {
        let installed = row.get::<_, &str>(0);
        if installed == new {
            // Retry after DB commit but before the operator swapped the packs.
            return Ok(None);
        }
        ensure!(installed == old, "Source pack differs from installed pack");
    }
    ensure!(tx.query_opt(
        "SELECT 1 FROM game_profiles WHERE scene_seed<>$1 OR (state::json->>'seed_sha256') IS DISTINCT FROM $1 LIMIT 1",
        params![old],
    )?.is_none(), "Mixed or mismatched profile seeds");
    let first_hospital = !had_hospital(source)?;
    if first_hospital {
        // Preserve the original journal split, progress and lookup columns for rollback.
        tx.batch_execute(
            "CREATE TABLE hospital_profiles_before AS TABLE game_profiles;
            CREATE TABLE hospital_archives_before AS
            SELECT account_id,revision,scene_seed FROM profile_action_archive WHERE NOT restored",
        )?;
    }
    if old != new {
        // Only the scene identity changes. Receipt and archive checksums cover actions.
        tx.execute(
            "UPDATE game_profiles SET scene_seed=$2, state=replace(state,$1,$2),
            view_state=replace(view_state,$1,$2) WHERE scene_seed=$1",
            params![old, new],
        )?;
        tx.execute(
            "UPDATE profile_action_archive SET scene_seed=$2
            WHERE scene_seed=$1 AND NOT restored",
            params![old, new],
        )?;
        // A retry can return a cached full snapshot instead of reading game_profiles.
        tx.execute(
            "UPDATE profile_action_receipts SET reply=replace(reply,$1,$2) WHERE strpos(reply,$1)>0",
            params![old, new],
        )?;
        tx.execute(
            "INSERT INTO land_price_migrations(scene_seed)
            SELECT $2::text FROM land_price_migrations WHERE scene_seed=$1 ON CONFLICT DO NOTHING",
            params![old, new],
        )?;
    }
    // The historic price migration might already have run on this scene. The
    // hospital grant has its own marker, independent of past price changes.
    let report = if first_hospital {
        Some(
            recovery_compensation::grant(tx, scene, new, wall)
                .map_err(|e| anyhow::anyhow!("Hospital recovery: {}", e.1))?,
        )
    } else {
        None
    };
    tx.execute(
        "INSERT INTO recovery_compensation_migrations(scene_seed) VALUES($1)
        ON CONFLICT DO NOTHING",
        params![new],
    )?;
    tx.execute(
        "INSERT INTO hospital_release VALUES(TRUE,$1,$2)
         ON CONFLICT(singleton) DO UPDATE SET new_seed=excluded.new_seed",
        params![old, new],
    )?;
    Ok(report)
}
