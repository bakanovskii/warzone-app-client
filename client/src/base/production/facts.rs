//! Profile v2. Fold closed operations once, retaining the provenance of live
//! objects and pending orders. Neither a read nor a retry opens the audit log.
use super::{Action, State};
use crate::Scene;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub const FORMAT: &str = "warzone-desktop-state-v2";
const IMPORT: &str = "warzone-desktop-state-v1";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileFacts {
    pub through: u64,
    pub completed: BTreeSet<u32>,
    pub clock_ms: i64,
    pub returned_at: BTreeMap<String, i64>,
    pub raid_gold: i64,
    pub raid_drops: i64,
}

impl State {
    pub fn profile_migrated(&self) -> bool {
        self.format == FORMAT && self.facts.is_some()
    }

    pub(super) fn profile_header_valid(&self) -> bool {
        match &self.facts {
            None => self.format == IMPORT,
            Some(f) => {
                self.format == FORMAT
                    && f.through <= self.revision
                    && f.raid_gold >= 0
                    && f.raid_drops >= 0
                    && (0..i32::MAX as i64 * 1000).contains(&f.clock_ms)
                    && f.clock_ms / 1000 <= self.last_action_time
            }
        }
    }

    pub fn checkpoint_due(&self) -> bool {
        self.facts
            .as_ref()
            .is_some_and(|f| self.revision.saturating_sub(f.through) >= 512)
    }

    pub fn migrate_profile(&mut self, scene: &Scene) -> Result<(), String> {
        if self.profile_migrated() {
            return self.validate(scene);
        }
        self.fold_profile(scene, 0)
    }

    /// Keep a suffix for UI events and the current command. The cut may not
    /// bisect an order or a battle. Orders still open at the cut stay live.
    pub fn fold_profile(&mut self, scene: &Scene, recent: usize) -> Result<(), String> {
        self.validate(scene)?;
        let mut last = 0;
        for a in &self.actions {
            if a.sequence <= last || a.sequence > self.revision {
                return Err("Invalid profile receipt order".into());
            }
            last = a.sequence;
        }
        let mut facts = self.facts.clone().unwrap_or_default();
        let limit = self.actions.len().saturating_sub(recent);
        let mut through = limit
            .checked_sub(1)
            .and_then(|i| self.actions.get(i))
            .map_or(0, |a| a.sequence);
        if recent == 0 {
            through = self.revision;
        }
        // Keep a complete combat ledger for a live or paused mission and for
        // sessions that extend into the display suffix.
        let mut live = HashSet::new();
        if let Some(session) = &self.mission {
            live.insert(session.id.as_str());
        }
        let mut losses = HashMap::new();
        let mut orders = HashMap::<&str, Vec<u64>>::new();
        let mut repairs = HashMap::<&str, Vec<u64>>::new();
        let mut closed = HashSet::new();
        let mut pending_topup = None;
        for a in &self.actions {
            let uid = a.uid.as_str();
            if a.sequence > through {
                live.insert(uid);
                if let Some(src) = &a.source {
                    live.insert(&src.uid);
                }
                continue;
            }
            if !a.quest_events_pending.is_empty() {
                return Err("Cannot checkpoint pending quest events".into());
            }
            if let Some(t) = a.at_ms {
                facts.clock_ms = facts.clock_ms.max(t);
            }
            match a.kind.as_str() {
                "mission_win" => {
                    facts.completed.insert(a.recipe);
                }
                "mission_casualty" | "pvp_defence_casualty" => {
                    losses.insert(uid, a);
                }
                "unit_recovery_finish" | "unit_recovery_trained" => {
                    // A defence resolved late may only injure a unit from the
                    // same deployment. Training and treatment reset its life.
                    facts
                        .returned_at
                        .entry(a.uid.clone())
                        .and_modify(|at| *at = (*at).max(a.at))
                        .or_insert(a.at);
                    losses.remove(uid);
                }
                "unit_recovery_compensation" => {
                    losses.remove(uid);
                }
                "pvp_building_damage" => {
                    repairs.insert(uid, vec![a.sequence]);
                }
                "building_repair_start" => {
                    if let Some(chain) = repairs.get_mut(uid) {
                        chain.push(a.sequence);
                    }
                }
                "building_repair" => {
                    // Initial damage imported from the seed needs its first repair.
                    if let Some(chain) = repairs.remove(uid) {
                        closed.extend(chain);
                        closed.insert(a.sequence);
                    }
                }
                "production_resource_topup" => pending_topup = Some(a.sequence),
                "start" | "workshop_start" => {
                    let mut chain = vec![a.sequence];
                    if let Some(seq) = pending_topup
                        .take()
                        .filter(|s| s.checked_add(1) == Some(a.sequence))
                    {
                        chain.push(seq);
                    }
                    orders.insert(uid, chain);
                }
                "gather_resource" | "gather_material" | "resource_speedup" | "workshop_speedup" => {
                    if let Some(chain) = orders.get_mut(uid) {
                        chain.push(a.sequence);
                    }
                }
                "collect" | "workshop_collect" => {
                    if let Some(chain) = orders.remove(uid) {
                        closed.extend(chain);
                        closed.insert(a.sequence);
                    }
                }
                "process_cancel" => {
                    orders.remove(uid);
                }
                _ => {}
            }
        }
        // A still injured unit needs exactly one deployment, its loss and the
        // settlement timestamp that starts its recovery window.
        let reserved = losses
            .values()
            .filter_map(|a| a.source.as_ref().map(|s| (s.uid.as_str(), a.uid.as_str())))
            .collect::<HashSet<_>>();
        let witnesses = reserved
            .iter()
            .map(|&(session, _)| session)
            .collect::<HashSet<_>>();
        let current_loss = |a: &Action| {
            losses
                .get(a.uid.as_str())
                .is_some_and(|loss| a.sequence >= loss.sequence)
        };
        facts.returned_at.retain(|uid, _| {
            self.entities
                .get(uid)
                .is_some_and(|v| v["isDeleted"] != true)
        });
        let mut next = self.clone();
        next.actions = Default::default();
        for a in &self.actions {
            let uid = a.uid.as_str();
            let origin = a
                .source
                .as_ref()
                .map(|s| s.uid.as_str())
                .unwrap_or_default();
            let keep = a.sequence > through
                || (!closed.contains(&a.sequence)
                    && match a.kind.as_str() {
                        // These payments and daily rewards are committed to the
                        // wallet, inventory, truce deadline and mission queue.
                        "daily_read" | "daily_claim" | "shop_buy" | "material_buy"
                        | "truce_use" | "truce_buy" | "league_banknotes" | "world_move"
                        | "world_rotate" => false,
                        "mission_open" | "mission_win" | "mission_defeat" | "pvp_retreat" => {
                            live.contains(uid) || witnesses.contains(uid)
                        }
                        "mission_pause" | "mission_resume" | "mission_action"
                        | "mission_return" | "mission_cancel" | "pvp_loot" => live.contains(uid),
                        "mission_destroy_bonus"
                        | "mission_destroy_bonus_v2"
                        | "mission_move_bonus" => live.contains(origin),
                        "mission_deploy" => {
                            live.contains(origin) || reserved.contains(&(origin, uid))
                        }
                        "mission_casualty"
                        | "pvp_defence_casualty"
                        | "unit_recovery_start"
                        | "unit_recovery_start_v2"
                        | "unit_recovery_start_v3"
                        | "unit_recovery_start_v4"
                        | "unit_recovery_finish"
                        | "unit_recovery_compensation"
                        | "unit_recovery_topup"
                        | "unit_recovery_expire"
                        | "unit_recovery_discard" => current_loss(a),
                        // Unknown receipts must survive future revisions.
                        _ => true,
                    });
            if keep {
                next.actions.push(a.clone());
            } else if a.kind == "pvp_loot" && a.recipe == crate::achievements::TUTORIAL_RAID {
                let gold = a.gains.get("playMoney").copied().unwrap_or(0);
                if gold < 0 {
                    return Err("Negative raid income".into());
                }
                facts.raid_gold = facts
                    .raid_gold
                    .checked_add(gold)
                    .ok_or("Raid income overflow")?;
                facts.raid_drops = facts
                    .raid_drops
                    .checked_add(i64::from(!a.entropy.is_empty()))
                    .ok_or("Raid drops overflow")?;
            }
        }
        facts.through = facts.through.max(through);
        next.format = FORMAT.into();
        next.facts = Some(facts);
        next.validate(scene)?;
        *self = next;
        Ok(())
    }
}
