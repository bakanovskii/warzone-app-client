use crate::production::EventKind;
use crate::{
    Scene,
    entity_guid::entity_guid_from_words,
    production::{State, number},
    world::{NE, NW, SE, SW},
};
use serde_json::json;

pub(crate) const IDS: [u32; 2] = [crate::online::ZOMBIE, crate::online::SCOUT_ZOMBIE];
pub(crate) const GRANTABLE_IDS: [u32; 3] = [IDS[0], IDS[1], crate::online::SKALOV];
const GRANT: &str = EventKind::TestZombieGrant.as_str();
const HERO_GRANT: &str = EventKind::TestSkalovGrant.as_str();
pub(crate) const SEASON_GRANT: &str = EventKind::LeagueZombieGrant.as_str();
const LEGACY_PURCHASE: &str = "shop_rare_unit";
const PURCHASE: &str = "shop_rare_unit_v2";

pub(crate) fn ability_texture(ui: &crate::interface::Config) -> Option<&str> {
    ui.symbols
        .get("unit_ability_zombie")
        .and_then(|symbol| symbol.nodes.first())
        .map(|node| node.texture.as_str())
        .or_else(|| {
            ui.unit_thumbs
                .get(&crate::online::ZOMBIE)
                .map(String::as_str)
        })
}

pub(crate) fn infected_uid(victim: &str) -> String {
    format!("infected_{victim}")
}

pub(crate) fn infected_type(victim: u32) -> u32 {
    match victim {
        // Campaign, player, mercenary and elite campaign commandos.
        2004 | 2005 | crate::balance::MERCENARY_SCOUT | 2109 => crate::online::SCOUT_ZOMBIE,
        _ => crate::online::ZOMBIE,
    }
}

pub fn sold_offline(id: u32) -> bool {
    shop_price(id).is_some()
}

fn offline_offer(id: u32) -> Option<(i64, &'static [i64])> {
    use crate::{online, tuning};
    match id {
        online::SKALOV => Some((
            tuning::OFFLINE_SKALOV_PRICE,
            tuning::OFFLINE_SKALOV_PRICE_HISTORY,
        )),
        online::ZOMBIE => Some((
            tuning::OFFLINE_ZOMBIE_PRICE,
            tuning::OFFLINE_ZOMBIE_PRICE_HISTORY,
        )),
        online::SCOUT_ZOMBIE => Some((
            tuning::OFFLINE_SCOUT_ZOMBIE_PRICE,
            tuning::OFFLINE_SCOUT_ZOMBIE_PRICE_HISTORY,
        )),
        _ => None,
    }
}

pub fn shop_price(id: u32) -> Option<i64> {
    offline_offer(id).map(|(price, _)| price)
}

// Only the current amount is available to new purchases. The original v2
// format stores the debit and the unit ID, so retain every published price.
pub(crate) fn valid_shop_payment(id: u32, paid: i64) -> bool {
    offline_offer(id).is_some_and(|(current, history)| {
        paid.checked_neg()
            .is_some_and(|price| price == current || history.contains(&price))
    })
}

pub(crate) fn sprite_side(enemy: bool) -> &'static str {
    if enemy { "black" } else { "yellow" }
}

pub(crate) const ABILITY: &str = msg!(zombies.zombie, ru);

pub(crate) fn configure(scene: &mut Scene) {
    if let Some(workshop) = &mut scene.workshop {
        // The original named hero, like league zombies, occupies no army slots.
        for id in GRANTABLE_IDS {
            workshop.population.insert(id, 0);
        }
    }
}

pub(crate) fn configure_art(scene: &mut Scene) {
    for (id, icon) in IDS.into_iter().zip(["zombie_01", "zombie_02"]) {
        if let Some((world, combat)) = scene.world.as_mut().zip(scene.combat.as_ref())
            && let Some(unit) = world.catalog.get_mut(&id)
        {
            for (direction, key) in [(SE, "se"), (SW, "sw"), (NE, "ne"), (NW, "nw")] {
                if let Some(tracks) = combat.unit_tracks(id, None, false, key, "idle") {
                    unit.variants.insert(direction, tracks.clone());
                }
            }
        }
        if let Some(ui) = &mut scene.interface
            && let Some(thumb) = ui
                .symbols
                .get("battle_result_enemyItems")
                .and_then(|symbol| symbol.nodes.iter().find(|n| n.id == icon))
        {
            let texture = thumb.texture.clone();
            ui.unit_thumbs.entry(id).or_insert(texture);
        }
    }
}

// Purchases and league grants are gameplay even on installations without UI atlases.
pub(crate) fn configure_shop(scene: &mut Scene) {
    let (Some(shop), Some(combat)) = (&mut scene.shop, &scene.combat) else {
        return;
    };
    for (id, name) in GRANTABLE_IDS.into_iter().zip([
        msg!(zombies.zombie, ru),
        msg!(zombies.fast_zombie, ru),
        msg!(zombies.skalov, ru),
    ]) {
        let Some(unit) = combat.defs.get(&id) else {
            continue;
        };
        let thumbnail = scene
            .interface
            .as_ref()
            .and_then(|ui| {
                ui.shop_unit_thumbs
                    .get(&id)
                    .or_else(|| ui.unit_thumbs.get(&id))
            })
            .cloned()
            .unwrap_or_default();
        shop.items.insert(
            id,
            crate::shop::Item {
                id,
                name: name.into(),
                thumbnail,
                kind: "units".into(),
                tab: 6,
                order: id as i64,
                min_level: 0,
                limits: vec![],
                research: 0,
                cost: [("realMoney".into(), shop_price(id).unwrap())].into(),
                unlock_price: 0,
                unlock_points: vec![],
                ability: unit.ability as u32,
                stats: [
                    ("health".into(), unit.health as i64),
                    ("attack".into(), unit.attack as i64),
                    ("distance".into(), unit.distance as i64),
                    ("speed".into(), unit.speed as i64),
                    ("population".into(), 0),
                ]
                .into(),
            },
        );
    }
}

pub enum SkalovGrant {
    Granted(Box<State>),
    AlreadyGranted,
    NoRoom,
}

impl State {
    /// Story actors and offline shop purchases share the same type as a gift.
    pub fn gifted_skalov(&self, id: u32, uid: &str) -> bool {
        id == crate::online::SKALOV
            && self
                .actions
                .for_uid_kinds(uid, &[HERO_GRANT, SEASON_GRANT])
                .any(|a| a.recipe == id)
    }

    pub(crate) fn mission_gift_bonus(&self, id: u32, uid: &str) -> i32 {
        i32::from(
            self.mission.as_ref().and_then(|s| s.upgrade_classes) >= Some(3)
                && self.gifted_skalov(id, uid),
        )
    }

    pub fn resolve_league_prize(
        &self,
        prize: crate::online::SeasonReward,
    ) -> crate::online::SeasonReward {
        let duplicate_cash = self
            .systems
            .as_ref()
            .and_then(|p| p.preferences.get("pvpDuplicateSkalovCash")?.as_i64())
            .filter(|&cash| (0..i32::MAX as i64).contains(&cash))
            .unwrap_or(crate::tuning::LEAGUE_DUPLICATE_SKALOV_CASH);
        self.resolve_league_prize_with_cash(prize, duplicate_cash)
    }

    /// Delivery uses the rules of the earned week, even when the preview
    /// already shows the next week's rules.
    pub fn resolve_league_prize_with_cash(
        &self,
        mut prize: crate::online::SeasonReward,
        duplicate_cash: i64,
    ) -> crate::online::SeasonReward {
        if prize.skalov
            && (self.has_league_unit(crate::online::SKALOV)
                || self.entities.values().any(|e| {
                    e["type"] == crate::online::SKALOV
                        && (e["isDeleted"] != true
                            || crate::unit_recovery::visible(e, self.last_action_time))
                }))
        {
            prize.skalov = false;
            prize.mercenary = true;
            prize.banknotes += duplicate_cash;
        }
        prize
    }

    /// Explicit test grant only; preparing this unit does not change weekly prizes.
    pub fn grant_test_skalov(
        &self,
        scene: &Scene,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<Self>, String> {
        match self.prepare_test_skalov(scene, wall, entropy)? {
            SkalovGrant::Granted(next) => Ok(Some(*next)),
            SkalovGrant::AlreadyGranted => Ok(None),
            SkalovGrant::NoRoom => {
                Err(msg!(zombies.no_room_for_skalov_on_your_base; self.language_id()).into())
            }
        }
    }

    pub fn prepare_test_skalov(
        &self,
        scene: &Scene,
        wall: i64,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<SkalovGrant, String> {
        if self.actions.iter().any(|a| a.kind == HERO_GRANT) {
            return Ok(SkalovGrant::AlreadyGranted);
        }
        if self.mission.is_some() {
            return Err(msg!(zombies.finish_the_battle_first; self.language_id()).into());
        }
        let now = self.clock(scene.economy.as_ref().ok_or("Missing game clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let mut next = self.clone();
        if !next.add_granted_unit(
            scene,
            crate::online::SKALOV,
            now,
            EventKind::TestSkalovGrant,
            &mut entropy,
        )? {
            return Ok(SkalovGrant::NoRoom);
        }
        next.validate(scene)?;
        Ok(SkalovGrant::Granted(Box::new(next)))
    }

    /// One of each on the base, for explicitly enabled test profiles.
    pub fn grant_test_zombies(
        &self,
        scene: &Scene,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<Self>, String> {
        let missing: Vec<_> = IDS
            .into_iter()
            .filter(|id| {
                !self
                    .actions
                    .iter()
                    .any(|a| a.kind == GRANT && a.recipe == *id)
            })
            .collect();
        if missing.is_empty() {
            return Ok(None);
        }
        self.add_test_zombies(scene, wall, &missing, entropy)?
            .map(Some)
            .ok_or_else(|| msg!(zombies.no_test_space; self.language_id()).into())
    }

    /// Each explicit test request delivers another complete pair. The automatic
    /// fixture grant above remains idempotent on subsequent profile reads.
    pub fn grant_test_zombie_pair(
        &self,
        scene: &Scene,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<Self>, String> {
        if self.mission.is_some() {
            return Ok(None);
        }
        self.add_test_zombies(scene, wall, &IDS, entropy)
    }

    fn add_test_zombies(
        &self,
        scene: &Scene,
        wall: i64,
        ids: &[u32],
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<Self>, String> {
        let now = self.clock(scene.economy.as_ref().ok_or("Missing game clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let mut next = self.clone();
        for &id in ids {
            if !next.add_granted_unit(scene, id, now, EventKind::TestZombieGrant, &mut entropy)? {
                return Ok(None);
            }
        }
        next.validate(scene)?;
        Ok(Some(next))
    }

    pub fn grant_league_prize(
        &mut self,
        scene: &Scene,
        wall: i64,
        prize: crate::online::SeasonReward,
    ) -> Result<crate::online::SeasonReward, String> {
        let now = self.clock(scene.economy.as_ref().ok_or("Missing game clock")?, wall)?;
        let mut delivered = crate::online::SeasonReward::default();
        if prize.banknotes > 0
            && self.resources["realMoney"] <= i32::MAX as i64 - 1 - prize.banknotes
        {
            crate::production::adjust(&mut self.resources, "realMoney", prize.banknotes)?;
            let prefs = self.systems.as_mut().ok_or("Missing player preferences")?;
            let free = prefs.integer("realMoneyFree") + prize.banknotes;
            prefs.set("realMoneyFree".into(), free);
            self.building_receipt(
                now,
                "league",
                0,
                EventKind::LeagueBanknotes,
                [("realMoney".to_owned(), prize.banknotes)].into(),
                vec![],
            )?;
            delivered.banknotes = prize.banknotes;
        }
        for (quantity, item, result) in [
            (
                prize.small_cans,
                crate::inventory::SMALL_ENERGY,
                &mut delivered.small_cans,
            ),
            (
                prize.full_cans,
                crate::inventory::FULL_ENERGY,
                &mut delivered.full_cans,
            ),
        ] {
            if quantity > 0 {
                // add_special_item seeds absent keys with one regardless of delta.
                // Start an empty stack explicitly so the first gold award grants three.
                self.inventory.entry(item.to_string()).or_default();
                *result = self.add_special_item(item, quantity)?;
                self.building_receipt(
                    now,
                    "league",
                    item,
                    EventKind::LeagueEnergyStored,
                    [(format!("item:{item}"), quantity)].into(),
                    vec![],
                )?;
            }
        }
        // A season reward does not need free land or an entity UID yet.
        for (requested, id, result) in [
            (prize.zombie, IDS[0], &mut delivered.zombie),
            (prize.scout, IDS[1], &mut delivered.scout),
            (prize.skalov, crate::online::SKALOV, &mut delivered.skalov),
            (
                prize.mercenary,
                crate::balance::MERCENARY_TROOPER,
                &mut delivered.mercenary,
            ),
        ] {
            if requested {
                self.add_special_item(id, 1)?;
                self.building_receipt(
                    now,
                    "league",
                    id,
                    EventKind::LeagueUnitStored,
                    Default::default(),
                    vec![],
                )?;
                *result = true;
            }
        }
        Ok(delivered)
    }

    pub fn has_league_unit(&self, id: u32) -> bool {
        (GRANTABLE_IDS.contains(&id) || id == crate::balance::MERCENARY_TROOPER)
            && self
                .inventory
                .get(&id.to_string())
                .copied()
                .unwrap_or_default()
                > 0
    }

    pub fn place_league_unit(
        &self,
        scene: &Scene,
        id: u32,
        edit: &crate::world::LayoutEdit,
        wall: i64,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(Self, String), String> {
        if !self.has_league_unit(id) || !edit.uid.is_empty() || edit.rotation_only {
            return Err(msg!(editor.squad_unavailable_in_inventory; self.language_id()).into());
        }
        let now = self.clock(scene.economy.as_ref().ok_or("Missing game clock")?, wall)?;
        if now < self.last_action_time || self.mission.is_some() {
            return Err(msg!(zombies.cannot_place_a_squad_now; self.language_id()).into());
        }
        if ![SE, SW, NE, NW].contains(&edit.direction)
            || [edit.x, edit.y].iter().any(|v| !(-16..112).contains(v))
        {
            return Err("Invalid squad position".into());
        }
        self.placement_type(scene, id, "", edit.x, edit.y, edit.direction)?;
        let mut next = self.clone();
        next.add_special_item(id, -1)?;
        next.insert_granted_unit(
            id,
            now,
            EventKind::LeagueZombieGrant,
            [edit.x, edit.y],
            edit.direction,
            &mut entropy,
        )?;
        next.validate(scene)?;
        Ok((next, msg!(zombies.squad_placed; self.language_id()).into()))
    }

    fn add_granted_unit(
        &mut self,
        scene: &Scene,
        id: u32,
        now: i64,
        kind: EventKind,
        entropy: &mut impl FnMut() -> Result<u32, String>,
    ) -> Result<bool, String> {
        let plots = self.owned_plots()?;
        let Some([x, y]) = plots
            .into_iter()
            .flat_map(crate::world::plot_cells)
            .find(|&[x, y]| self.placement_type(scene, id, "", x, y, SE).is_ok())
        else {
            return Ok(false);
        };
        self.insert_granted_unit(id, now, kind, [x, y], SE, entropy)?;
        Ok(true)
    }

    fn insert_granted_unit(
        &mut self,
        id: u32,
        now: i64,
        kind: EventKind,
        [x, y]: [i32; 2],
        direction: u32,
        entropy: &mut impl FnMut() -> Result<u32, String>,
    ) -> Result<(), String> {
        let mut words = [0; 6];
        for word in &mut words {
            *word = entropy()?;
        }
        let uid = entity_guid_from_words(words);
        if self.entities.contains_key(&uid) {
            return Err(msg!(workshop.duplicate_squad_identifier; self.language_id()).into());
        }
        self.entities.insert(
            uid.clone(),
            json!({
                "uid": uid, "type": id, "x": x + 16, "y": y + 16, "direction": direction,
                "state": 0, "buildStep": 0, "buildStartTime": 0, "buildTotalTime": 0,
                "productionType": 0, "productionStartTime": 0,
                "isDeleted": false, "isInBattle": false, "fraction": "player"
            }),
        );
        self.building_receipt(now, &uid, id, kind, Default::default(), words.to_vec())
    }

    pub(crate) fn validate_unit_grant(
        &self,
        scene: &Scene,
        uid: &str,
        id: u32,
        placement: &crate::world::PlacementCheck<'_>,
    ) -> Result<(), String> {
        let v = &self.entities[uid];
        let mut grants = self.actions.iter().filter(|a| {
            (a.kind == SEASON_GRANT
                || matches!(a.kind.as_str(), PURCHASE | LEGACY_PURCHASE)
                || id == crate::online::SKALOV && a.kind == HERO_GRANT
                || IDS.contains(&id) && a.kind == GRANT)
                && a.recipe == id
                && a.uid == uid
        });
        let a = grants.next().ok_or("Missing test zombie grant")?;
        let words: [u32; 6] = a
            .entropy
            .as_slice()
            .try_into()
            .map_err(|_| "Invalid test zombie UID")?;
        let facing = number(v, "direction") as u32;
        if grants.next().is_some()
            || a.uid != uid
            || entity_guid_from_words(words) != uid
            || a.at <= 0
            || a.at > self.last_action_time
            || a.source.is_some()
            || match a.kind.as_str() {
                PURCHASE => {
                    a.gains.len() != 1
                        || !a
                            .gains
                            .get("realMoney")
                            .is_some_and(|&paid| valid_shop_payment(id, paid))
                }
                LEGACY_PURCHASE => a.gains != [("realMoney".into(), -10)].into(),
                _ => !a.gains.is_empty(),
            }
            || !a.quest_events_pending.is_empty()
            || v["uid"] != uid
            || v["fraction"] != "player"
            || v["state"] != 0
            || !v["isDeleted"].is_boolean()
            || !v["isInBattle"].is_boolean()
            || ![SE, SW, NE, NW].contains(&facing)
            || ["x", "y"]
                .iter()
                .any(|k| v[*k].as_i64().is_none_or(|n| !(0..128).contains(&n)))
        {
            return Err("Invalid test zombie grant".into());
        }
        if v["isDeleted"] != true {
            placement.check(
                id,
                uid,
                number(v, "x") as i32 - 16,
                number(v, "y") as i32 - 16,
                facing,
            )?;
        }
        self.catalog_entity(scene, v, None)?;
        Ok(())
    }
}

#[cfg(test)]
mod inventory_tests {
    use super::*;
    use crate::{
        online::{Operation, SKALOV, SeasonReward, ZOMBIE},
        world::LayoutEdit,
    };

    #[test]
    fn archived_offline_prices_only_validate_actual_debits() {
        for id in GRANTABLE_IDS {
            let (current, history) = offline_offer(id).unwrap();
            assert_eq!(shop_price(id), Some(current));
            assert!(valid_shop_payment(id, -current));
            for price in history {
                assert!(valid_shop_payment(id, -*price));
            }
            for invalid in [0, current, i64::MIN] {
                assert!(!valid_shop_payment(id, invalid));
            }
        }
        assert!(!valid_shop_payment(2001, -shop_price(ZOMBIE).unwrap()));
    }

    #[test]
    fn league_inventory_keeps_rewards_until_valid_placement_and_preserves_hero_bonus() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "league-inventory".into()).unwrap();
        let now = 1_800_000_000;
        let reward = SeasonReward {
            zombie: true,
            scout: true,
            skalov: true,
            mercenary: false,
            banknotes: 12,
            ..Default::default()
        };
        let wallet = state.resources["realMoney"];
        let count = state.entities.len();
        assert_eq!(
            state.grant_league_prize(&scene, now, reward).unwrap(),
            reward
        );
        assert_eq!(state.entities.len(), count);
        let replacement = state.resolve_league_prize(reward);
        assert!(replacement.mercenary && !replacement.skalov);
        assert_eq!(replacement.banknotes, 37);
        state.grant_league_prize(&scene, now, replacement).unwrap();
        assert_eq!(state.inventory["2112"], 2);
        assert_eq!(state.inventory["2100"], 1);
        assert_eq!(state.resources["realMoney"], wallet + 49);
        state.validate(&scene).unwrap();
        let mut n = 0;
        let mut entropy = || {
            n += 1;
            Ok(n)
        };
        let mut blocked: Option<LayoutEdit> = None;
        for id in [
            SKALOV,
            crate::balance::MERCENARY_TROOPER,
            ZOMBIE,
            crate::online::SCOUT_ZOMBIE,
            ZOMBIE,
        ] {
            let state_json = serde_json::to_string(&state).unwrap();
            state = serde_json::from_str(&state_json).unwrap();
            let [x, y] = state
                .owned_plots()
                .unwrap()
                .into_iter()
                .flat_map(crate::world::plot_cells)
                .find(|&[x, y]| state.placement_type(&scene, id, "", x, y, SW).is_ok())
                .unwrap();
            let edit = LayoutEdit {
                uid: String::new(),
                x,
                y,
                direction: SW,
                rotation_only: false,
            };
            let before = state.inventory[&id.to_string()];
            if let Some(bad) = blocked.as_ref() {
                assert!(
                    state
                        .place_league_unit(&scene, id, bad, now, &mut entropy)
                        .is_err()
                );
            }
            assert!(
                state
                    .place_league_unit(&scene, id, &edit, now, || Err(
                        "Failed to generate UID".into()
                    ))
                    .is_err()
            );
            assert_eq!(state.inventory[&id.to_string()], before);
            assert!(state.building_preview(&scene, id, x, y, SW).is_ok());
            let op = Operation::PlaceInventoryUnit(id, edit.clone());
            state = op
                .apply_server_observed(&state, &scene, now * 1000, &mut entropy, |_| {})
                .unwrap()
                .unwrap()
                .0;
            assert_eq!(state.inventory[&id.to_string()], before - 1);
            assert_eq!(state.resources["realMoney"], wallet + 49);
            if id == SKALOV {
                assert!(state.gifted_skalov(id, &state.actions.last().unwrap().uid));
            }
            blocked = Some(edit);
        }
        let edit = blocked.unwrap();
        assert_eq!(state.entities.len(), count + 5);
        assert!(!state.has_league_unit(ZOMBIE));
        state.inventory.insert("2001".into(), 10);
        assert!(
            state
                .place_league_unit(&scene, 2001, &edit, now, &mut entropy)
                .is_err()
        );
        assert!(
            state
                .place_league_unit(&scene, ZOMBIE, &edit, now, &mut entropy)
                .is_err()
        );
    }
}
