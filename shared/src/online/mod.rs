//! Commands shared by the local client and the authoritative game server.

pub mod delta;
pub mod pvp;
pub mod replay;

use crate::{
    Scene,
    battle::VisualEvent,
    expansions::Payment,
    mission,
    production::{Command, ProductionSource, State},
    production_gather::Family,
    world::{LayoutEdit, connected_fence_variant},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Operation {
    FindOpponent,
    StartRaid(Vec<mission::Deployment>),
    StartMission(Vec<mission::Deployment>),
    PvpStatus,
    LeagueStandings,
    FriendsList,
    VisitBase(String),
    DefenceHistory,
    Replay(i64),
    AcknowledgeAward(i64),
    Revenge(i64),
    Mission(mission::Command),
    ClearObstacle(String),
    BuyLand(u32, Payment),
    Upgrade(Command),
    BuyUpgrade(String, u32),
    Repair(String),
    FinishConstruction(String),
    Gather(Command, Family),
    StartWithShortfall(Command),
    Speedup(String),
    CancelProcess(crate::production_cancel::Command),
    UnlockRecipe(String, u32),
    UnlockShop(u32),
    BuyMaterial(u32),
    BuyResearch(String, u32),
    UnlockResearch(String, u32),
    ClaimQuest(u32),
    ReadDaily(i64),
    ClaimDaily(i64),
    ClaimAchievement(u32, usize),
    Truce { item: u32, use_item: bool },
    UseEnergyCan(u32),
    BuySpecial(u32),
    RecoverUnit(String),
    RecoverFromTraining(String),
    RecoverUnitWithShortfall(String, i64),
    DiscardWound(String),
    Bank(u32),
    Demolish(String),
    ToggleAudio(String),
    SetBuildingTimersHidden(bool),
    SetUnitTimersHidden(bool),
    Language(u32),
    BeginQuestStory(u32),
    AdvanceQuestStory,
    AcknowledgeTraining,
    PickupBonus(u32),
    Layout(LayoutEdit),
    BuyBuilding(u32, LayoutEdit),
    BuyDecoration(u32, LayoutEdit),
    PlaceTrained(ProductionSource, u32, LayoutEdit),
    PlaceInventoryUnit(u32, LayoutEdit),
    Research(Command),
    Workshop(Command),
    Production(Command),
    Settle(Timer),
    CollectWithLoss(crate::capacity::PartialCollection),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Timer {
    Obstacles,
    UpgradeGathers,
    ProductionGathers,
    BuildingRepairs,
    UpgradeFlights,
    ResearchFlights,
    UnitRecoveries,
}

impl Timer {
    pub const ORDER: [Self; 7] = [
        Self::Obstacles,
        Self::UpgradeGathers,
        Self::ProductionGathers,
        Self::BuildingRepairs,
        Self::UpgradeFlights,
        Self::ResearchFlights,
        Self::UnitRecoveries,
    ];

    pub fn deadline_ms(
        self,
        state: &State,
        scene: &Scene,
        now: i64,
    ) -> Result<Option<i64>, String> {
        match self {
            Self::Obstacles => state.obstacle_deadline_ms(scene),
            Self::UpgradeGathers => state.upgrade_deadline_ms(),
            Self::ProductionGathers => state.production_deadline_ms(),
            Self::BuildingRepairs => state.repair_deadline_ms(),
            Self::UpgradeFlights => state.upgrade_flight_deadline_ms(),
            Self::ResearchFlights => state.research_flight_deadline_ms(),
            Self::UnitRecoveries => Ok(state.recovery_deadline_ms(scene, now)),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Update {
    pub revision: u64,
    pub now_ms: i64,
    pub changed: bool,
    pub state: State,
    pub message: String,
    pub visuals: Vec<VisualEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raid: Option<crate::battle::Mission>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub defences: Vec<Defence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub standings: Vec<Standing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub friends: Option<FriendList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visit: Option<BaseVisit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<replay::Recording>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub award: Option<LeagueNotice>,
}

#[derive(Serialize, Deserialize)]
pub struct LeagueNotice {
    pub id: i64,
    pub league: usize,
    pub rank: usize,
    pub reward: SeasonReward,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new_year: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub land_compensation: Option<crate::expansions::LandCompensation>,
}

impl Operation {
    pub fn apply(
        &self,
        state: &State,
        scene: &Scene,
        now_ms: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<(State, String)>, String> {
        self.apply_observed(state, scene, now_ms, entropy, |_| {})
    }

    /// The server owns the input state. Small commands enforce their
    /// invariants while mutating it instead of rechecking unrelated receipts.
    pub fn apply_server_observed(
        &self,
        state: &State,
        scene: &Scene,
        now_ms: i64,
        entropy: impl FnMut() -> Result<u32, String>,
        stage: impl FnMut(mission::TurnStage),
    ) -> Result<Option<(State, String)>, String> {
        let now = now_ms / 1000;
        match self {
            Self::ToggleAudio(key) => state.toggle_audio_checked(scene, key, true).map(Some),
            Self::Language(id) => state.set_language_checked(scene, *id, true).map(Some),
            Self::SetUnitTimersHidden(hidden) => state
                .set_timer_preference(scene, "hideUnitTimers", *hidden, true)
                .map(Some),
            Self::SetBuildingTimersHidden(hidden) => state
                .set_timer_preference(scene, "hideBuildingTimers", *hidden, true)
                .map(Some),
            Self::Upgrade(cmd) => state.upgrade_ui_apply_online(scene, cmd, now_ms).map(Some),
            Self::PickupBonus(id) => state
                .pickup_reward_bonus_online(scene, *id, now_ms)
                .map(Some),
            Self::Settle(Timer::UpgradeGathers) => state
                .settle_upgrade_gathers_online(scene, now_ms)
                .map(|state| state.map(|state| (state, String::new()))),
            Self::Settle(Timer::UpgradeFlights) => state
                .settle_upgrade_flights_online(scene, now_ms)
                .map(|state| state.map(|state| (state, String::new()))),
            Self::Settle(Timer::ResearchFlights) => state
                .settle_research_flights_online(scene, now_ms)
                .map(|state| state.map(|state| (state, String::new()))),
            Self::StartWithShortfall(cmd) => state
                .start_with_shortfall_checked(scene, cmd, now, true, entropy)
                .map(Some),
            Self::CancelProcess(command) => state
                .cancel_process_checked(scene, command, now, true)
                .map(Some),
            Self::ClearObstacle(uid) => state
                .clear_obstacle_checked(scene, uid, now, true)
                .map(Some),
            Self::Repair(uid) => state
                .begin_repair_checked(scene, uid, now_ms, true)
                .map(Some),
            Self::FinishConstruction(uid) => state
                .finish_construction_checked(scene, uid, now, true, entropy)
                .map(Some),
            Self::BuyBuilding(id, edit) => state
                .buy_building_with_shortfall_checked(scene, edit.placement(*id), now, true, entropy)
                .map(Some),
            Self::BuyDecoration(id, edit) => state
                .buy_shop_entity_with_shortfall_checked(
                    scene,
                    edit.placement(*id),
                    now,
                    true,
                    entropy,
                )
                .map(Some),
            Self::PlaceTrained(source, id, edit) => state
                .place_trained_unit_checked(scene, source, edit.placement(*id), now, true, entropy)
                .map(Some),
            Self::Settle(Timer::Obstacles) => state
                .settle_obstacles_checked(scene, now, true, entropy)
                .map(|state| state.map(|state| (state, String::new()))),
            Self::Settle(Timer::BuildingRepairs) => state
                .settle_repairs_checked(scene, now_ms, true, entropy)
                .map(|state| state.map(|state| (state, String::new()))),
            Self::RecoverUnit(uid) => state
                .start_unit_recovery(scene, uid, now, None, true)
                .map(Some),
            Self::RecoverUnitWithShortfall(uid, price) => state
                .start_unit_recovery(scene, uid, now, Some(*price), true)
                .map(Some),
            Self::RecoverFromTraining(uid) => {
                state.recover_from_training(scene, uid, now, true).map(Some)
            }
            Self::DiscardWound(uid) => state.discard_wound(scene, uid, now, true).map(Some),
            Self::Settle(Timer::UnitRecoveries) => state
                .settle_unit_recoveries(scene, now, true)
                .map(|state| state.map(|state| (state, String::new()))),
            Self::Speedup(uid) => state.speedup_process(scene, uid, now, true).map(Some),
            Self::Production(command) => state
                .apply_production(scene, command, now, true, entropy)
                .map(Some),
            Self::CollectWithLoss(q) => state
                .collect_with_loss(scene, q, now_ms, true, entropy)
                .map(Some),
            Self::Gather(command, family) => state
                .begin_online_production_gather(scene, command, *family, now_ms)
                .map(Some),
            Self::Workshop(command) => state
                .workshop_apply_online(scene, command, now_ms / 1000, entropy)
                .map(Some),
            Self::Research(command) => state
                .research_apply_online(scene, command, now_ms / 1000)
                .map(Some),
            Self::Settle(Timer::ProductionGathers) => state
                .settle_online_production_gathers(scene, now_ms, entropy)
                .map(|state| state.map(|state| (state, String::new()))),
            Self::Layout(edit) => state
                .apply_online_layout(scene, edit, now_ms / 1000)
                .map(Some),
            Self::Mission(command) => state
                .apply_server_mission(scene, command, now_ms / 1000, entropy, stage)
                .map(Some),
            _ => self.apply_observed(state, scene, now_ms, entropy, stage),
        }
    }

    pub fn apply_observed(
        &self,
        state: &State,
        scene: &Scene,
        now_ms: i64,
        entropy: impl FnMut() -> Result<u32, String>,
        stage: impl FnMut(mission::TurnStage),
    ) -> Result<Option<(State, String)>, String> {
        let now = now_ms / 1000;
        let result = match self {
            Self::FindOpponent
            | Self::StartRaid(_)
            | Self::StartMission(_)
            | Self::PvpStatus
            | Self::LeagueStandings
            | Self::FriendsList
            | Self::VisitBase(_)
            | Self::DefenceHistory
            | Self::Replay(_)
            | Self::AcknowledgeAward(_)
            | Self::Revenge(_) => {
                return Err(msg!(online.multiplayer_server_required; state.language_id()).into());
            }
            Self::Mission(command) => state.apply_mission(
                scene,
                command,
                now,
                entropy,
                mission::MissionMode::Full,
                stage,
            ),
            Self::ClearObstacle(uid) => state.clear_obstacle(scene, uid, now),
            Self::BuyLand(id, payment) => state.buy_expansion(scene, *id, *payment, now),
            Self::Upgrade(command) => state.upgrade_ui_apply_ms(scene, command, now_ms),
            Self::BuyUpgrade(uid, id) => state.buy_upgrade(scene, uid, *id, now),
            Self::Repair(uid) => state.begin_repair_ms(scene, uid, now_ms),
            Self::FinishConstruction(uid) => state.finish_construction(scene, uid, now, entropy),
            Self::CollectWithLoss(q) => state.collect_with_loss(scene, q, now_ms, false, entropy),
            Self::Gather(command, family) => {
                state.begin_production_gather_ms(scene, command, *family, now_ms)
            }
            Self::StartWithShortfall(command) => {
                state.start_with_shortfall(scene, command, now, entropy)
            }
            Self::Speedup(uid) => state.speedup_production(scene, uid, now),
            Self::CancelProcess(command) => state.cancel_process(scene, command, now),
            Self::UnlockRecipe(uid, id) => {
                if scene
                    .workshop
                    .as_ref()
                    .is_some_and(|workshop| workshop.recipes.contains_key(id))
                {
                    state.unlock_workshop_recipe(scene, uid, *id, now)
                } else {
                    state.unlock_recipe(scene, uid, *id, now)
                }
            }
            Self::UnlockShop(id) => state.unlock_shop_item(scene, *id, now),
            Self::BuyMaterial(id) => state.buy_material(scene, *id, now),
            Self::BuyResearch(uid, id) => state.buy_research(scene, uid, *id, now),
            Self::UnlockResearch(uid, id) => state.unlock_research(scene, uid, *id, now),
            Self::ClaimQuest(id) => state.claim_quest(scene, *id, now),
            Self::ReadDaily(day) => crate::daily::read(state, *day),
            Self::ClaimDaily(day) => crate::daily::claim(state, scene, *day, now),
            Self::ClaimAchievement(id, tier) => state.claim_achievement(scene, *id, *tier, now),
            Self::PlaceInventoryUnit(id, edit) => {
                state.place_league_unit(scene, *id, edit, now, entropy)
            }
            Self::Truce { item, use_item } => state.truce(scene, *item, *use_item, now),
            Self::UseEnergyCan(id) => state.use_energy_can(scene, *id, now),
            Self::BuySpecial(id) => state.buy_special(scene, *id, now),
            Self::RecoverFromTraining(uid) => state.recover_from_training(scene, uid, now, false),
            Self::RecoverUnit(uid) => state.start_unit_recovery(scene, uid, now, None, false),
            Self::RecoverUnitWithShortfall(uid, price) => {
                state.start_unit_recovery(scene, uid, now, Some(*price), false)
            }
            Self::DiscardWound(uid) => state.discard_wound(scene, uid, now, false),
            Self::Bank(id) => state.claim_bank_offer(scene, *id, now),
            Self::Demolish(uid) => state.demolish(scene, uid, now),
            Self::ToggleAudio(key) => state.toggle_audio(scene, key),
            Self::SetUnitTimersHidden(hidden) => {
                state.set_timer_preference(scene, "hideUnitTimers", *hidden, false)
            }
            Self::SetBuildingTimersHidden(hidden) => {
                state.set_timer_preference(scene, "hideBuildingTimers", *hidden, false)
            }
            Self::Language(id) => state.set_language(scene, *id),
            Self::BeginQuestStory(id) => state.begin_quest_story(scene, *id, now),
            Self::AdvanceQuestStory => state.advance_quest_story(scene, now),
            Self::AcknowledgeTraining => {
                let mut next = state.clone();
                next.systems
                    .as_mut()
                    .ok_or(msg!(online.missing_player_profile; state.language_id()))?
                    .set("FirstUnitPlacingDialog".into(), 0);
                Ok((next, String::new()))
            }
            Self::PickupBonus(id) => state.pickup_reward_bonus_ms(scene, *id, now_ms),
            Self::Layout(edit) => state.apply_layout(scene, edit, now),
            Self::BuyBuilding(id, edit) => {
                state.buy_building_with_shortfall(scene, edit.placement(*id), now, entropy)
            }
            Self::BuyDecoration(id, edit) => {
                state.buy_shop_entity_with_shortfall(scene, edit.placement(*id), now, entropy)
            }
            Self::PlaceTrained(source, id, edit) => {
                state.place_trained_unit(scene, source, edit.placement(*id), now, entropy)
            }
            Self::Research(command) => state.research_apply(scene, command, now),
            Self::Workshop(command) => state.workshop_apply(scene, command, now, entropy),
            Self::Production(command) => state.apply(scene, command, now, entropy),
            Self::Settle(timer) => {
                let next = match timer {
                    Timer::Obstacles => state.settle_obstacles(scene, now, entropy),
                    Timer::UpgradeGathers => state.settle_upgrade_gathers_ms(scene, now_ms),
                    Timer::ProductionGathers => {
                        state.settle_production_gathers_ms(scene, now_ms, entropy)
                    }
                    Timer::BuildingRepairs => state.settle_repairs_ms(scene, now_ms, entropy),
                    Timer::UpgradeFlights => state.settle_upgrade_flights_ms(scene, now_ms),
                    Timer::ResearchFlights => state.settle_research_flights_ms(scene, now_ms),
                    Timer::UnitRecoveries => state.settle_unit_recoveries(scene, now, false),
                }?;
                return Ok(next.map(|state| (state, String::new())));
            }
        }?;
        Ok(Some(result))
    }
}

pub const RAID: &str = "online_raid";
pub const RAID_ID: u32 = 5991;

/// Initial server thresholds for this community season policy. The original
/// iOS client read these from its server rather than hard-coding them.
pub const LEAGUE_LIMITS: [(&str, i64); 3] = [("bronze", 300), ("silver", 1000), ("gold", 2000)];
const LEAGUE_LIMITS_V2: [(&str, i64); 3] = [("bronze", 1000), ("silver", 3000), ("gold", 6000)];

const fn named_limits([bronze, silver, gold]: [i64; 3]) -> [(&'static str, i64); 3] {
    [("bronze", bronze), ("silver", silver), ("gold", gold)]
}

const ACTIVE_LIMITS: [(&str, i64); 3] = named_limits(crate::tuning::LEAGUE_MIN_HONOR);

pub(crate) fn profile_limits(state: &State) -> [(&'static str, i64); 3] {
    state
        .systems
        .as_ref()
        .and_then(|p| p.preferences.get("pvpLeagueLimits"))
        .and_then(|value| <[i64; 3]>::deserialize(value).ok())
        .map(named_limits)
        .unwrap_or_else(|| *league_limits(league_rule_version(state)).unwrap_or(&LEAGUE_LIMITS))
}

pub fn league_limits(version: i64) -> Option<&'static [(&'static str, i64); 3]> {
    match version {
        1 => Some(&LEAGUE_LIMITS),
        2 | 3 => Some(&LEAGUE_LIMITS_V2),
        4..=7 => Some(&[("bronze", 2000), ("silver", 6000), ("gold", 10000)]),
        8 | 9 => Some(&ACTIVE_LIMITS),
        _ => None,
    }
}

pub(crate) fn league_rule_version(state: &State) -> i64 {
    state
        .systems
        .as_ref()
        .map_or(1, |p| p.integer("pvpRewardVersion"))
}

pub use crate::tuning::LEAGUE_SEASON_SECONDS as SEASON_SECONDS;
pub const ZOMBIE: u32 = 2112;
pub const SCOUT_ZOMBIE: u32 = 2113;
pub const SKALOV: u32 = 2100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeasonReward {
    pub banknotes: i64,
    pub zombie: bool,
    pub scout: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skalov: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mercenary: bool,
    #[serde(skip_serializing_if = "no_cans")]
    pub small_cans: i64,
    #[serde(skip_serializing_if = "no_cans")]
    pub full_cans: i64,
}

fn no_cans(n: &i64) -> bool {
    *n == 0
}

pub type SeasonSchedule = [[SeasonReward; 2]; 4];
pub const ACTIVE_REWARD_VERSION: i64 = 8;
pub use crate::tuning::LEAGUE_TOP_RANK as TOP_PRIZE_RANK;

// Rollovers alternate Skalov and Scout. The server still settles closed
// weeks with the original cutoff and the schedule pinned to that week.
const fn prize(banknotes: i64, zombie: bool, scout: bool) -> SeasonReward {
    SeasonReward {
        banknotes,
        zombie,
        scout,
        skalov: false,
        mercenary: false,
        small_cans: 0,
        full_cans: 0,
    }
}

pub const WEEKLY_V1: SeasonSchedule = [
    [prize(0, false, false), prize(0, false, false)],
    [prize(25, false, false), prize(0, false, false)],
    [prize(50, true, false), prize(25, false, false)],
    [prize(100, true, true), prize(50, true, false)],
];

const WEEKLY_V2: SeasonSchedule = [
    WEEKLY_V1[0],
    WEEKLY_V1[1],
    WEEKLY_V1[2],
    [
        SeasonReward {
            skalov: true,
            ..prize(100, true, false)
        },
        WEEKLY_V1[3][1],
    ],
];

// Keep the two unit rotations identical apart from their gold squad.
const fn with_legacy_energy(mut week: SeasonSchedule) -> SeasonSchedule {
    week[1][0].small_cans = 1;
    week[2][0].full_cans = 1;
    week[2][1].small_cans = 1;
    week[3][0].full_cans = 3;
    week[3][1].full_cans = 3;
    week
}

const WEEKLY_V6: SeasonSchedule = with_legacy_energy(WEEKLY_V2);
const WEEKLY_V7: SeasonSchedule = with_legacy_energy(WEEKLY_V1);

const fn active_schedule(rotation: [u32; 6]) -> SeasonSchedule {
    use crate::tuning::{
        LEAGUE_BANKNOTES, LEAGUE_DUPLICATE_SKALOV_CASH, LEAGUE_FULL_CANS, LEAGUE_MIN_HONOR,
        LEAGUE_SMALL_CANS, LEAGUE_ZOMBIES,
    };
    let [bronze, silver, gold] = LEAGUE_MIN_HONOR;
    assert!(bronze > 0 && bronze < silver && silver < gold);
    assert!(TOP_PRIZE_RANK > 0 && TOP_PRIZE_RANK < u32::MAX as usize);
    const {
        assert!(SEASON_SECONDS > 0 && SEASON_SECONDS % 86400 == 0);
        assert!(LEAGUE_DUPLICATE_SKALOV_CASH >= 0);
    }
    let mut week = [[prize(0, false, false); 2]; 4];
    let mut i = 0;
    while i < rotation.len() {
        let banknotes = LEAGUE_BANKNOTES[i];
        let (small_cans, full_cans) = (LEAGUE_SMALL_CANS[i], LEAGUE_FULL_CANS[i]);
        assert!(banknotes >= 0 && banknotes + LEAGUE_DUPLICATE_SKALOV_CASH < i32::MAX as i64);
        assert!(small_cans >= 0 && full_cans >= 0 && small_cans + full_cans < i32::MAX as i64);
        assert!(small_cans == 0 || full_cans == 0);
        assert!(LEAGUE_ZOMBIES[i] <= 1 && matches!(rotation[i], 0 | SKALOV | SCOUT_ZOMBIE));
        week[1 + i / 2][i % 2] = SeasonReward {
            banknotes,
            small_cans,
            full_cans,
            zombie: LEAGUE_ZOMBIES[i] != 0,
            scout: rotation[i] == SCOUT_ZOMBIE,
            skalov: rotation[i] == SKALOV,
            mercenary: false,
        };
        i += 1;
    }
    week
}

const WEEKLY_V8: SeasonSchedule = active_schedule(crate::tuning::LEAGUE_ROTATION_A);
const WEEKLY_V9: SeasonSchedule = active_schedule(crate::tuning::LEAGUE_ROTATION_B);

pub fn reward_schedule(version: i64) -> Option<&'static SeasonSchedule> {
    match version {
        1 | 3 | 5 => Some(&WEEKLY_V1),
        2 | 4 => Some(&WEEKLY_V2),
        6 => Some(&WEEKLY_V6),
        7 => Some(&WEEKLY_V7),
        8 => Some(&WEEKLY_V8),
        9 => Some(&WEEKLY_V9),
        _ => None,
    }
}

pub fn season_reward(schedule: &SeasonSchedule, league: usize, rank: usize) -> SeasonReward {
    schedule
        .get(league)
        .map_or(SeasonReward::default(), |tiers| {
            tiers[usize::from(rank > TOP_PRIZE_RANK)]
        })
}

pub fn league_honor(state: &State) -> i64 {
    state.systems.as_ref().map_or(0, |p| {
        p.preferences
            .get("pvpWeeklyHonor")
            .and_then(|v| v.as_i64())
            .unwrap_or_else(|| p.integer("honor"))
    })
}

pub fn league_index(honor: i64, limits: &[(&str, i64); 3]) -> usize {
    limits
        .iter()
        .take_while(|(_, minimum)| honor >= *minimum)
        .count()
}

pub fn unread_defences(state: &State) -> i64 {
    state
        .systems
        .as_ref()
        .map_or(0, |s| s.integer("pvpUnreadDefences"))
}

pub fn update_league(state: &mut State) {
    let honor = league_honor(state);
    let limits = profile_limits(state);
    let Some(profile) = state.systems.as_mut() else {
        return;
    };
    let mut current = "wooden";
    let mut next_limit = 0;
    for (name, minimum) in limits {
        profile.set(format!("{name}Limit"), minimum);
        if honor >= minimum {
            current = name;
        } else if next_limit == 0 {
            next_limit = minimum;
        }
    }
    profile.preferences.insert("league".into(), current.into());
    profile.set("honorLvL".into(), next_limit);
    profile.set("remainingMatches".into(), 0);
}

pub fn has_league_limits(state: &State) -> bool {
    state
        .systems
        .as_ref()
        .is_some_and(|p| p.integer("bronzeLimit") > 0)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Opponent {
    /// Purchased land at search time.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub owned_plots: std::collections::BTreeSet<[i32; 2]>,
    /// Map coordinates of crystal fields that have left their original sites.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub relocated_fields: std::collections::BTreeMap<String, [i32; 2]>,
    pub name: String,
    pub level: i64,
    pub resources: [i32; 3],
    /// Absent in older raid snapshots, which keep their original allocation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loot_divisor: Option<std::num::NonZeroU32>,
    /// Original losses. A counterattack refunds the share earned by its star rating once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<[i32; 3]>,
    /// Lifetime glory at search time. Older raid snapshots do not contain a rank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifetime_honor: Option<i64>,
    /// Loss and one through three stars, negotiated at match creation.
    pub honor: [i64; 4],
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub upgraded_guards: std::collections::BTreeMap<u32, crate::battle::Definition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inactive_buildings: Vec<RaidBuilding>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub unfinished_buildings: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub construction_stages: std::collections::BTreeMap<String, u32>,
}

impl Opponent {
    pub(crate) fn construction_stage(&self, uid: &str) -> Option<u32> {
        self.construction_stages.get(uid).copied().or_else(|| {
            // Raids saved before construction stages were recorded can still
            // render a construction site using the first stage.
            self.unfinished_buildings.contains(uid).then_some(1)
        })
    }
}

/// Static snapshot of a ruin. Older raids may also contain construction art.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RaidBuilding {
    pub uid: String,
    pub type_id: u32,
    pub x: f64,
    pub y: f64,
    pub direction: u32,
    pub stage: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Defence {
    #[serde(default)]
    pub can_replay: bool,
    /// A counterattack against the frozen base has no wallet or glory impact.
    #[serde(default)]
    pub recovery: bool,
    /// Settled counterattack initiated by the owner of this defence report.
    #[serde(default)]
    pub revenge_replay: Option<i64>,
    #[serde(default)]
    pub can_recover: bool,
    pub id: i64,
    pub name: String,
    pub level: i64,
    pub league: usize,
    pub stars: Option<u32>,
    pub can_revenge: bool,
    pub won: bool,
    pub honor: i64,
    pub resources: [i32; 3],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Standing {
    pub rank: usize,
    pub league: usize,
    pub name: String,
    pub level: i64,
    pub honor: i64,
    pub own: bool,
    #[serde(default)]
    pub base_code: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Friend {
    pub base_code: String,
    pub name: String,
    pub level: i64,
    pub honor: i64,
    pub can_visit: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FriendList {
    pub own_code: String,
    pub players: Vec<Friend>,
}

/// Public codes accepted by Telegram friend requests and safe in invite URLs.
/// Keep the original range for existing codes, independent of nickname limits.
pub fn valid_friend_code(code: &str) -> bool {
    (2..=18).contains(&code.len())
        && code
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

#[test]
fn friend_codes_keep_the_original_url_safe_format() {
    for code in [
        "ab",
        "abcd",
        "alice-code",
        "old_1",
        "5EB6676AEC72",
        "a12345678901234567",
    ] {
        assert!(valid_friend_code(code), "{code:?}");
    }
    for code in [
        "",
        "a",
        "a123456789012345678",
        "a b",
        "a&b",
        "a#b",
        "a%20b",
        "База",
    ] {
        assert!(!valid_friend_code(code), "{code:?}");
    }
}

/// Public map data for a league visit. Economy, timers and save receipts stay private.
#[derive(Serialize, Deserialize)]
pub struct BaseVisit {
    pub name: String,
    pub level: u32,
    pub plots: Vec<[i32; 2]>,
    pub objects: Vec<VisitObject>,
}

#[derive(Serialize, Deserialize)]
pub struct VisitObject {
    pub type_id: u32,
    pub x: f64,
    pub y: f64,
    pub direction: u32,
    pub stage: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working: Option<crate::world::WorkAnimation>,
    pub stats: Option<VisitStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fallen: bool,
}

/// Public attributes shown by the same tooltip as on the owner's base.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct VisitStats {
    pub health: i32,
    pub attack: i32,
    pub distance: i32,
    pub speed: i32,
}

impl VisitStats {
    pub(crate) fn for_entity(scene: &Scene, state: &State, uid: &str, id: u32) -> Option<Self> {
        let d = scene.combat.as_ref()?.defs.get(&id)?;
        let bonus = i32::from(state.gifted_skalov(id, uid));
        Some(Self {
            health: state.upgraded_stat(scene, id, "health", d.health as i64) as i32,
            attack: state.upgraded_stat(scene, id, "attack", d.attack as i64) as i32
                + bonus * crate::tuning::SKALOV_ATTACK_BONUS,
            distance: state.upgraded_stat(scene, id, "distance", d.distance as i64) as i32
                + bonus * crate::tuning::SKALOV_RANGE_BONUS,
            speed: state.upgraded_stat(scene, id, "speed", d.speed as i64) as i32,
        })
    }
}

impl BaseVisit {
    pub fn snapshot(scene: &Scene, state: &State, name: String, wall: i64) -> Result<Self, String> {
        let now = state.clock(scene.economy.as_ref().ok_or("Missing game clock")?, wall)?;
        let objects = state
            .world_entities_for_visit(scene, now)?
            .into_iter()
            .filter(|e| scene.entity_in_visible_world(e))
            .map(|e| VisitObject {
                type_id: e.type_id,
                x: e.x,
                y: e.y,
                direction: e.direction,
                fallen: e.archived["isDeleted"] == true,
                stage: if e.kind == "buildings" {
                    crate::construction::phase(&e.archived, now)
                } else {
                    3
                },
                working: state
                    .working_animation(scene, &e, now)
                    .map(|(_, animation)| animation),
                stats: VisitStats::for_entity(scene, state, &e.uid, e.type_id),
                model: if state.unit_in_mission(&e.uid) {
                    state.mission_upgraded_model(scene, e.type_id)
                } else {
                    state.upgraded_model(scene, e.type_id)
                }
                .map(str::to_owned),
            })
            .collect();
        Ok(Self {
            name,
            level: state.resources.get("level").copied().unwrap_or(1) as u32,
            plots: state.owned_plots()?,
            objects,
        })
    }

    pub fn render_scene(&self, scene: &Scene) -> Result<Scene, String> {
        let world = scene
            .world
            .as_ref()
            .ok_or(msg!(online.missing_base_map_data, ru))?;
        let fences = self
            .objects
            .iter()
            .filter(|e| world.fences.contains_key(&e.type_id))
            .map(|e| (e.x as i32, e.y as i32))
            .collect();
        let mut view = scene.clone();
        view.entities.clear();
        for (i, e) in self.objects.iter().enumerate() {
            let d = world
                .catalog
                .get(&e.type_id)
                .ok_or(msg!(online.unknown_base_object, ru))?;
            let direction = if e.direction == 0 && d.kind == "obstacles" {
                crate::world::SE
            } else {
                e.direction
            };
            let at = (e.x as i32, e.y as i32);
            let tracks = world
                .fences
                .get(&e.type_id)
                .and_then(|f| f.get(&connected_fence_variant(&fences, at)))
                .or_else(|| {
                    scene
                        .upgrades
                        .as_ref()?
                        .models
                        .get(e.model.as_ref()?)?
                        .variants
                        .get(&direction)
                })
                .or_else(|| d.tracks(e.stage, direction))
                .ok_or_else(|| {
                    format!(msg!(online.missing_graphics_for_base_object, ru), e.type_id)
                })?;
            let mut tracks = tracks.clone();
            if e.stage == 3
                && let Some(animation) = e.working
                && let Some(work) = world.working.get(&e.type_id)
            {
                work.apply(animation, direction, &mut tracks);
            }
            let mut entity = crate::Entity {
                uid: format!("visit-{i}"),
                type_id: e.type_id,
                kind: d.kind.clone(),
                name: d.name.clone(),
                x: e.x,
                y: e.y,
                direction,
                width: d.width,
                height: d.height,
                archived: serde_json::json!({"uid": format!("visit-{i}"), "type": e.type_id,
                    "x":e.x+16., "y":e.y+16., "direction":direction,
                    "state": e.stage, "productionType": 0}),
                tracks,
            };
            if e.fallen {
                crate::unit_recovery::wreck_tracks(scene, &mut entity, e.model.as_deref());
            }
            view.entities.push(entity);
            if e.type_id == 1000 {
                let [x, y] = scene.projection.project(e.x, e.y);
                view.camera = [x, y, 0.68];
            }
        }
        Ok(view)
    }
}

pub fn raid_camera(projection: &crate::Projection, mission: &crate::battle::Mission) -> [f64; 3] {
    // Frame the base and its landing perimeter, independently of the larger
    // walkable map. Expanding movement must not move the initial camera away.
    let [x, y, w, h] = if let (Some(x), Some(y), Some(right), Some(bottom)) = (
        mission
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .map(|z| z.x + crate::battle::OFFSET)
            .min(),
        mission
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .map(|z| z.y + crate::battle::OFFSET)
            .min(),
        mission
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .map(|z| z.x + z.w + crate::battle::OFFSET)
            .max(),
        mission
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .map(|z| z.y + z.h + crate::battle::OFFSET)
            .max(),
    ) {
        [x, y, right - x, bottom - y]
    } else {
        mission.fog
    };
    let offset = crate::battle::OFFSET as f64;
    let [x, y] = projection.project(
        x as f64 - offset + w as f64 / 2.,
        y as f64 - offset + h as f64 / 2.,
    );
    [x, y, 0.68]
}

pub(crate) fn configure_raid_mine(scene: &mut Scene) {
    let (Some(world), Some(combat)) = (&scene.world, &mut scene.combat) else {
        return;
    };
    // The Flash pack includes a complete black body and its conveyor per facing.
    if world.flash_rotations.contains(&1010) {
        return;
    }
    let Some(mine) = world.catalog.get(&1010) else {
        return;
    };
    // The idle conveyor uses the same atlas and offsets for both factions.
    // PvP stores the building body and the conveyor as separate layers.
    if let Some(tracks) = combat.sprites.get_mut("1010/black/sw/done")
        && let Some(source) = mine.variants.get(&crate::world::SW)
    {
        tracks.extend(source.iter().filter(|track| track.fps > 0.).cloned());
    }
    let texture = "assets/bs_buildings_006_mine_01_black_se_frame3.png";
    if let Some(info) = scene.textures.get(texture)
        && let Some(mut tracks) = mine.variants.get(&crate::world::SE).cloned()
        && let Some(body) = tracks.get_mut(1)
    {
        // The intact black SE body has its own pivot in the building JSON.
        *body = crate::Track {
            texture: texture.into(),
            fps: 0.,
            frames: vec![vec![crate::Sprite {
                src: [0, 0, info.width, info.height],
                rect: [-167., -189., info.width as f64, info.height as f64],
            }]]
            .into(),
            ambient: None,
        };
        combat.sprites.insert("1010/black/se/done".into(), tracks);
    }
}

pub fn install_raid(scene: &mut Scene, mission: crate::battle::Mission) -> Result<(), String> {
    let opponent = mission
        .opponent
        .as_ref()
        .ok_or(msg!(online.missing_opponent, ru))?;
    if mission.mission != RAID || mission.mission_id != RAID_ID {
        return Err(msg!(online.unknown_online_battle_format, ru).into());
    }
    let camera = raid_camera(&scene.projection, &mission);
    let mut fences = std::collections::BTreeMap::new();
    if let Some(world) = &scene.world {
        let positions = mission
            .entities
            .iter()
            .filter(|e| world.fences.contains_key(&e.id))
            .map(|e| (e.x as i32, e.y as i32))
            .collect();
        for e in &mission.entities {
            let at = (e.x as i32, e.y as i32);
            if let Some(tracks) = world
                .fences
                .get(&e.id)
                .and_then(|variants| variants.get(&connected_fence_variant(&positions, at)))
            {
                fences.insert(format!("{},{}", at.0, at.1), tracks.clone());
            }
        }
    }
    if opponent.resources.iter().any(|r| *r < 0) {
        return Err(msg!(online.invalid_opponent_resources, ru).into());
    }
    let mut ground_details = scene.ground_details.clone();
    // Keep the field on the ground layer even when its harvester is destroyed.
    // Old raids and fields that never moved use the original terrain.
    for deposit in scene.entities.iter().filter(|e| e.is_crystal_field()) {
        let [a, b] = opponent
            .relocated_fields
            .get(&deposit.uid)
            .map_or([deposit.x, deposit.y], |p| p.map(f64::from));
        let [x, y] = scene.projection.project(a, b);
        for track in &deposit.tracks {
            ground_details.extend(track.frame(0.).map(|sprite| {
                let [left, top, w, h] = sprite.rect;
                crate::TerrainSprite {
                    texture: track.texture.clone(),
                    src: sprite.src,
                    rect: [x + left, y + top, w, h],
                }
            }));
        }
    }
    let combat = scene
        .combat
        .as_mut()
        .ok_or(msg!(online.missing_pvp_data, ru))?;
    combat.views.insert(
        RAID.into(),
        crate::battle::MissionView {
            ground_details,
            ground_detail_layer: scene.ground_detail_layer.or(Some(scene.terrain.len())),
            terrain: scene.terrain.clone(),
            camera,
            sprites: Default::default(),
            fences,
        }
        .into(),
    );
    combat.missions.insert(RAID.into(), mission.into());
    Ok(())
}
