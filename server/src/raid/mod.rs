pub(crate) mod ai;
pub(crate) mod preview;
mod recovery;
pub(crate) use recovery::{revenge, settle_recovery, store_counter_snapshot};
pub(crate) mod replay;

use crate::{Error, Result, seasons};
use crate::{db::QueryRows, params};
use postgres::GenericClient;
use std::time::{Duration, Instant};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
};
use warzone_app_client::{
    Scene,
    battle::{GRID, Mission, MissionView, OFFSET, SeedEntity, Zone},
    online::{
        BaseVisit, Defence, LEAGUE_LIMITS, Opponent, RAID, RAID_ID, RaidBuilding, Standing,
        league_index,
    },
    production::State,
    pvp::RESOURCES,
};

fn landing_zones(plots: &BTreeSet<[i32; 2]>) -> Vec<Zone> {
    // SceneBattle.createLandingZonesForPvp uses two 3×3 patches along
    // each six-cell edge shared with an unowned plot.
    let mut patches = BTreeSet::new();
    for &[x, y] in plots {
        let (left, top) = (x * 6, y * 6);
        for (neighbor, edge) in [
            ([x - 1, y], [[left - 3, top], [left - 3, top + 3]]),
            ([x + 1, y], [[left + 6, top], [left + 6, top + 3]]),
            ([x, y - 1], [[left, top - 3], [left + 3, top - 3]]),
            ([x, y + 1], [[left, top + 6], [left + 3, top + 6]]),
        ] {
            if !plots.contains(&neighbor) {
                patches.extend(edge);
            }
        }
        // Include the outside corner square whenever the diagonal plot is
        // unowned. Adjacent edge patches already cover concave overlaps.
        for dx in [-1, 1] {
            for dy in [-1, 1] {
                if !plots.contains(&[x + dx, y + dy]) {
                    patches.insert([
                        left + if dx < 0 { -3 } else { 6 },
                        top + if dy < 0 { -3 } else { 6 },
                    ]);
                }
            }
        }
    }
    patches
        .into_iter()
        .filter_map(|[x, y]| {
            let right = (x + 3).min(GRID - OFFSET);
            let bottom = (y + 3).min(GRID - OFFSET);
            let (x, y) = (x.max(-OFFSET), y.max(-OFFSET));
            (right > x && bottom > y).then(|| Zone {
                name: format!("landing_{x}_{y}"),
                x,
                y,
                w: right - x,
                h: bottom - y,
                kind: 2,
            })
        })
        .collect()
}

pub(crate) fn deployment_zones(plots: &BTreeSet<[i32; 2]>, fog: [i32; 4]) -> Vec<Zone> {
    let [fog_left, fog_top, fog_width, fog_height] = fog;
    landing_zones(plots)
        .into_iter()
        .filter_map(|mut z| {
            let right = (z.x + z.w + OFFSET).min(fog_left + fog_width);
            let bottom = (z.y + z.h + OFFSET).min(fog_top + fog_height);
            z.x = (z.x + OFFSET).max(fog_left) - OFFSET;
            z.y = (z.y + OFFSET).max(fog_top) - OFFSET;
            z.w = right - z.x - OFFSET;
            z.h = bottom - z.y - OFFSET;
            (z.w > 0 && z.h > 0).then_some(z)
        })
        .collect()
}

pub(crate) fn dry_landing_cells<'a>(
    zones: &'a [Zone],
    water: &'a [String],
) -> impl Iterator<Item = [i32; 2]> + 'a {
    zones.iter().flat_map(move |z| {
        (z.x..z.x + z.w).flat_map(move |x| {
            (z.y..z.y + z.h).filter_map(move |y| {
                (water[(x + OFFSET) as usize].as_bytes()[(y + OFFSET) as usize] != b'1')
                    .then_some([x, y])
            })
        })
    })
}

#[cfg(test)]
#[test]
fn landing_follows_owned_edges_and_includes_unowned_corners() {
    let plots = BTreeSet::from([[7, 7], [8, 7], [7, 8]]);
    let zones = landing_zones(&plots);
    assert!(zones.iter().all(|z| z.w == 3 && z.h == 3));
    let cells: BTreeSet<_> = zones
        .iter()
        .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
        .collect();
    assert_eq!(cells.len(), zones.len() * 9);
    assert!(cells.iter().all(|[x, y]| !plots.contains(&[x / 6, y / 6])));
    assert!(cells.contains(&[39, 42]));
    assert!(!cells.contains(&[38, 42]));
    for cell in [[39, 39], [41, 41], [56, 39], [39, 56], [56, 50], [50, 56]] {
        assert!(
            cells.contains(&cell),
            "{cell:?} is outside the corner strip"
        );
    }
    assert!(!cells.contains(&[38, 38]));
    assert!(cells.contains(&[48, 48]));
    assert!(!cells.contains(&[51, 51]));
}

pub fn current(db: &mut impl GenericClient, account: &str) -> Result<Option<(String, Mission)>> {
    let row: Option<(String, String)> = db.query_optional(
        "SELECT defender,mission FROM active_raids WHERE attacker=$1",
        params![account],
        |r| Ok((r.try_get(0)?, r.try_get(1)?)),
    )?;
    row.map(|(id, mission)| Ok((id, serde_json::from_str(&mission)?)))
        .transpose()
}

pub fn current_defender(db: &mut impl GenericClient, account: &str) -> Result<Option<String>> {
    Ok(db.query_optional(
        "SELECT defender FROM active_raids WHERE attacker=$1",
        params![account],
        |r| r.try_get(0),
    )?)
}

/// Elo expectation uses base levels instead of a separate rating. Ten levels
/// correspond to 10:1 odds; K is twice the existing development-based stake.
/// One-sided discounts apply to winning rewards for heavily favoured attackers.
fn honor_for_levels(stake: i64, attacker_level: i64, defender_level: i64) -> [i64; 4] {
    let budget = 2 * stake.clamp(3, 250);
    let gap = attacker_level.saturating_sub(defender_level);
    let expectation_gap = gap.clamp(-20, 20);
    let win = (budget as f64 / (1. + 10_f64.powf(expectation_gap as f64 / 10.)))
        .round()
        .clamp(3., (budget - 3) as f64) as i64;
    let percent = match gap {
        ..=4 => 100,
        5..=9 => 65,
        10..=14 => 40,
        15..=19 => 25,
        _ => 10,
    };
    let payout = ((win * percent + 50) / 100).max(1);
    [
        -(budget - win),
        ((payout + 1) / 3).max(1),
        ((2 * payout + 1) / 3).max(1),
        payout,
    ]
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DefenceProjection {
    geometry: Mission,
    honor: i64,
    #[serde(skip)]
    balances: [i64; 3],
    construction: Vec<(String, serde_json::Value)>,
}

impl DefenceProjection {
    fn preview(
        &self,
        scene: &Scene,
        name: String,
        level: i64,
        wall_ms: i64,
        balances: [i64; 3],
    ) -> Result<Mission> {
        let now = scene
            .economy
            .as_ref()
            .ok_or_else(|| Error::internal("Missing game clock"))?
            .game_time(wall_ms / 1000)
            .map_err(Error::internal)?;
        let mut mission = self.geometry.clone();
        let opponent = mission.opponent.as_mut().expect("projected opponent");
        mission.title.clone_from(&name);
        opponent.name = name;
        opponent.resources = balances.map(|amount| amount as i32);
        opponent.honor = honor_for_levels(self.honor, level, opponent.level);
        for (uid, site) in &self.construction {
            let stage = warzone_app_client::construction::phase(site, now).min(2);
            opponent.construction_stages.insert(uid.clone(), stage);
        }
        Ok(mission)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DefenceVersion {
    Profile(i64),
    BotGeometry(i64),
}

#[derive(Default)]
pub(crate) struct DefenceCache {
    entries: Mutex<VecDeque<(String, DefenceVersion, Arc<DefenceProjection>)>>,
}

impl DefenceCache {
    fn get(&self, account: &str, version: DefenceVersion) -> Option<Arc<DefenceProjection>> {
        let mut entries = self.entries.lock().expect("defence projections");
        let index = entries
            .iter()
            .position(|(id, stamp, _)| id == account && *stamp == version)?;
        let entry = entries.remove(index).expect("projection found");
        let projection = entry.2.clone();
        entries.push_front(entry);
        Some(projection)
    }

    fn insert(&self, account: &str, version: DefenceVersion, projection: Arc<DefenceProjection>) {
        const LIMIT: usize = 96;
        let mut entries = self.entries.lock().expect("defence projections");
        entries.retain(|(id, _, _)| id != account);
        entries.truncate(LIMIT - 1);
        entries.push_front((account.into(), version, projection));
    }
}

pub(crate) fn target(
    scene: &Scene,
    name: String,
    defender: &State,
    attacker_level: i64,
    wall: i64,
) -> Result<Mission> {
    let defence = project_defence(scene, defender)?;
    defence.preview(scene, name, attacker_level, wall * 1000, defence.balances)
}

// Keep the deployment copy out of the save, battle replay and API. The
// preview computes glory for the actual invader and uses the current wallet.
// A session id prevents an interrupted or restored battle using a stale copy.
fn live_defence(scene: &Scene, state: &State, snapshot: Option<&str>) -> Result<DefenceProjection> {
    if let Some(session) = state
        .mission
        .as_ref()
        .filter(|s| s.battle.phase == "battle" && s.battle.result.is_none())
        && let Some(raw) = snapshot
        && let Ok((id, mut frozen)) = serde_json::from_str::<(String, DefenceProjection)>(raw)
        && id == session.id
        && frozen.geometry.opponent.is_some()
    {
        frozen.balances = RESOURCES.map(|key| state.resources[key]);
        return Ok(frozen);
    }
    project_defence(scene, state)
}

pub(crate) fn update_garrison(
    db: &mut impl GenericClient,
    scene: &Scene,
    account: &str,
    before: &State,
    after: &State,
) -> Result<()> {
    let fighting = |s: &State| {
        s.mission
            .as_ref()
            .is_some_and(|m| m.battle.phase == "battle" && m.battle.result.is_none())
    };
    if fighting(before) == fighting(after) {
        return Ok(());
    }
    // Campaign missions can begin before matchmaking is unlocked, or on a
    // base without an eligible HQ. Neither case should prevent playing.
    let snapshot = if fighting(after) && before.resources["level"] >= 5 {
        let session = after.mission.as_ref().expect("active battle");
        project_defence(scene, before)
            .ok()
            .map(|formation| serde_json::to_string(&(&session.id, formation)))
            .transpose()?
    } else {
        None
    };
    db.execute(
        "UPDATE game_profiles SET defence_snapshot=$2 WHERE account_id=$1
            AND ($2::text IS NOT NULL OR defence_snapshot IS NOT NULL)",
        params![account, snapshot],
    )?;
    Ok(())
}

fn project_defence(scene: &Scene, defender: &State) -> Result<DefenceProjection> {
    let combat = scene
        .combat
        .as_ref()
        .ok_or_else(|| Error::internal("Missing combat pack"))?;
    let world = scene
        .world
        .as_ref()
        .ok_or_else(|| Error::internal("Missing base terrain"))?;
    let mut entities = Vec::new();
    let mut obstacles = Vec::new();
    let mut inactive_buildings = Vec::new();
    let mut unfinished_buildings = BTreeSet::new();
    let mut construction = Vec::new();
    for e in defender
        .world_entities_for_defence(scene)
        .map_err(Error::internal)?
    {
        if e.archived["isDeleted"] == true {
            continue;
        }
        let ruined = e.kind == "buildings" && !e.is_crystal_field() && e.archived["state"] == 0;
        let restored = ruined && defender.is_pvp_ruin(&e.uid);
        if ruined && !restored && scene.entity_in_visible_world(&e) {
            inactive_buildings.push(RaidBuilding {
                uid: e.uid,
                type_id: e.type_id,
                x: e.x,
                y: e.y,
                direction: e.direction,
                stage: 0,
            });
            continue;
        }
        let Some(d) = combat.defs.get(&e.type_id) else {
            continue;
        };
        if d.group == "obstacles" {
            if scene.entity_in_visible_world(&e) {
                obstacles.push(SeedEntity {
                    uid: e.uid,
                    id: e.type_id,
                    x: e.x,
                    y: e.y,
                    d: "se".into(),
                    fraction: "neutral".into(),
                });
            }
            continue;
        }
        if !matches!(d.group.as_str(), "units" | "buildings" | "decor")
            || matches!(e.type_id, 1026 | 1028)
            || d.group == "buildings"
                && !restored
                && !matches!(e.archived["state"].as_u64(), Some(1..=3))
            || d.health <= 0
        {
            continue;
        }
        let facing = match e.direction {
            warzone_app_client::world::SE => "se",
            warzone_app_client::world::SW => "sw",
            warzone_app_client::world::NE => "ne",
            warzone_app_client::world::NW => "nw",
            _ => "se",
        };
        if d.group == "buildings" && !restored && e.archived["state"] != 3 {
            unfinished_buildings.insert(e.uid.clone());
            // The site remains under construction until its owner confirms it.
            let site = serde_json::json!({
                "state": e.archived["state"],
                "buildStartTime": e.archived["buildStartTime"],
                "buildTotalTime": e.archived["buildTotalTime"],
            });
            construction.push((e.uid.clone(), site));
        }
        entities.push(SeedEntity {
            uid: e.uid,
            id: e.type_id,
            x: e.x,
            y: e.y,
            d: facing.into(),
            fraction: "enemy".into(),
        });
    }
    if !entities
        .iter()
        .any(|e| e.id == 1000 && !unfinished_buildings.contains(&e.uid))
    {
        return Err(Error::bad("У противника нет построенного штаба"));
    }
    let plots = defender
        .owned_plots()
        .map_err(Error::internal)?
        .into_iter()
        .collect();
    let [fog_left, fog_top, fog_width, fog_height] = scene
        .expansions
        .as_ref()
        .ok_or_else(|| Error::internal("Missing base map bounds"))?
        .fog;
    let fog_right = fog_left + fog_width;
    let fog_bottom = fog_top + fog_height;
    let zones = deployment_zones(&plots, [fog_left, fog_top, fog_width, fog_height]);
    if zones.is_empty() {
        return Err(Error::bad("У противника нет зоны высадки"));
    }
    if dry_landing_cells(&zones, &world.water).next().is_none() {
        return Err(Error::bad("Зона высадки противника целиком на воде"));
    }
    let mut map_data = Vec::new();
    for x in fog_left..fog_right {
        for y in fog_top..fog_bottom {
            if world.water[x as usize].as_bytes()[y as usize] == b'1' {
                map_data.push([x, y, 7000]);
            }
        }
    }
    let mut upgraded_guards = defender.upgraded_player_definitions(scene);
    for (id, guard) in &mut upgraded_guards {
        // Online garrisons can receive Skalov only from a grant. Freeze his
        // bonus in this raid just like the owner's academy upgrades.
        if *id == warzone_app_client::online::SKALOV
            && entities
                .iter()
                .any(|e| e.id == *id && defender.gifted_skalov(*id, &e.uid))
        {
            guard.attack += 1;
            guard.distance += 1;
        }
        if let Some(model) = defender.upgraded_model(scene, *id) {
            guard.model = model.to_owned();
        }
    }
    upgraded_guards.retain(|id, upgraded| {
        let base = &combat.defs[id];
        (
            upgraded.health,
            upgraded.attack,
            upgraded.speed,
            upgraded.distance,
        ) != (base.health, base.attack, base.speed, base.distance)
            || upgraded.model != base.model
    });
    upgraded_guards.retain(|id, _| entities.iter().any(|e| e.id == *id));
    // The original client received four obtainablePoints values from the
    // server. Its league rules tie the amount to base and troop development.
    let buildings = entities
        .iter()
        .filter(|e| combat.defs[&e.id].group == "buildings")
        .count() as i64;
    let troop_strength: i64 = entities
        .iter()
        .filter(|e| combat.defs[&e.id].group == "units")
        .map(|e| {
            let d = upgraded_guards.get(&e.id).unwrap_or(&combat.defs[&e.id]);
            // Measure the actual garrison copied into this raid, including upgrades.
            i64::from(d.health + d.attack * 3 + d.distance + d.speed)
        })
        .sum();
    let upgrades = scene.upgrades.as_ref().map_or(0, |c| {
        let troop_types: BTreeSet<_> = entities
            .iter()
            .filter(|e| combat.defs[&e.id].group == "units")
            .map(|e| e.id)
            .collect();
        c.items
            .values()
            .filter(|u| defender.upgrade_ready(u.id) && troop_types.iter().any(|id| u.affects(*id)))
            .count() as i64
    });
    // Even a high-level, fully built base offers little glory with no defenders.
    let honor = (3 + buildings.min(20) / 3 + troop_strength / 2 + upgrades).clamp(3, 250);
    let geometry = Mission {
        opponent: Some(Opponent {
            recovery: None,
            name: String::new(),
            level: defender.resources["level"],
            resources: [0; 3],
            loot_divisor: std::num::NonZeroU32::new(10),
            honor: [0; 4],
            upgraded_guards,
            inactive_buildings,
            unfinished_buildings,
            construction_stages: BTreeMap::new(),
        }),
        mission: RAID.into(),
        mission_id: RAID_ID,
        title: String::new(),
        no_bonuses: true,
        map_position: [0; 2],
        map_marker: String::new(),
        unlock_price: 0,
        parent: 0,
        awards: vec![],
        min_descent: 1,
        entities,
        obstacles,
        zones,
        triggers: vec![],
        fractions: vec!["enemy".into(), "player".into()],
        locked: vec![],
        fog: [
            fog_left,
            fog_top,
            fog_right - fog_left,
            fog_bottom - fog_top,
        ],
        map_data,
    };
    Ok(DefenceProjection {
        geometry,
        honor,
        balances: RESOURCES.map(|r| defender.resources[r]),
        construction,
    })
}

pub(crate) fn validate_bot(scene: &Scene, state: &State) -> Result<()> {
    let wall = state.last_action_time + 1 - scene.economy.as_ref().unwrap().time_shift;
    let mission = target(
        scene,
        "Generated base".into(),
        state,
        state.resources["level"],
        wall,
    )?;
    let mut context = scene.clone();
    prepare_rules(&mut context, Some(&mission))?;
    let opened = state
        .mission_apply_with_entropy(
            &context,
            &warzone_app_client::mission::Command::Open(RAID.into()),
            wall,
            || Ok(53),
        )
        .map_err(Error::internal)?
        .0;
    let battle = &opened.mission.as_ref().unwrap().battle;
    let combat = context.combat.as_ref().unwrap();
    if mission.entities.iter().filter(|e| e.id == 1000).count() != 1
        || battle
            .units
            .iter()
            .filter(|u| u.id == 1000 && u.hp > 0)
            .count()
            != 1
        || !battle
            .render_scene_with_models(&context, &Default::default())
            .map_err(Error::internal)?
            .entities
            .iter()
            .any(|e| e.type_id == 1000 && !e.tracks.is_empty())
    {
        return Err(Error::internal(
            "Generated raid must render its headquarters",
        ));
    }
    if !mission.zones.iter().filter(|z| z.kind == 2).any(|z| {
        (z.x..z.x + z.w).any(|x| {
            (z.y..z.y + z.h).any(|y| {
                battle
                    .roster
                    .iter()
                    .any(|u| battle.placement_cell(combat, [x, y], u.type_id).is_some())
            })
        })
    }) {
        return Err(Error::internal(
            "Generated base has no usable deployment cells",
        ));
    }
    Ok(())
}

pub fn prepare_rules(scene: &mut Scene, mission: Option<&Mission>) -> Result<()> {
    let combat = scene
        .combat
        .as_mut()
        .ok_or_else(|| Error::internal("Missing combat pack"))?;
    if let Some(mission) = mission {
        combat.missions.insert(RAID.into(), mission.clone().into());
        combat.views.insert(
            RAID.into(),
            MissionView {
                camera: warzone_app_client::online::raid_camera(&scene.projection, mission),
                terrain: vec![],
                ground_details: vec![],
                ground_detail_layer: None,
                sprites: Default::default(),
                fences: Default::default(),
            }
            .into(),
        );
    } else {
        combat.missions.remove(RAID);
        combat.views.remove(RAID);
    }
    Ok(())
}

const REVENGE_WINDOW_MS: i64 = 16 * 60 * 60 * 1000;
const ATTACK_COOLDOWN_MS: i64 = 2 * 60 * 60 * 1000;
const DEFENCE_TRUCE_SECONDS: i64 = 8 * 60 * 60;
const PRESENCE_MS: i64 = 90_000;
pub(crate) const PRESENCE_REFRESH_MARGIN_MS: i64 = 60_000;
const PRESENCE_RENEW_AFTER_MS: i64 = 25_000;

pub fn mark_online(
    db: &mut impl GenericClient,
    account: &str,
    now: i64,
    track_activity: bool,
) -> Result<()> {
    // Keep the daily marker in the existing round trip. A heartbeat crossing
    // midnight must count even if the 25-second presence renewal is skipped.
    db.execute(
        "WITH activity AS (
             INSERT INTO player_active_days(account_id,active_day)
             SELECT $1,d FROM (SELECT (to_timestamp($4::bigint / 1000.0)
                 AT TIME ZONE 'Europe/Moscow')::date AS d) day
             WHERE $5 AND NOT EXISTS (
                 SELECT 1 FROM player_active_days WHERE account_id=$1 AND active_day=d
             )
             AND EXISTS (SELECT 1 FROM game_profiles WHERE account_id=$1)
             AND NOT EXISTS (SELECT 1 FROM pvp_bots WHERE account_id=$1)
             ON CONFLICT DO NOTHING
         )
         INSERT INTO player_presence(account_id,expires_ms)
         SELECT $1,$2 WHERE NOT EXISTS(
             SELECT 1 FROM player_presence WHERE account_id=$1 AND expires_ms>$3
         )
         ON CONFLICT(account_id) DO UPDATE SET expires_ms=excluded.expires_ms
         WHERE player_presence.expires_ms <= $3",
        params![
            account,
            now + PRESENCE_MS,
            now + PRESENCE_MS - PRESENCE_RENEW_AFTER_MS,
            now,
            track_activity
        ],
    )?;
    Ok(())
}

pub fn ensure_available(
    db: &mut impl GenericClient,
    attacker: &str,
    defender: &str,
    now: i64,
) -> Result<()> {
    // At battle start both account locks are held. A truce bought after a
    // preview protects the base without invalidating raids already in combat.
    let (busy, cooldown, truce): (bool, bool, bool) = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM active_raids WHERE protected_until_ms>$3
                 AND defender=$2 AND battle_id IS NOT NULL
                 AND NOT EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=$2)),
                EXISTS(SELECT 1 FROM raid_cooldowns
                       WHERE attacker=$1 AND defender=$2 AND started_ms>$4),
                EXISTS(SELECT 1 FROM game_profiles
                       WHERE account_id=$2 AND truce_until>$3::bigint/1000)",
        params![attacker, defender, now, now - ATTACK_COOLDOWN_MS],
        |r| Ok((r.try_get(0)?, r.try_get(1)?, r.try_get(2)?)),
    )?;
    if truce {
        return Err(Error::bad(
            "На этой базе действует перемирие. Выбери другого соперника.",
        ));
    }
    if busy {
        return Err(Error::bad(
            "На эту базу уже напали. Выбери другую или попробуй позже.",
        ));
    }
    if cooldown {
        return Err(Error::bad("Эту базу можно атаковать раз в 2 часа."));
    }
    Ok(())
}

pub fn record_start(
    db: &mut impl GenericClient,
    attacker: &str,
    defender: &str,
    now: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO raid_cooldowns(attacker,defender,started_ms) VALUES($1,$2,$3)
         ON CONFLICT(attacker,defender) DO UPDATE SET started_ms=excluded.started_ms",
        params![attacker, defender, now],
    )?;
    db.execute(
        "UPDATE active_raids SET protected_until_ms=$1 WHERE attacker=$2 AND defender=$3",
        params![now + 2_700_000, attacker, defender],
    )?;
    Ok(())
}

pub fn restore_cooldowns(
    db: &mut impl GenericClient,
    now: i64,
) -> std::result::Result<(), postgres::Error> {
    db.execute(
        "UPDATE active_raids SET protected_until_ms=$1 WHERE protected_until_ms<0",
        params![now + 2_700_000],
    )?;
    db.execute(
        "INSERT INTO raid_cooldowns(attacker,defender,started_ms)
         SELECT attacker,defender,max(finished) FROM raid_results
         WHERE finished>$1 AND NOT recovery AND NOT shielded GROUP BY attacker,defender ON CONFLICT DO NOTHING",
        params![now - ATTACK_COOLDOWN_MS],
    )?;
    db.execute(
        "UPDATE raid_results SET counter_snapshot=NULL WHERE counter_snapshot IS NOT NULL AND finished<$1",
        params![now - REVENGE_WINDOW_MS],
    )?;
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn presence_does_not_protect_and_attack_cooldown_is_directional() {
    let mut db = crate::db::test_database();
    db.batch_execute(
        "INSERT INTO accounts(id,identity,base_code) VALUES
         ('a','tg:1','aaa'),('b','tg:2','bbb'),('c','tg:3','ccc');",
    )
    .unwrap();
    let now = 100_000;
    mark_online(&mut db, "b", now, false).unwrap();
    mark_online(&mut db, "b", now + 5_000, false).unwrap();
    let first: i64 = db
        .query_one(
            "SELECT expires_ms FROM player_presence WHERE account_id='b'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(first, now + PRESENCE_MS);
    mark_online(&mut db, "b", now + 25_000, false).unwrap();
    assert!(ensure_available(&mut db, "a", "b", now + PRESENCE_MS).is_ok());
    let expired = now + 25_000 + PRESENCE_MS;
    assert!(ensure_available(&mut db, "a", "b", expired).is_ok());
    record_start(&mut db, "a", "b", expired).unwrap();
    assert!(ensure_available(&mut db, "a", "b", expired + ATTACK_COOLDOWN_MS - 1).is_err());
    assert!(ensure_available(&mut db, "b", "a", expired).is_ok());
    assert!(ensure_available(&mut db, "c", "b", expired).is_ok());
    assert!(ensure_available(&mut db, "a", "b", expired + ATTACK_COOLDOWN_MS).is_ok());
}

// The fallback keeps public identities stable for profiles created before nicknames.
const NAME: &str = "coalesce(n.nickname, 'Командир ' || substr(a.base_code,1,4))";

#[derive(Default)]
pub struct SearchTiming {
    pub sql: Duration,
    pub load: Duration,
    pub build: Duration,
    pub projection_hit: Option<bool>,
}

#[cfg(test)]
pub fn find(
    scene: &Scene,
    seed: &str,
    db: &mut impl GenericClient,
    account: &str,
    state: &State,
    skip: Option<&str>,
    now: i64,
) -> Result<(String, Mission)> {
    find_timed(
        scene,
        seed,
        db,
        account,
        state,
        skip,
        now,
        &DefenceCache::default(),
        &mut SearchTiming::default(),
    )
    .map(|found| (found.0, found.1))
}

pub fn find_timed(
    scene: &Scene,
    seed: &str,
    db: &mut impl GenericClient,
    account: &str,
    state: &State,
    skip: Option<&str>,
    now: i64,
    cache: &DefenceCache,
    timing: &mut SearchTiming,
) -> Result<(String, Mission, i64)> {
    if state.resources["level"] < 5 {
        return Err(Error::bad("Сражения доступны с 5 уровня"));
    }
    if skip.is_none() && state.mission.is_some() {
        return Err(Error::bad("Сначала заверши текущий бой"));
    }
    let progress: i64 = db.query_row(
        "SELECT coalesce((SELECT previews FROM pvp_search_progress WHERE account_id=$1),0)",
        params![account],
        |r| r.try_get(0),
    )?;
    let honor = state.systems.as_ref().map_or(0, |s| s.integer("honor"));
    let mut attempted = BTreeSet::new();
    let mut busy_bot = false;
    let mut choose = |radius: i64,
                      unseen: bool,
                      direction: i64|
     -> Result<Option<(String, Mission, i64)>> {
        let sql=format!(
            "SELECT g.account_id,{NAME},b.account_id IS NOT NULL,g.xmin::text::bigint FROM game_profiles g JOIN accounts a ON a.id=g.account_id
             LEFT JOIN account_nicknames n ON n.account_id=a.id
             LEFT JOIN pvp_bots b ON b.account_id=g.account_id
             LEFT JOIN opponent_visits v ON v.attacker=$1 AND v.defender=g.account_id
             WHERE g.account_id<>$1 AND g.base_level>=greatest(5,$2::bigint-$8::bigint) AND g.base_level<=$2::bigint+$8::bigint
             AND (b.account_id IS NULL OR b.enabled)
             AND ($4::text IS NULL OR g.account_id<>$4) AND g.scene_seed=$5
             AND g.truce_until<=$6::bigint/1000
             AND NOT(g.account_id=ANY($9::text[]))
             AND (NOT $10::boolean OR v.attacker IS NULL)
             AND ($11::bigint=0 OR ($11>0 AND g.base_level>=$2+5) OR ($11<0 AND g.base_level<=$2-5))
             AND (b.account_id IS NOT NULL OR NOT EXISTS(
                 SELECT 1 FROM active_raids r WHERE r.protected_until_ms>$6
                    AND r.defender=g.account_id AND r.battle_id IS NOT NULL))
             AND NOT EXISTS(SELECT 1 FROM raid_cooldowns c WHERE c.attacker=$1 AND c.defender=g.account_id AND c.started_ms>$7)
             ORDER BY CASE WHEN $11<>0 OR NOT $10 THEN 0 ELSE abs(g.base_level-$2) END,
                 CASE WHEN $11<>0 THEN md5(g.account_id||$1||$12::bigint::text) END,
                 CASE WHEN $10 THEN b.account_id IS NOT NULL ELSE false END,
                 coalesce(v.last_seen,0),abs(g.base_level-$2),abs(g.base_honor-$3),g.account_id LIMIT 16"
        );
        let exclude: Vec<String> = attempted.iter().cloned().collect();
        let started = Instant::now();
        let candidates = db.query_rows(
            &sql,
            params![
                account,
                state.resources["level"],
                honor,
                skip,
                seed,
                now,
                now - ATTACK_COOLDOWN_MS,
                radius,
                exclude,
                unseen,
                direction,
                progress
            ],
            |r| {
                Ok((
                    r.try_get::<_, String>(0)?,
                    r.try_get::<_, String>(1)?,
                    r.try_get::<_, bool>(2)?,
                    r.try_get::<_, i64>(3)?,
                ))
            },
        )?;
        timing.sql += started.elapsed();
        for (id, name, bot, stamp) in candidates {
            attempted.insert(id.clone());
            if bot && !crate::bots::candidate(db, &id)? {
                busy_bot = true;
                continue;
            }
            // Escrow and production change bot balances without changing its layout.
            // Read the latest small view while holding the bot row lock.
            let (stamp, bot_geometry, projected_balances) = if bot {
                let started = Instant::now();
                let row = db.query_one(
                    "SELECT g.xmin::text::bigint,b.geometry_revision,g.view_state
                     FROM game_profiles g JOIN pvp_bots b USING(account_id) WHERE g.account_id=$1",
                    params![id],
                )?;
                timing.load += started.elapsed();
                (
                    row.try_get(0)?,
                    Some(row.try_get(1)?),
                    crate::profile::raid_balances(row.try_get(2)?)?,
                )
            } else {
                (stamp, None, None)
            };
            let version =
                bot_geometry.map_or(DefenceVersion::Profile(stamp), DefenceVersion::BotGeometry);
            let hit = (!bot || projected_balances.is_some())
                .then(|| cache.get(&id, version))
                .flatten();
            let (projection, stamp, hit) = if let Some(projection) = hit {
                (projection, stamp, true)
            } else {
                let started = Instant::now();
                let row = db.query_opt(
                    "SELECT state,raid_history,xmin::text::bigint,raid_progress,defence_snapshot FROM game_profiles
                     WHERE account_id=$1 AND scene_seed=$2 AND base_level>=5 AND truce_until<=$3::bigint/1000",
                    params![id, seed, now],
                )?;
                timing.load += started.elapsed();
                let Some(row) = row else { continue };
                let started = Instant::now();
                let candidate = crate::profile::journal::decode(
                    row.try_get(0)?,
                    row.try_get(1)?,
                    row.try_get(3)?,
                )?;
                let candidate = if bot {
                    crate::bots::combat_profile(candidate)
                } else {
                    candidate
                };
                let Ok(projection) = live_defence(scene, &candidate, row.try_get(4)?) else {
                    continue;
                };
                let stamp = row.try_get(2)?;
                let version = bot_geometry
                    .map_or(DefenceVersion::Profile(stamp), DefenceVersion::BotGeometry);
                let projection = Arc::new(projection);
                cache.insert(&id, version, projection.clone());
                timing.build += started.elapsed();
                (projection, stamp, false)
            };
            let started = Instant::now();
            let mut balances = if hit {
                projected_balances.unwrap_or(projection.balances)
            } else {
                projection.balances
            };
            if bot {
                crate::bots::project_resources(db, &id, &mut balances, now)?;
            }
            let mission =
                projection.preview(scene, name, state.resources["level"], now, balances)?;
            timing.build += started.elapsed();
            timing.projection_hit = Some(hit);
            return Ok(Some((id, mission, stamp)));
        }
        Ok(None)
    };
    // A committed preview counter makes retries deterministic. Distant visits
    // alternate stronger/weaker sides, roughly once per twelve previews.
    let direction = distant_direction(account, progress);
    if direction != 0 {
        for unseen in [true, false] {
            for side in [direction, -direction] {
                if let Some(found) = choose(128, unseen, side)? {
                    return Ok(found);
                }
            }
        }
    }
    // Expand through nearby unseen levels, then start another local cycle.
    // A lifetime visit history must not turn distant sightseeing into the
    // default match for a player who has already browsed the nearby pool.
    for radius in [0, 1, 2] {
        if let Some(found) = choose(radius, true, 0)? {
            return Ok(found);
        }
    }
    if let Some(found) = choose(2, false, 0)? {
        return Ok(found);
    }
    // Sparse pools can still find a match when no nearby base is available.
    for radius in [4, 8, 16, 32, 64, 128] {
        if let Some(found) = choose(radius, true, 0)? {
            return Ok(found);
        }
    }
    if let Some(found) = choose(128, false, 0)? {
        return Ok(found);
    }
    if busy_bot {
        return Err(Error::retry());
    }
    Err(Error::bad(if skip.is_some() {
        "Других соперников пока нет"
    } else {
        "Сейчас нет доступного противника"
    }))
}

pub(crate) fn distant_direction(account: &str, previews: i64) -> i64 {
    let phase = account.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    }) % 12;
    if previews < 8 || (previews - 8) % 12 != phase as i64 {
        return 0;
    }
    if (previews / 12 + phase as i64) % 2 == 0 {
        1
    } else {
        -1
    }
}

pub fn record_preview(db: &mut impl GenericClient, account: &str) -> Result<()> {
    db.execute(
        "INSERT INTO pvp_search_progress(account_id,previews) VALUES($1,1)
        ON CONFLICT(account_id) DO UPDATE SET previews=pvp_search_progress.previews+1",
        params![account],
    )?;
    Ok(())
}

#[cfg(test)]
#[test]
fn opponent_snapshots_keep_visual_only_upgrades_separate_from_attacker_models() {
    let mut scene =
        Scene::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack"))
            .unwrap();
    let mut defender = State::seed(&scene, "appearance".into()).unwrap();
    let upgrade = scene
        .upgrades
        .as_ref()
        .unwrap()
        .items
        .values()
        .find(|u| u.model(2001).is_some())
        .unwrap()
        .clone();
    scene
        .upgrades
        .as_mut()
        .unwrap()
        .items
        .get_mut(&upgrade.id)
        .unwrap()
        .modifiers
        .retain(|m| m.kind == "model");
    for e in defender.entities.values_mut().filter(|e| e["type"] == 2001) {
        e["isInBattle"] = false.into();
    }
    defender
        .systems
        .as_mut()
        .unwrap()
        .set(format!("Upgrade-{}", upgrade.id), 1);
    let expected = defender.upgraded_model(&scene, 2001).unwrap().to_owned();
    let mission = target(&scene, "Defender".into(), &defender, 10, 1_800_000_000).unwrap();
    let guard = &mission.opponent.as_ref().unwrap().upgraded_guards[&2001];
    assert_eq!(guard.model, expected);
    assert_eq!(
        guard.health,
        scene.combat.as_ref().unwrap().defs[&2001].health
    );
    let mut ctx = scene.clone();
    prepare_rules(&mut ctx, Some(&mission)).unwrap();
    let opened =
        warzone_app_client::battle::Battle::new(ctx.combat.as_ref().unwrap(), RAID, vec![])
            .unwrap();
    let view = opened
        .render_scene_with_models(&ctx, &Default::default())
        .unwrap();
    assert!(
        view.entities
            .iter()
            .any(|e| e.type_id == 2001 && e.archived["visual_model"] == expected)
    );
    // Later changes to the defender do not mutate an already assigned raid.
    defender
        .systems
        .as_mut()
        .unwrap()
        .set(format!("Upgrade-{}", upgrade.id), 0);
    assert_eq!(
        mission.opponent.as_ref().unwrap().upgraded_guards[&2001].model,
        expected
    );
}

#[test]
fn hyenas_use_the_new_range_on_both_raid_sides_and_legacy_raids_still_load() {
    use warzone_app_client::mission::Command;
    let scene =
        Scene::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack"))
            .unwrap();
    let wall = crate::profile::clock() / 1000;
    let mut defender = State::seed(&scene, "hyena-defense".into()).unwrap();
    crate::bots::fixtures::seed(&mut defender, &scene, "ai-armor").unwrap();
    let mut attacker = defender.clone();
    attacker
        .systems
        .as_mut()
        .unwrap()
        .set("Upgrade-11041".into(), 1);

    let place_hyena = |scene: &Scene, state: &State| {
        let battle = &state.mission.as_ref().unwrap().battle;
        let combat = scene.combat.as_ref().unwrap();
        let cell = combat.missions[RAID]
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
            .find(|&cell| battle.placement_cell(combat, cell, 2009).is_some())
            .unwrap();
        state
            .mission_apply_with_entropy(scene, &Command::Place(cell, 2009), wall + 1, || Ok(17))
            .unwrap()
            .0
    };

    for upgraded in [false, true] {
        if upgraded {
            defender
                .systems
                .as_mut()
                .unwrap()
                .set("Upgrade-11041".into(), 1);
        }
        let mission = target(&scene, "Defender".into(), &defender, 14, wall).unwrap();
        let snapshot = &mission.opponent.as_ref().unwrap().upgraded_guards;
        assert_eq!(
            snapshot.get(&2009).map(|d| d.distance),
            upgraded.then_some(5)
        );
        let mut context = scene.clone();
        prepare_rules(&mut context, Some(&mission)).unwrap();
        let opened = attacker
            .mission_apply_with_entropy(&context, &Command::Open(RAID.into()), wall, || Ok(17))
            .unwrap()
            .0;
        let placed = place_hyena(&context, &opened);
        let units = &placed.mission.as_ref().unwrap().battle.units;
        assert!(
            units
                .iter()
                .any(|u| u.id == 2009 && u.enemy && u.distance == 4 + i32::from(upgraded))
        );
        assert!(
            units
                .iter()
                .any(|u| u.id == 2009 && u.own && u.distance == 5)
        );
        placed.validate(&context).unwrap();

        let mut old_mission = mission;
        if let Some(guard) = old_mission
            .opponent
            .as_mut()
            .unwrap()
            .upgraded_guards
            .get_mut(&2009)
        {
            guard.distance -= 1;
        }
        prepare_rules(&mut context, Some(&old_mission)).unwrap();
        let mut old_save = serde_json::to_value(&placed).unwrap();
        let old_battle = old_save["mission"]["battle"].as_object_mut().unwrap();
        old_battle.remove("unit_balance_v3");
        for unit in old_battle.get_mut("units").unwrap().as_array_mut().unwrap() {
            if unit["id"] == 2009 {
                unit["distance"] = (unit["distance"].as_i64().unwrap() - 1).into();
            }
        }
        let old_save: State = serde_json::from_value(old_save).unwrap();
        old_save.validate(&context).unwrap();
        let continued = place_hyena(&context, &old_save);
        let allies: Vec<_> = continued
            .mission
            .as_ref()
            .unwrap()
            .battle
            .units
            .iter()
            .filter(|unit| unit.id == 2009 && unit.own)
            .map(|unit| unit.distance)
            .collect();
        assert_eq!(allies, [4, 4]);
    }
}

pub fn with_status(
    db: &mut impl GenericClient,
    account: &str,
    mut state: State,
    season_end: i64,
) -> Result<State> {
    if let Some(systems) = state.systems.as_mut() {
        let row = db.query_one(
            "SELECT
                (SELECT count(*) FROM raid_results WHERE defender=$1 AND NOT recovery AND NOT shielded AND id>
                    coalesce((SELECT seen_through FROM defence_views WHERE account_id=$1),0)),
                (SELECT nickname FROM account_nicknames WHERE account_id=$1),
                coalesce((SELECT points FROM league_week_scores
                    WHERE account_id=$1 AND season_end=$2),0),
                w.version
             FROM league_week_rules w WHERE w.season_end=$2",
            params![account, season_end],
        )?;
        if let Some(name) = row.try_get::<_, Option<String>>(1)? {
            systems.preferences.insert("playerName".into(), name.into());
        }
        systems.set("pvpUnreadDefences".into(), row.try_get(0)?);
        systems.set("pvpSeasonEnd".into(), season_end);
        systems.set("pvpWeeklyHonor".into(), row.try_get(2)?);
        systems.set("pvpRewardVersion".into(), row.try_get(3)?);
    }
    warzone_app_client::online::update_league(&mut state);
    Ok(state)
}

pub fn history(
    db: &mut impl GenericClient,
    account: &str,
    seed: &str,
    now: i64,
) -> Result<Vec<Defence>> {
    let rows = db.query_rows(
        "SELECT r.id,r.attacker_name,r.won,r.honor,r.coins,r.fuel,r.iron,
            coalesce(d.attacker_level,g.base_level,0),
            coalesce(d.attacker_honor,g.base_honor,0),
            d.stars,r.revenge_of IS NULL AND v.result_id IS NULL AND g.account_id IS NOT NULL AND r.finished>=$3
                AND g.scene_seed=$2 AND g.base_level>=5 AND r.counter_snapshot IS NOT NULL
                AND (r.coins>0 OR r.fuel>0 OR r.iron>0),
            d.attacker_league,
            EXISTS(SELECT 1 FROM raid_replays b WHERE b.result_id=r.id AND b.defender=r.defender AND b.format_version=1)
         FROM raid_results r
         LEFT JOIN raid_details d ON d.result_id=r.id
         LEFT JOIN raid_revenges v ON v.result_id=r.id
         LEFT JOIN game_profiles g ON g.account_id=r.attacker
         WHERE r.defender=$1 AND NOT r.recovery AND NOT r.shielded ORDER BY r.finished DESC,r.id DESC LIMIT 50",
        params![account, seed, now - REVENGE_WINDOW_MS],
        |r| {
            Ok(Defence {
                id: r.try_get(0)?,
                name: r.try_get(1)?,
                won: r.try_get(2)?,
                honor: r.try_get(3)?,
                resources: [
                    r.try_get::<_, i64>(4)? as i32,
                    r.try_get::<_, i64>(5)? as i32,
                    r.try_get::<_, i64>(6)? as i32,
                ],
                level: r.try_get(7)?,
                league: match r.try_get::<_, Option<i64>>(11)? {
                    Some(league) => league as usize,
                    None => league_index(r.try_get(8)?, &LEAGUE_LIMITS),
                },
                stars: r.try_get::<_, Option<i64>>(9)?.map(|n| n as u32),
                can_revenge: r.try_get(10)?,
                can_recover: r.try_get(10)?,
                can_replay: r.try_get(12)?,
            })
        },
    )?;
    db.execute(
        "INSERT INTO defence_views(account_id,seen_through)
         SELECT $1,coalesce(max(id),0) FROM raid_results WHERE defender=$1 AND NOT recovery AND NOT shielded
         ON CONFLICT(account_id) DO UPDATE SET seen_through=excluded.seen_through",
        params![account],
    )?;
    Ok(rows)
}

pub const RANKS: &str = "WITH players AS (
    SELECT g.account_id,a.base_code,g.base_level AS level,
        coalesce(w.points,0) AS honor
    FROM game_profiles g JOIN accounts a ON a.id=g.account_id
    LEFT JOIN league_week_scores w ON w.account_id=g.account_id AND w.season_end=$5
    WHERE g.base_level>=5 AND g.scene_seed=$1
        AND NOT EXISTS(SELECT 1 FROM pvp_bots b WHERE b.account_id=g.account_id)
), leagues AS (
    SELECT *,CASE WHEN honor>=$4 THEN 3 WHEN honor>=$3 THEN 2
        WHEN honor>=$2 THEN 1 ELSE 0 END::bigint AS league FROM players
), ranks AS (
    SELECT *,row_number() OVER (PARTITION BY league ORDER BY honor DESC,level DESC,base_code) AS rank
    FROM leagues
)";

pub fn standings(
    db: &mut impl GenericClient,
    account: &str,
    seed: &str,
    season_end: i64,
) -> Result<Vec<Standing>> {
    let limits = seasons::limits(seasons::version(db, season_end)?)?;
    Ok(db.query_rows(
        &format!(
            "{RANKS} SELECT rank,league,{NAME},level,honor,r.account_id=$6,r.base_code
         FROM ranks r JOIN accounts a ON a.id=r.account_id
         LEFT JOIN account_nicknames n ON n.account_id=a.id
         WHERE rank<=50 OR r.account_id=$6 ORDER BY league,rank",
        ),
        params![
            seed,
            limits[0].1,
            limits[1].1,
            limits[2].1,
            season_end,
            account
        ],
        |r| {
            Ok(Standing {
                rank: r.try_get::<_, i64>(0)? as usize,
                league: r.try_get::<_, i64>(1)? as usize,
                name: r.try_get(2)?,
                level: r.try_get(3)?,
                honor: r.try_get(4)?,
                own: r.try_get(5)?,
                base_code: r.try_get(6)?,
            })
        },
    )?)
}

pub fn visit(
    scene: &Scene,
    db: &mut impl GenericClient,
    account: &str,
    code: &str,
    seed: &str,
    now: i64,
) -> Result<BaseVisit> {
    let row = db
        .query_opt(
            &format!(
                "SELECT {NAME},g.state,g.raid_history,g.raid_progress,
                    EXISTS(SELECT 1 FROM pvp_bots b WHERE b.account_id=g.account_id)
                FROM game_profiles g JOIN accounts a ON a.id=g.account_id
                LEFT JOIN account_nicknames n ON n.account_id=a.id
                WHERE a.base_code=$1 AND a.id<>$2 AND g.scene_seed=$3 AND
                    (g.base_level>=5 OR EXISTS (
                        SELECT 1 FROM friendships f WHERE f.status=1
                          AND LEAST(f.requester,f.recipient)=LEAST(a.id,$2)
                          AND GREATEST(f.requester,f.recipient)=GREATEST(a.id,$2)
                    ))"
            ),
            params![code, account, seed],
        )?
        .ok_or_else(|| Error::bad("База игрока недоступна"))?;
    let name = row.try_get(0)?;
    let defender =
        crate::profile::journal::decode(row.try_get(1)?, row.try_get(2)?, row.try_get(3)?)?;
    let defender = if row.try_get::<_, bool>(4)? {
        crate::bots::combat_profile(defender)
    } else {
        defender
    };
    BaseVisit::snapshot(scene, &defender, name, now).map_err(Error::internal)
}

pub fn use_revenge(db: &mut impl GenericClient, account: &str, now: i64) -> Result<()> {
    let open: Option<(i64, i64)> = db.query_optional(
        "SELECT a.result_id,r.finished FROM active_revenges a
         JOIN raid_results r ON r.id=a.result_id WHERE a.account_id=$1",
        params![account],
        |r| Ok((r.try_get(0)?, r.try_get(1)?)),
    )?;
    if let Some((result, finished)) = open {
        if finished < now - REVENGE_WINDOW_MS {
            return Err(Error::bad("Срок реванша истёк"));
        }
        db.execute(
            "INSERT INTO raid_revenges(result_id) VALUES($1)",
            params![result],
        )?;
        drop_revenge_preview(db, account)?;
    }
    Ok(())
}

/// Cancelling or switching a preview must not consume the one attempt.
pub fn drop_revenge_preview(db: &mut impl GenericClient, account: &str) -> Result<()> {
    db.execute(
        "DELETE FROM active_revenges WHERE account_id=$1",
        params![account],
    )?;
    Ok(())
}

pub fn settle(
    db: &mut impl GenericClient,
    scene: &Scene,
    attacker: &str,
    defender: &str,
    state: &State,
    mission: &Mission,
    now_ms: i64,
    season_end: i64,
) -> Result<i64> {
    let session = state
        .mission
        .as_ref()
        .ok_or_else(|| Error::internal("Raid result without mission"))?;
    let won = session.battle.result.as_deref() == Some("win");
    let stars = session
        .battle
        .pvp_score()
        .ok_or_else(|| Error::internal("Raid result without score"))?
        .stars as usize;
    let terms = mission
        .opponent
        .as_ref()
        .ok_or_else(|| Error::internal("Missing raid terms"))?;
    let honor = -terms.honor[if won { stars } else { 0 }];
    let loot = session
        .battle
        .pvp
        .as_ref()
        .ok_or_else(|| Error::internal("Raid result without loot"))?
        .stolen();
    // Resuming an expired battle must not bypass a newer shield or a new
    // battle's exclusive window. The attacker keeps their saved turn history.
    // Bot wallets have their own reservations and must always settle them.
    let shielded: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM active_raids ar
         JOIN game_profiles d ON d.account_id=ar.defender
         WHERE ar.attacker=$1 AND ar.defender=$2 AND ar.protected_until_ms<=$3
           AND NOT EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=$2)
           AND (d.truce_until>$3::bigint/1000 OR EXISTS(
               SELECT 1 FROM active_raids r WHERE r.defender=$2 AND r.attacker<>$1
                 AND r.battle_id IS NOT NULL AND r.protected_until_ms>$3)))",
        params![attacker, defender, now_ms],
        |r| r.try_get(0),
    )?;
    if shielded {
        let result = db.query_row(
            &format!("INSERT INTO raid_results(attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron,shielded)
                SELECT $1,$2,{NAME},$3,$4,0,0,0,0,true FROM accounts a
                LEFT JOIN account_nicknames n ON n.account_id=a.id WHERE a.id=$1 RETURNING id"),
            params![attacker,defender,now_ms,!won], |r|r.try_get(0),
        )?;
        seasons::score(db, attacker, season_end, -honor)?;
        return Ok(result);
    }
    crate::bots::lock_wallet(db, defender)?;
    let row = db.query_one(
        "SELECT revision,state,raid_history,raid_progress,raid_history_revision FROM game_profiles WHERE account_id=$1",
        params![defender],
    )?;
    let revision: i64 = row.try_get(0)?;
    let (mut target, boundary) = crate::profile::journal::decode_checkpoint(
        row.try_get(1)?,
        row.try_get(2)?,
        row.try_get(3)?,
        row.try_get(4)?,
    )?;
    let before = target.clone();
    let mut deducted = [0; 3];
    let bot = crate::bots::refund(db, attacker, defender, &mut target, loot, now_ms)?;
    if !bot {
        // Defenders are combat copies. Only building damage carries over to
        // the defending base when the raid is settled.
        target
            .record_pvp_building_damage(
                scene,
                session
                    .battle
                    .units
                    .iter()
                    .filter(|u| !u.own && u.kind == "building" && u.hp <= 0)
                    .map(|u| (u.uid.as_str(), u.id)),
                now_ms / 1000,
            )
            .map_err(Error::internal)?;
    }
    for (i, key) in RESOURCES.into_iter().enumerate() {
        if bot {
            deducted[i] = loot[i];
            continue;
        }
        let balance = target
            .resources
            .get_mut(key)
            .ok_or_else(|| Error::internal("Missing defender resource"))?;
        deducted[i] = (*balance).min(i64::from(loot[i])) as i32;
        *balance -= i64::from(deducted[i]);
    }
    let preferences = target
        .systems
        .as_mut()
        .ok_or_else(|| Error::internal("Missing defender preferences"))?;
    if won && !bot {
        let expiry = (now_ms / 1000 + DEFENCE_TRUCE_SECONDS).max(preferences.integer("truceUntil"));
        preferences.set("truceUntil".into(), expiry);
    }
    let counted = if won {
        "pvpPassiveLosts"
    } else {
        "pvpPassiveWins"
    };
    preferences.set(counted.into(), preferences.integer(counted) + 1);
    if !won {
        preferences.achievement("defend_base", 1, false);
    }
    let prior = preferences.integer("honor");
    let next = (prior + honor).max(0);
    preferences.set("honor".into(), next);
    target.restore_defence_achievement();
    warzone_app_client::online::update_league(&mut target);
    target.sync_preferences();
    let name: String = db.query_row(
        &format!("SELECT {NAME} FROM accounts a LEFT JOIN account_nicknames n ON n.account_id=a.id WHERE a.id=$1"),
        params![attacker],
        |r| r.try_get(0),
    )?;
    let result: i64 = db.query_row("INSERT INTO raid_results(attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron,revenge_of,counter_snapshot)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,(SELECT revenge_of FROM active_raids WHERE attacker=$1),
           CASE WHEN $7::bigint>0 OR $8::bigint>0 OR $9::bigint>0 THEN (SELECT counter_snapshot FROM active_raids WHERE attacker=$1 AND defender=$2) END) RETURNING id",
        params![attacker,defender,name,now_ms,!won,next-prior,i64::from(deducted[0]),i64::from(deducted[1]),i64::from(deducted[2])], |row| row.try_get(0))?;
    let attacker_honor = seasons::score(db, attacker, season_end, -honor)?;
    seasons::score(db, defender, season_end, honor)?;
    let limits = seasons::limits(seasons::version(db, season_end)?)?;
    let attacker_league = league_index(attacker_honor, limits) as i64;
    db.execute(
        "INSERT INTO raid_details(result_id,attacker_level,attacker_honor,stars,attacker_league) VALUES($1,$2,$3,$4,$5)",
        params![result, state.resources["level"], attacker_honor, stars as i64, attacker_league],
    )?;
    // A connected owner must refresh their wallet, shield and unread history
    // even if the attack destroyed no buildings. Bot wallets use escrow.
    if !bot {
        // A retry of the defender's last command must not send a stale snapshot
        // back to the browser. The new revision forces a fresh profile instead.
        db.execute(
            "DELETE FROM profile_action_receipts WHERE account_id=$1",
            params![defender],
        )?;
    }
    crate::profile::journal::write(
        db,
        defender,
        u64::try_from(revision + i64::from(!bot)).map_err(Error::internal)?,
        &before,
        &mut target,
        boundary,
    )?;
    Ok(result)
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn defender_repairs_raid_ruins_after_a_saved_one_second_animation() {
    use warzone_app_client::{
        Camera,
        battle::Battle,
        mission::Session,
        online::{Operation, Timer},
        world::SE,
        world_markers,
    };

    let mut db = crate::db::test_database();
    db.batch_execute(
        "INSERT INTO accounts(id,identity,base_code) VALUES
         ('attacker','tg:1','aaa'),('defender','tg:2','bbb');",
    )
    .unwrap();
    let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
    let scene = Scene::load(&pack).unwrap();
    let mut defender = State::seed(&scene, "repair-test".into()).unwrap();
    defender.resources.insert("playMoney".into(), 20_000);
    let mut wall = 1_800_000_000;
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| defender.placement_type(&scene, 1007, "", x, y, SE).is_ok())
        .unwrap();
    defender = defender
        .buy_building(&scene, 1007, x, y, SE, wall, || Ok(41))
        .unwrap()
        .0;
    let oil = defender.selected.clone().unwrap();
    wall += defender.entities[&oil]["buildTotalTime"].as_i64().unwrap() + 1;
    defender = defender
        .finish_construction(&scene, &oil, wall, || Ok(99))
        .unwrap()
        .0;
    let recipe = 1008;
    let command = warzone_app_client::production::Command::Start {
        uid: oil.clone(),
        recipe,
    };
    defender = defender.apply(&scene, &command, wall, || Ok(99)).unwrap().0;
    let economy = scene.economy.as_ref().unwrap();
    let fuel_capacity = defender.capacity(economy, "fuel");
    defender.resources.insert("fuel".into(), fuel_capacity);
    defender.sync_preferences();
    wall += economy.recipes[&recipe].seconds + 1;
    assert!(
        defender
            .collection_capacity_prompt(&scene, &oil, defender.clock(economy, wall).unwrap())
            .is_some()
    );
    let intact_art: Vec<_> = defender
        .catalog_entity(&scene, &defender.entities[&oil], None)
        .unwrap()
        .tracks
        .into_iter()
        .map(|t| t.texture)
        .collect();
    db.execute(
        "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
         VALUES('defender',7,$1,$2,0,$3)",
        params![
            serde_json::to_string(&defender).unwrap(),
            defender.resources["level"],
            defender.seed_sha256
        ],
    )
    .unwrap();

    let mission = target(&scene, "Defender".into(), &defender, 5, wall).unwrap();
    let mut context = scene.clone();
    warzone_app_client::online::install_raid(&mut context, mission.clone()).unwrap();
    let mut battle = Battle::new(context.combat.as_ref().unwrap(), RAID, vec![]).unwrap();
    let hq = battle
        .units
        .iter()
        .find(|u| u.id == 1000)
        .unwrap()
        .uid
        .clone();
    let guard = battle
        .units
        .iter()
        .find(|u| u.enemy && u.kind == "unit")
        .unwrap()
        .uid
        .clone();
    for unit in battle
        .units
        .iter_mut()
        .filter(|u| u.uid == hq || u.uid == oil || u.uid == guard)
    {
        unit.hp = 0;
    }
    battle.result = Some("win".into());
    let mut attacker = State::seed(&scene, "repair-test".into()).unwrap();
    attacker.mission = Some(Session {
        upgrade_classes: None,
        camera_serial: 0,
        camera: scene.camera,
        id: "repair-test".into(),
        opened: 1,
        reward_eligible: false,
        battle,
    });
    let mut tx = db.transaction().unwrap();
    seasons::pin_schedule(&mut tx, 2_000_000_000, 1).unwrap();
    settle(
        &mut tx,
        &scene,
        "attacker",
        "defender",
        &attacker,
        &mission,
        (wall + 1) * 1000,
        2_000_000_000,
    )
    .unwrap();
    tx.commit().unwrap();
    let row = db
        .query_one(
            "SELECT revision,state FROM game_profiles WHERE account_id='defender'",
            &[],
        )
        .unwrap();
    assert_eq!(row.get::<_, i64>(0), 8);
    let damaged: State = serde_json::from_str(&row.get::<_, String>(1)).unwrap();
    damaged.validate(&scene).unwrap();
    assert_eq!(damaged.entities[&guard], defender.entities[&guard]);
    assert!(damaged.repair_pending(&scene, &hq));
    assert!(damaged.repair_pending(&scene, &oil));
    assert!(
        damaged
            .collection_capacity_prompt(&scene, &oil, damaged.clock(economy, wall + 1).unwrap())
            .is_none()
    );
    assert_eq!(
        damaged
            .entities
            .values()
            .filter(|e| e["state"] == 0 && e["isDeleted"] == false && e["type"] == 1003)
            .count(),
        0
    );
    let ruins = damaged
        .world_entities(&scene)
        .unwrap()
        .into_iter()
        .find(|e| e.uid == oil)
        .unwrap();
    assert_ne!(
        ruins
            .tracks
            .iter()
            .map(|t| t.texture.clone())
            .collect::<Vec<_>>(),
        intact_art
    );
    let [x, y] = scene.projection.project(ruins.x, ruins.y);
    let mut world = scene.clone();
    let [fx, fy, _, _] = ruins.footprint();
    let [left, top, width, _] = ruins.tracks.last().unwrap().frames[0][0].rect;
    let upper = [x + left + width * 0.9, y + top + 4.];
    let [tile_x, tile_y] = scene.projection.inverse(upper[0], upper[1]);
    assert!(tile_x < fx - 0.5 || tile_y < fy - 0.5);
    world.entities = vec![ruins];
    let ruin_camera = Camera {
        x,
        y,
        zoom: 1.,
        width: 960,
        height: 640,
    };
    assert_eq!(world.pick(&ruin_camera, ruin_camera.screen(upper)), Some(0));

    let at = (wall + 2) * 1000 + 123;
    let repair = Operation::Repair(oil.clone());
    let timer = Operation::Settle(Timer::BuildingRepairs);
    let (pending, _) = repair
        .apply(&damaged, &scene, at, || panic!("early bonus"))
        .unwrap()
        .unwrap();
    assert_eq!(pending.entities[&oil]["state"], 0);
    let pending: State = serde_json::from_slice(&serde_json::to_vec(&pending).unwrap()).unwrap();
    pending.validate(&scene).unwrap();
    assert!(repair.apply(&pending, &scene, at + 10, || Ok(0)).is_err());
    assert!(
        timer
            .apply(&pending, &scene, at + 999, || panic!("early bonus"))
            .unwrap()
            .is_none()
    );

    let [x, y, zoom] = scene.camera;
    let camera = Camera {
        x,
        y,
        zoom,
        width: 1280,
        height: 720,
    };
    let game_ms = pending.callback_game_ms(&scene, at + 500).unwrap();
    let mut playback = world_markers::Playback::default();
    playback.update_ms(&scene, &pending, game_ms, 0.5);
    let view = world_markers::build_animated(
        &scene,
        &pending,
        &camera,
        game_ms / 1000,
        Some(&playback),
        0.5,
    );
    assert!(
        view.draws
            .iter()
            .any(|d| d.node.id == format!("world:{oil}:gather:caption_txt"))
    );
    assert!(
        view.draws
            .iter()
            .any(|d| d.node.id == format!("world:{oil}:gather:progressbar") && d.clip.is_some())
    );
    let (repaired, _) = timer
        .apply(&pending, &scene, at + 1000, || Ok(0))
        .unwrap()
        .unwrap();
    assert_eq!(repaired.entities[&oil]["state"], 3);
    assert_eq!(repaired.resources["exp"], damaged.resources["exp"] + 1);
    let mut rewards = warzone_app_client::reward_effects::Playback::default();
    rewards.initialize(pending.revision);
    rewards.update(&scene, &repaired, 1.);
    rewards.update(&scene, &repaired, 1.1);
    let mut drops = warzone_app_client::interface::View::default();
    rewards.draw(&mut drops, &scene, &repaired, &camera, 1.1);
    assert!(
        drops
            .draws
            .iter()
            .any(|d| d.node.id.starts_with("bonus:2:"))
    );
    assert!(
        drops
            .draws
            .iter()
            .all(|d| d.node.id.starts_with("bonus:2:"))
    );
    assert_eq!(drops.hits.len(), 1);
    for key in ["playMoney", "fuel", "iron", "realMoney"] {
        assert_eq!(repaired.resources[key], damaged.resources[key]);
    }
    assert!(repaired.repair_pending(&scene, &hq));
    assert!(
        timer
            .apply(&repaired, &scene, at + 2000, || panic!("duplicate bonus"))
            .unwrap()
            .is_none()
    );
}

#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn defence_settlement_updates_honor_and_achievement_for_both_outcomes() {
    use warzone_app_client::{battle::Battle, mission::Session};

    let mut db = crate::db::test_database();
    db.batch_execute(
        "INSERT INTO accounts(id,identity,base_code) VALUES
         ('attacker','tg:1','aaa'),('defender','tg:2','bbb');",
    )
    .unwrap();
    let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
    let scene = Scene::load(&pack).unwrap();
    let mut state = State::seed(&scene, "test-defence".into()).unwrap();
    let combat = scene.combat.as_ref().unwrap();
    let mut mission = combat.missions["pvptutorial_1"].clone();
    mission.opponent = Some(Opponent {
        recovery: None,
        name: "Defender".into(),
        level: 5,
        resources: [0; 3],
        loot_divisor: None,
        honor: [-100, 30, 60, 100],
        upgraded_guards: Default::default(),
        inactive_buildings: vec![],
        unfinished_buildings: Default::default(),
        construction_stages: Default::default(),
    });
    let mut battle = Battle::new(combat, "pvptutorial_1", vec![]).unwrap();
    battle
        .units
        .iter_mut()
        .find(|unit| unit.id == 1000)
        .unwrap()
        .hp = 0;
    battle.result = Some("win".into());
    let stars = battle.pvp_score().unwrap().stars as usize;
    assert!(stars == 1 || stars == 2);
    state.mission = Some(Session {
        upgrade_classes: None,
        camera_serial: 0,
        camera: scene.camera,
        id: "test-defence".into(),
        opened: 1,
        reward_eligible: false,
        battle,
    });
    let season = 2_000_000_000i64;
    seasons::pin_schedule(&mut db, season, 1).unwrap();
    for attacker_won in [true, false] {
        state.mission.as_mut().unwrap().battle.result =
            Some(if attacker_won { "win" } else { "lose" }.into());
        let cost = mission.opponent.as_ref().unwrap().honor[if attacker_won { stars } else { 0 }];
        for (lifetime, weekly) in [(120i64, 100i64), (20, 17), (0, 0)] {
            let mut defender = State::seed(&scene, "test-defence".into()).unwrap();
            let prior_truce = match lifetime {
                120 => 1_800_000_000 + 24 * 3600,
                20 => 1_800_000_000 + 2 * 3600,
                _ => 0,
            };
            defender
                .systems
                .as_mut()
                .unwrap()
                .set("truceUntil".into(), prior_truce);
            defender
                .systems
                .as_mut()
                .unwrap()
                .set("honor".into(), lifetime);
            defender
                .systems
                .as_mut()
                .unwrap()
                .set("pvpPassiveWins".into(), 5);
            db.execute(
            "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
             VALUES('defender',0,$1,$2,$3,$4)
             ON CONFLICT(account_id) DO UPDATE SET state=excluded.state,
                base_level=excluded.base_level,base_honor=excluded.base_honor,scene_seed=excluded.scene_seed",
            params![serde_json::to_string(&defender).unwrap(), defender.resources["level"],
                lifetime, defender.seed_sha256],
        )
        .unwrap();
            db.execute(
                "INSERT INTO league_week_scores VALUES($1,'defender',$2)
             ON CONFLICT(season_end,account_id) DO UPDATE SET points=excluded.points",
                params![season, weekly],
            )
            .unwrap();
            settle(
                &mut db,
                &scene,
                "attacker",
                "defender",
                &state,
                &mission,
                1_800_000_000_000,
                season,
            )
            .unwrap();
            let expected = (lifetime - cost).max(0);
            let saved: State = db
                .query_row(
                    "SELECT state FROM game_profiles WHERE account_id='defender'",
                    &[],
                    |r| r.try_get::<_, String>(0),
                )
                .map(|json| serde_json::from_str(&json).unwrap())
                .unwrap();
            let shield = if attacker_won {
                1_800_000_000 + 8 * 3600
            } else {
                0
            };
            assert_eq!(saved.truce_until(), prior_truce.max(shield));
            let preferences = saved.systems.unwrap();
            assert_eq!(preferences.integer("honor"), expected);
            let wins = 5 + i64::from(!attacker_won);
            assert_eq!(preferences.integer("pvpPassiveWins"), wins);
            assert_eq!(
                preferences.integer("pvpPassiveLosts"),
                i64::from(attacker_won)
            );
            assert_eq!(
                preferences.preferences["achievements"]["defend_base"]["progress"],
                wins
            );
            assert_eq!(
                db.query_one(
                    "SELECT base_honor FROM game_profiles WHERE account_id='defender'",
                    &[]
                )
                .unwrap()
                .get::<_, i64>(0),
                expected
            );
            assert_eq!(
                seasons::points(&mut db, "defender", season).unwrap(),
                (weekly - cost).max(0)
            );
            let (won, shown): (bool, i64) = db
                .query_row(
                    "SELECT won,honor FROM raid_results ORDER BY id DESC LIMIT 1",
                    &[],
                    |r| Ok((r.try_get(0)?, r.try_get(1)?)),
                )
                .unwrap();
            assert_eq!((won, shown), (!attacker_won, expected - lifetime));
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn only_incoming_raids_block_players_and_bots_can_defend_independently() {
    let mut db = crate::db::test_database();
    db.batch_execute("INSERT INTO accounts(id,identity,base_code) VALUES ('a','tg:1','aaa'),('b','tg:2','bbb'),('c','tg:3','ccc');
      INSERT INTO raid_replays(attacker,defender,started_ms,format_version,rules_version,scene_seed,mission,deployment)
      VALUES('b','c',0,1,'test','test','{}','{}');
      INSERT INTO active_raids(attacker,defender,mission,protected_until_ms,battle_id)
      SELECT 'b','c','{}',1000000,battle_id FROM raid_replays;").unwrap();
    let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
    let scene = Scene::load(&pack).unwrap();
    let mut state = State::seed(&scene, "test".into()).unwrap();
    state.resources.insert("level".into(), 5);
    db.execute(
        "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
         VALUES('b',0,$1,5,0,'test')",
        params![serde_json::to_string(&state).unwrap()],
    )
    .unwrap();
    assert!(find(&scene, "test", &mut db, "a", &state, None, 999_999).is_ok());
    assert!(ensure_available(&mut db, "a", "b", 999_999).is_ok());
    assert!(ensure_available(&mut db, "a", "c", 999_999).is_err());
    assert!(ensure_available(&mut db, "a", "c", 1_000_000).is_ok());
    db.batch_execute("UPDATE active_raids SET protected_until_ms=0")
        .unwrap();
    restore_cooldowns(&mut db, 100).unwrap();
    assert!(ensure_available(&mut db, "a", "c", 100).is_ok());
    db.batch_execute("UPDATE active_raids SET protected_until_ms=-1")
        .unwrap();
    restore_cooldowns(&mut db, 100).unwrap();
    assert!(ensure_available(&mut db, "a", "c", 101).is_err());
    db.batch_execute("INSERT INTO pvp_bots(account_id,level,slot,generator_version,generation_seed,style,resource_caps,production_per_hour,updated_ms)
                   VALUES('c',5,0,1,'test','test','[100,100,100]','[0,0,0]',100)").unwrap();
    assert!(ensure_available(&mut db, "a", "c", 101).is_ok());
    db.batch_execute("INSERT INTO raid_cooldowns VALUES ('a','c',100)")
        .unwrap();
    assert!(ensure_available(&mut db, "a", "c", 101).is_err());
}

#[cfg(test)]
#[test]
#[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
fn starting_after_a_long_preview_refreshes_the_full_battle_protection() {
    let mut db = crate::db::test_database();
    db.batch_execute("INSERT INTO accounts(id,identity,base_code) VALUES ('a','tg:1','aaa'),('b','tg:2','bbb'),('c','tg:3','ccc');
        INSERT INTO raid_replays(attacker,defender,started_ms,format_version,rules_version,scene_seed,mission,deployment)
        VALUES('a','b',0,1,'test','test','{}','{}');
        INSERT INTO active_raids(attacker,defender,mission,protected_until_ms,battle_id)
        SELECT 'a','b','{}',0,battle_id FROM raid_replays;").unwrap();
    let start = 7_200_000i64;
    record_start(&mut db, "a", "b", start).unwrap();
    let until = start + 2_700_000;
    assert!(ensure_available(&mut db, "c", "a", until - 1).is_ok());
    assert!(ensure_available(&mut db, "c", "b", until - 1).is_err());
    assert!(ensure_available(&mut db, "c", "b", until).is_ok());
}

#[test]
fn level_based_honor_discounts_wins_against_much_weaker_bases() {
    assert_eq!(honor_for_levels(100, 10, 10), [-100, 33, 67, 100]);
    assert_eq!(honor_for_levels(100, 20, 15), [-152, 10, 21, 31]);
    assert_eq!(honor_for_levels(100, 20, 10), [-182, 2, 5, 7]);
    assert_eq!(honor_for_levels(100, 20, 5), [-194, 1, 1, 2]);
    assert_eq!(honor_for_levels(100, 30, 10), [-197, 1, 1, 1]);
    assert_eq!(honor_for_levels(100, 10, 20), [-18, 61, 121, 182]);
    for stake in [30, 100, 250] {
        let mut previous = 0;
        for defender in 1..=100 {
            let terms = honor_for_levels(stake, 20, defender);
            assert!(terms[0] < 0 && terms[1] > 0 && terms[1] <= terms[2] && terms[2] <= terms[3]);
            assert!(terms[3] >= previous);
            previous = terms[3];
            let reverse = honor_for_levels(stake, defender, 20);
            if 20 - defender >= 5 {
                assert!(terms[3] <= -reverse[0]);
            } else {
                assert_eq!(terms[3], -reverse[0]);
            }
        }
    }
    assert_eq!(honor_for_levels(250, i64::MAX, i64::MIN), [-495, 1, 1, 1]);
}

#[test]
fn raid_restores_previous_pvp_ruins_and_keeps_other_construction_destructible() {
    use warzone_app_client::{battle::Battle, world::SE};

    let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
    let mut scene = Scene::load(&pack).unwrap();
    let mut defender = State::seed(&scene, "raid-construction-test".into()).unwrap();
    defender.resources.extend([
        ("playMoney".into(), 20_000),
        ("fuel".into(), 50),
        ("iron".into(), 10),
        ("level".into(), 5),
        ("exp".into(), 340),
    ]);
    defender.sync_preferences();
    let wall = 1_800_000_000;
    let ruined = defender
        .entities
        .iter()
        .find(|(_, e)| e["type"] == 1003)
        .unwrap()
        .0
        .clone();
    let hq = defender
        .entities
        .iter()
        .find(|(_, e)| e["type"] == 1000)
        .unwrap()
        .0
        .clone();
    defender
        .record_pvp_building_damage(&scene, [(ruined.as_str(), 1003), (hq.as_str(), 1000)], wall)
        .unwrap();
    let id = 1021;
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| defender.placement_type(&scene, id, "", x, y, SE).is_ok())
        .unwrap();
    let (mut defender, _) = defender
        .buy_building(&scene, id, x, y, SE, wall, || Ok(41))
        .unwrap();
    let site = defender.selected.clone().unwrap();
    let duration = defender.entities[&site]["buildTotalTime"].as_i64().unwrap();
    assert!(duration > 1 && defender.construction_pending(&scene, &site));

    let mut mission = target(&scene, "Defender".into(), &defender, 5, wall).unwrap();
    let preview = mission.opponent.as_ref().unwrap();
    for uid in [&ruined, &hq] {
        assert_eq!(defender.entities[uid]["state"], 0);
        assert!(mission.entities.iter().any(|e| &e.uid == uid));
        assert!(!preview.inactive_buildings.iter().any(|e| &e.uid == uid));
        assert!(!preview.unfinished_buildings.contains(uid));
    }
    assert!(!preview.inactive_buildings.iter().any(|e| e.uid == site));
    assert!(mission.entities.iter().any(|e| e.uid == site));
    assert_eq!(preview.construction_stages[&site], 1);
    let projection = project_defence(&scene, &defender).unwrap();
    for later in [wall + duration / 2, wall + duration + 1] {
        let preview = projection
            .preview(
                &scene,
                "Defender".into(),
                5,
                later * 1000,
                projection.balances,
            )
            .unwrap()
            .opponent
            .unwrap();
        assert_eq!(preview.construction_stages[&site], 2);
    }

    let probe = "test-invader";
    mission.entities.push(SeedEntity {
        uid: probe.into(),
        id: 2005,
        x: x as f64 + 1.,
        y: y as f64,
        d: "nw".into(),
        fraction: "player".into(),
    });
    let mission = serde_json::from_value(serde_json::to_value(mission).unwrap()).unwrap();
    warzone_app_client::online::install_raid(&mut scene, mission).unwrap();
    let combat = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(combat, RAID, vec![]).unwrap();
    for uid in [&ruined, &hq] {
        let restored = &battle.units[battle.index(uid).unwrap()];
        assert!(restored.player_target());
        assert_eq!(restored.hp, combat.defs[&restored.id].health);
    }
    assert_eq!(battle.pvp_score().unwrap().destroyed, 0);
    let target = battle.index(&site).unwrap();
    assert!(battle.units[target].player_target());
    assert!(combat.defs[&id].attack > 0);
    assert_eq!(battle.units[target].attack, 0);
    assert_eq!(battle.units[target].hp, combat.defs[&id].health);
    let [cx, cy] = battle.units[target].cell();
    assert_eq!(
        battle.collisions(combat)[(cx * GRID + cy) as usize].id(),
        id
    );
    let view = battle
        .render_scene_with_models(&scene, &Default::default())
        .unwrap();
    let building = view.entities.iter().find(|e| e.uid == site).unwrap();
    assert_eq!(building.archived["state"], 1);
    let scaffold = &scene.world.as_ref().unwrap().catalog[&id].stages[&1][&SE];
    assert_eq!(
        building.tracks.last().unwrap().texture,
        scaffold.last().unwrap().texture
    );

    let view_before = view;
    let units_before = battle.units.clone();
    battle.phase = "battle".into();
    let attacker = battle.index(probe).unwrap();
    battle.units[attacker].own = true;
    battle.units[target].hp = 1;
    assert!(battle.player_attack(combat, attacker, target).unwrap());
    assert!(battle.units[target].hp <= 0);
    assert!(battle.units[target].damaged);
    assert_eq!(battle.pvp_score().unwrap().destroyed, 1);
    let view = battle
        .render_scene_with_models(&scene, &Default::default())
        .unwrap();
    let mut after = defender.clone();
    after.mission = Some(warzone_app_client::mission::Session {
        id: "render-check".into(),
        opened: wall,
        camera: [0.; 3],
        camera_serial: 0,
        upgrade_classes: None,
        reward_eligible: false,
        battle: battle.clone(),
    });
    let incremental = after
        .update_mission_scene(&scene, &view_before, &units_before)
        .unwrap();
    assert_eq!(
        serde_json::to_value(&incremental.entities).unwrap(),
        serde_json::to_value(&view.entities).unwrap()
    );
    let ruin = view.entities.iter().find(|e| e.uid == site).unwrap();
    assert_eq!(ruin.archived["state"], 0);
    assert_ne!(
        ruin.tracks.last().unwrap().texture,
        scaffold.last().unwrap().texture
    );
    assert!(
        defender
            .record_pvp_building_damage(&scene, [(site.as_str(), id)], wall + 1)
            .unwrap()
    );
    assert_eq!(defender.entities[&site]["state"], 0);
    defender.validate(&scene).unwrap();
    let started = defender.entities[&site]["buildStartTime"].clone();
    let (repaired, _) = defender
        .repair_building(&scene, &site, wall + 2, || Ok(15))
        .unwrap();
    assert!(repaired.construction_pending(&scene, &site));
    assert_eq!(repaired.entities[&site]["buildStartTime"], started);
    let (ready, _) = repaired
        .finish_construction(&scene, &site, wall + duration + 1, || Ok(88))
        .unwrap();
    assert_eq!(ready.entities[&site]["state"], 3);
}

#[test]
fn opponent_snapshot_uses_attacker_level_for_match_preview() {
    let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
    let scene = Scene::load(&pack).unwrap();
    let mut defender = State::seed(&scene, "honor-level-test".into()).unwrap();
    defender.resources.insert("level".into(), 10);
    let equal = target(&scene, "Target".into(), &defender, 10, 1_800_000_000)
        .unwrap()
        .opponent
        .unwrap();
    let overlevel = target(&scene, "Target".into(), &defender, 20, 1_800_000_000)
        .unwrap()
        .opponent
        .unwrap();
    let underlevel = target(&scene, "Target".into(), &defender, 5, 1_800_000_000)
        .unwrap()
        .opponent
        .unwrap();
    assert!(overlevel.honor[3] < equal.honor[3] && equal.honor[3] < underlevel.honor[3]);
    assert!(overlevel.honor[0] < equal.honor[0] && equal.honor[0] < underlevel.honor[0]);
    for entity in defender.entities.values_mut() {
        let id = entity["type"].as_u64().unwrap_or_default() as u32;
        if scene
            .combat
            .as_ref()
            .unwrap()
            .defs
            .get(&id)
            .is_some_and(|d| d.group == "units")
        {
            entity["isDeleted"] = true.into();
        }
    }
    let empty = target(&scene, "Target".into(), &defender, 5, 1_800_000_000)
        .unwrap()
        .opponent
        .unwrap();
    assert!(empty.honor[3] < underlevel.honor[3] && empty.honor[3] <= 18);
    let restored: Opponent =
        serde_json::from_str(&serde_json::to_string(&overlevel).unwrap()).unwrap();
    assert_eq!(restored.honor, overlevel.honor);
}

#[test]
fn coastal_raid_highlights_and_placement_follow_the_same_water_mask() {
    use warzone_app_client::{
        battle::{ArmyUnit, Battle},
        world::{SE, expansion_position},
    };
    let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
    let mut scene = Scene::load(&pack).unwrap();
    let mut state = State::seed(&scene, "coastal-raid".into()).unwrap();
    let plot = |p| {
        (1..1024)
            .find(|&n| expansion_position(n) == Ok(p))
            .unwrap()
            .to_string()
    };
    // Two adjacent plots leave a 3-cell landing strip across the shoreline.
    let owned = state
        .systems
        .as_mut()
        .unwrap()
        .preferences
        .get_mut("expansionsMap")
        .unwrap()
        .as_object_mut()
        .unwrap();
    for x in [6, 7] {
        owned.insert(plot([x, 8]), 1.into());
        owned.remove(&plot([x, 9]));
    }
    let mission = target(&scene, "Coast".into(), &state, 5, 2_000_000_000).unwrap();
    let painted: BTreeSet<_> = mission
        .landing_highlights()
        .into_iter()
        .flat_map(|[x, y, w, h]| {
            (x as i32..(x + w) as i32)
                .flat_map(move |a| (y as i32..(y + h) as i32).map(move |b| [a, b]))
        })
        .collect();
    assert_eq!(
        painted,
        dry_landing_cells(&mission.zones, &scene.world.as_ref().unwrap().water).collect()
    );
    let sand = [41, 56];
    let sea = [42, 56];
    assert!(painted.contains(&sand) && !painted.contains(&sea));
    warzone_app_client::online::install_raid(&mut scene, mission).unwrap();
    let c = scene.combat.as_ref().unwrap();
    assert_eq!(c.views[RAID].terrain, scene.terrain);
    let mut battle = Battle::new(
        c,
        RAID,
        vec![ArmyUnit {
            uid: "visitor".into(),
            type_id: 2001,
        }],
    )
    .unwrap();
    battle.initialize_pvp(c, || Ok(17)).unwrap();
    assert!(!battle.place(c, sea, 2001).unwrap());
    assert!(battle.place(c, sand, 2001).unwrap());

    // Owning those plots allows building on sand only. A 3x3 footprint
    // extending into the sea is blocked even with a dry anchor elsewhere.
    let owned = state
        .systems
        .as_mut()
        .unwrap()
        .preferences
        .get_mut("expansionsMap")
        .unwrap()
        .as_object_mut()
        .unwrap();
    for x in [6, 7] {
        owned.insert(plot([x, 9]), 1.into());
    }
    assert!(
        state
            .placement_type(&scene, 2001, "", sand[0], sand[1], SE)
            .is_ok()
    );
    assert!(
        state
            .placement_type(&scene, 2001, "", sea[0], sea[1], SE)
            .is_err()
    );
    assert!(state.placement_type(&scene, 1005, "", 40, 55, SE).is_ok());
    assert!(state.placement_type(&scene, 1005, "", 41, 55, SE).is_err());
}

#[test]
fn raid_uses_full_base_bounds_and_only_ready_defenders() {
    use warzone_app_client::{
        battle::{ArmyUnit, Battle},
        online::Operation,
        world::SE,
    };
    let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
    let mut scene = Scene::load(&pack).unwrap();
    // This fixture represents a pre-hospital profile with a linked camp.
    scene
        .construction
        .as_mut()
        .unwrap()
        .buildings
        .remove(&warzone_app_client::unit_recovery::HOSPITAL);
    let mut entropy_word = 7u32;
    let mut wall = 2_000_000_000;
    let mut state = State::seed(&scene, "raid-bounds".into())
        .unwrap()
        .grant_test_skalov(&scene, wall, || {
            entropy_word = entropy_word.wrapping_mul(1664525).wrapping_add(1013904223);
            Ok(entropy_word)
        })
        .unwrap()
        .unwrap();
    state
        .resources
        .extend([("playMoney".into(), 5000), ("fuel".into(), 500)]);
    state.sync_preferences();
    let [x, y] = (30..60)
        .flat_map(|x| (30..60).map(move |y| [x, y]))
        .find(|&[x, y]| state.placement_type(&scene, 1005, "", x, y, SE).is_ok())
        .unwrap();
    let mut entropy = || {
        entropy_word = entropy_word.wrapping_mul(1664525).wrapping_add(1013904223);
        Ok(entropy_word)
    };
    state = state
        .buy_building(&scene, 1005, x, y, SE, wall, &mut entropy)
        .unwrap()
        .0;
    let camp = state.selected.clone().unwrap();
    wall += state.entities[&camp]["buildTotalTime"].as_i64().unwrap() + 1;
    state = state
        .finish_construction(&scene, &camp, wall, &mut entropy)
        .unwrap()
        .0;
    let fallen: Vec<_> = state
        .mission_roster(&scene)
        .into_iter()
        .filter(|unit| unit.type_id == 2001)
        .take(2)
        .map(|unit| unit.uid)
        .collect();
    assert_eq!(fallen.len(), 2);
    let now = state.clock(scene.economy.as_ref().unwrap(), wall).unwrap();
    assert!(
        state
            .record_pvp_unit_losses(
                &scene,
                fallen.iter().map(|uid| (uid.as_str(), 2001)),
                now,
                wall,
            )
            .unwrap()
    );
    state = Operation::RecoverUnit(fallen[0].clone())
        .apply(&state, &scene, wall * 1000, &mut entropy)
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(state.recovery_facility(&fallen[0]), Some(camp.as_str()));
    assert_eq!(
        BaseVisit::snapshot(&scene, &state, "Defender".into(), wall)
            .unwrap()
            .objects
            .iter()
            .filter(|object| object.fallen)
            .count(),
        2
    );
    let mission = target(&scene, "Defender".into(), &state, 5, wall).unwrap();
    assert!(
        mission
            .entities
            .iter()
            .all(|entity| !fallen.contains(&entity.uid))
    );
    assert_eq!(mission.fog, scene.expansions.as_ref().unwrap().fog);
    assert!(
        mission
            .zones
            .iter()
            .all(|z| z.x + OFFSET >= mission.fog[0] && z.y + OFFSET >= mission.fog[1])
    );
    warzone_app_client::online::install_raid(&mut scene, mission.clone()).unwrap();
    let c = scene.combat.as_ref().unwrap();
    let mut battle = Battle::new(
        c,
        RAID,
        vec![ArmyUnit {
            uid: "invader".into(),
            type_id: 2001,
        }],
    )
    .unwrap();
    battle.initialize_pvp(c, || Ok(17)).unwrap();
    let hero = battle.units.iter().find(|u| u.id == 2100).unwrap();
    assert!(hero.enemy && !hero.own);
    let map = battle.collisions(c);
    let [x, y, w, h] = mission.fog;
    assert_eq!(map[((x - 1) * GRID + y) as usize].id(), 80000);
    assert_eq!(map[(x * GRID + y + h) as usize].id(), 80000);
    let min_x = mission.zones.iter().map(|z| z.x + OFFSET).min().unwrap();
    let min_y = mission.zones.iter().map(|z| z.y + OFFSET).min().unwrap();
    let max_x = mission
        .zones
        .iter()
        .map(|z| z.x + z.w + OFFSET)
        .max()
        .unwrap();
    let max_y = mission
        .zones
        .iter()
        .map(|z| z.y + z.h + OFFSET)
        .max()
        .unwrap();
    let free_outside = (x..x + w)
        .flat_map(|x| (y..y + h).map(move |y| [x, y]))
        .find(|p| {
            (p[0] < min_x || p[0] >= max_x || p[1] < min_y || p[1] >= max_y)
                && map[(p[0] * GRID + p[1]) as usize]
                    == warzone_app_client::battle::CollisionCell::Free
        })
        .unwrap();
    assert!(
        battle
            .placement_cell(c, free_outside.map(|n| n - OFFSET), 2001)
            .is_none()
    );
    // A placed unit can route outwards across the former landing perimeter.
    let field = warzone_app_client::battle::distance_map(&map, free_outside, 4, false).unwrap();
    assert!(field.iter().any(|n| *n > 1));
    let landing = mission
        .zones
        .iter()
        .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
        .find(|&p| battle.placement_cell(c, p, 2001).is_some())
        .unwrap();
    assert!(battle.place(c, landing, 2001).unwrap());
    battle
        .render_scene_with_models(&scene, &Default::default())
        .unwrap();
}
