//! Stable profile labels. Commands choose an EventKind. Only deserialization
//! can introduce a historical or unrecognized label from a stored receipt.
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::fmt;

/// Retention after handling complete production and repair chains.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptPolicy {
    Settled,
    Settlement,
    Battle,
    Bonus,
    Deployment,
    Wound,
    Evidence,
    Adjustment,
    Unknown,
}

/// The label read from a save. Writers convert an [EventKind] into this type.
/// A retired refund can still be read, but cannot be issued by name.
///
/// ```compile_fail
/// use warzone_app_client::production::ReceiptKind;
/// let _: ReceiptKind = "operator_material_refund".into();
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReceiptKind(Stored);

#[derive(Clone, Debug, Eq, PartialEq)]
enum Stored {
    Current(EventKind),
    Historical(&'static str, ReceiptPolicy),
    Unknown(Box<str>),
}

// One declaration binds the writer, serialized spelling and compaction rule.
// Duplicate wire labels would otherwise silently shadow a policy on read.
macro_rules! event_kinds {
    ($($kind:ident => $name:literal, $policy:ident;)+
     @historical { $($old:literal, $rule:ident;)* }) => {
        /// Every event that gameplay can create today.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum EventKind { $($kind,)+ }

        const _: () = {
            $(assert!(!matches!(ReceiptPolicy::$policy, ReceiptPolicy::Unknown));)+
            $(assert!(!matches!(ReceiptPolicy::$rule, ReceiptPolicy::Unknown));)*
        };

        impl EventKind {
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$kind => $name,)+ }
            }

            const fn policy(self) -> ReceiptPolicy {
                match self { $(Self::$kind => ReceiptPolicy::$policy,)+ }
            }
        }

        impl ReceiptKind {
            #[deny(unreachable_patterns)]
            fn decode(name: &str) -> Self {
                match name {
                    $($name => EventKind::$kind.into(),)+
                    $($old => Self(Stored::Historical($old, ReceiptPolicy::$rule)),)*
                    _ => Self(Stored::Unknown(name.into())),
                }
            }
        }

        #[test]
        fn every_label_round_trips_with_its_policy() {
            for (event, name, policy) in [$( (EventKind::$kind, $name, ReceiptPolicy::$policy), )+] {
                let saved = ReceiptKind::from(event);
                assert_eq!(saved.policy(), policy);
                assert_eq!(serde_json::to_value(&saved).unwrap(), name);
                assert_eq!(serde_json::from_value::<ReceiptKind>(name.into()).unwrap(), saved);
            }
            for (name, policy) in [$( ($old, ReceiptPolicy::$rule), )*] {
                let saved: ReceiptKind = serde_json::from_value(name.into()).unwrap();
                assert!(matches!(saved.0, Stored::Historical(..)));
                assert_eq!(saved.policy(), policy);
                assert_eq!(serde_json::to_value(&saved).unwrap(), name);
            }
        }
    };
}

event_kinds! {
    DailyRead => "daily_read", Settled;
    DailyClaim => "daily_claim", Settled;
    ShopBuy => "shop_buy", Settled;
    MaterialBuy => "material_buy", Settled;
    TruceUse => "truce_use", Settled;
    EnergyCanUse => "energy_can_use", Settled;
    TruceBuy => "truce_buy", Settled;
    LeagueBanknotes => "league_banknotes", Settled;
    LeagueEnergyStored => "league_energy_stored", Settled;
    LeagueUnitStored => "league_unit_stored", Settled;
    WorldMove => "world_move", Settled;
    WorldRotate => "world_rotate", Settled;
    MissionOpen => "mission_open", Settlement;
    MissionWin => "mission_win", Settlement;
    MissionDefeat => "mission_defeat", Settlement;
    PvpRetreat => "pvp_retreat", Settlement;
    MissionPause => "mission_pause", Battle;
    MissionResume => "mission_resume", Battle;
    MissionAction => "mission_action", Battle;
    MissionReturn => "mission_return", Battle;
    MissionCancel => "mission_cancel", Battle;
    PvpLoot => "pvp_loot", Battle;
    MissionDestroyBonus => "mission_destroy_bonus", Bonus;
    MissionDestroyBonusV2 => "mission_destroy_bonus_v2", Bonus;
    MissionMoveBonus => "mission_move_bonus", Bonus;
    MissionDeploy => "mission_deploy", Deployment;
    MissionCasualty => "mission_casualty", Wound;
    PvpDefenceCasualty => "pvp_defence_casualty", Wound;
    UnitRecoveryStartV3 => "unit_recovery_start_v3", Wound;
    UnitRecoveryStartV4 => "unit_recovery_start_v4", Wound;
    UnitRecoveryFinish => "unit_recovery_finish", Wound;
    UnitRecoveryTopup => "unit_recovery_topup", Wound;
    UnitRecoveryExpire => "unit_recovery_expire", Wound;
    UnitRecoveryDiscard => "unit_recovery_discard", Wound;
    AchievementClaim => "achievement_claim", Evidence;
    BankFree => "bank_free", Evidence;
    BuildingBuy => "building_buy", Evidence;
    BuildingFinish => "building_finish", Evidence;
    BuildingRepair => "building_repair", Evidence;
    BuildingRepairStart => "building_repair_start", Evidence;
    BuildingResourceTopup => "building_resource_topup", Evidence;
    BuildingSpeedup => "building_speedup", Evidence;
    Collect => "collect", Evidence;
    EntitySell => "entity_sell", Evidence;
    FlightResearch => "flight_research", Evidence;
    FlightResearchTouch => "flight_research_touch", Evidence;
    FlightUpgrade => "flight_upgrade", Evidence;
    FlightUpgradeTouch => "flight_upgrade_touch", Evidence;
    GatherMaterial => "gather_material", Evidence;
    GatherResearch => "gather_research", Evidence;
    GatherResource => "gather_resource", Evidence;
    GatherUpgradeFlight => "gather_upgrade_flight", Evidence;
    LandBuyCashV2 => "land_buy_cash_v2", Evidence;
    LandBuyCoinsV2 => "land_buy_coins_v2", Evidence;
    LandBuyShortfallV2 => "land_buy_shortfall_v2", Evidence;
    LandBuyCashV3 => "land_buy_cash_v3", Evidence;
    LandBuyCoinsV3 => "land_buy_coins_v3", Evidence;
    LandBuyShortfallV3 => "land_buy_shortfall_v3", Evidence;
    LandCompensation => "land_compensation", Evidence;
    LeagueZombieGrant => "league_zombie_grant", Evidence;
    ObstacleBonus => "obstacle_bonus", Evidence;
    ObstacleClear => "obstacle_clear", Evidence;
    ProcessCancel => "process_cancel", Evidence;
    ProcessCancelBuilding => "process_cancel_building", Evidence;
    ProductionResourceTopup => "production_resource_topup", Evidence;
    PvpBuildingDamage => "pvp_building_damage", Evidence;
    QuestClaim => "quest_claim", Evidence;
    QuestStoryNext => "quest_story_next", Evidence;
    QuestStoryOpen => "quest_story_open", Evidence;
    RecipeUnlock => "recipe_unlock", Evidence;
    ResearchBuy => "research_buy", Evidence;
    ResearchFinish => "research_finish", Evidence;
    ResearchSpeedup => "research_speedup", Evidence;
    ResearchStart => "research_start", Evidence;
    ResearchUnlock => "research_unlock", Evidence;
    ResourceSpeedup => "resource_speedup", Evidence;
    ShopAccess => "shop_access", Evidence;
    ShopEntity => "shop_entity", Evidence;
    ShopResourceTopup => "shop_resource_topup", Evidence;
    Start => "start", Evidence;
    TestSkalovGrant => "test_skalov_grant", Evidence;
    TestZombieGrant => "test_zombie_grant", Evidence;
    TutorialBaseFinish => "tutorial_base_finish", Evidence;
    UnitRecoveryLegacy => "unit_recovery_legacy", Evidence;
    UnitRecoveryLink => "unit_recovery_link", Evidence;
    UnitRecoveryTrained => "unit_recovery_trained", Evidence;
    UnitTrain => "unit_train", Evidence;
    UpgradeBuy => "upgrade_buy", Evidence;
    UpgradeFinish => "upgrade_finish", Evidence;
    UpgradeSpeedup => "upgrade_speedup", Evidence;
    UpgradeStart => "upgrade_start", Evidence;
    WorkshopCollect => "workshop_collect", Evidence;
    WorkshopSpeedup => "workshop_speedup", Evidence;
    WorkshopStart => "workshop_start", Evidence;
    WorkshopUnlock => "workshop_unlock", Evidence;

    @historical {
        "unit_recovery_start", Wound;
        "unit_recovery_start_v2", Wound;
        "unit_recovery_compensation", Wound;
        "gather_upgrade", Evidence;
        "land_buy_cash", Evidence;
        "land_buy_coins", Evidence;
        "land_buy_shortfall", Evidence;
        "shop_rare_unit", Evidence;
        "shop_rare_unit_v2", Evidence;
        "operator_material_refund", Adjustment;
        "land_refund", Adjustment;
        "land_reversed_cash_v2", Adjustment;
        "land_reversed_coins_v2", Adjustment;
    }
}

impl From<EventKind> for ReceiptKind {
    fn from(kind: EventKind) -> Self {
        Self(Stored::Current(kind))
    }
}

impl ReceiptKind {
    pub fn as_str(&self) -> &str {
        match &self.0 {
            Stored::Current(k) => k.as_str(),
            Stored::Historical(name, _) => name,
            Stored::Unknown(name) => name,
        }
    }

    pub fn policy(&self) -> ReceiptPolicy {
        match self.0 {
            Stored::Current(k) => k.policy(),
            Stored::Historical(_, rule) => rule,
            Stored::Unknown(_) => ReceiptPolicy::Unknown,
        }
    }
}

impl std::ops::Deref for ReceiptKind {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq<&str> for ReceiptKind {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl Serialize for ReceiptKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ReceiptKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Label;
        impl de::Visitor<'_> for Label {
            type Value = ReceiptKind;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a profile event name")
            }

            fn visit_str<E: de::Error>(self, name: &str) -> Result<Self::Value, E> {
                Ok(ReceiptKind::decode(name))
            }
        }
        deserializer.deserialize_str(Label)
    }
}

#[test]
fn unknown_suffixes_survive_without_inheriting_a_known_policy() {
    for name in [
        "world_move_v2",
        "daily_claim_extra",
        "operator_material_refund_v2",
        "ручное_возмещение",
    ] {
        let saved: ReceiptKind = serde_json::from_value(name.into()).unwrap();
        assert_eq!(saved.policy(), ReceiptPolicy::Unknown);
        assert_eq!(serde_json::to_value(&saved).unwrap(), name);
    }
    assert!(serde_json::from_str::<ReceiptKind>("17").is_err());
}
