//! One crate per Moscow day for perfect player attacks.
//! The settlement receipt travels with the final battle state, even on reconnect.
use crate::{
    Scene, daily,
    inventory::{FULL_ENERGY, SMALL_ENERGY},
    online::RAID,
    production::State,
    systems::Award,
    tuning::{CRATE_COINS, CRATE_ITEMS, CRATE_PERCENT, CRATE_QUANTITIES},
};
use serde::{Deserialize, Serialize};

pub use crate::tuning::CRATE_REQUIRED_WINS as REQUIRED_WINS;
const _: () = {
    // At most six legible symbols fit in the two progress strips.
    assert!(REQUIRED_WINS > 0 && REQUIRED_WINS <= 6);
    let mut i = 0;
    let mut total = 0;
    while i < CRATE_PERCENT.len() {
        assert!(matches!(
            CRATE_ITEMS[i],
            0 | FULL_ENERGY | SMALL_ENERGY | 4801..=4806
        ));
        assert!(CRATE_QUANTITIES[i] > 0 && CRATE_QUANTITIES[i] < i32::MAX as i64);
        total += CRATE_PERCENT[i];
        i += 1;
    }
    assert!(total == 100);
    i = 0;
    while i < CRATE_COINS.len() {
        assert!(CRATE_COINS[i] > 0 && CRATE_COINS[i] < i32::MAX as i64);
        i += 1;
    }
};

const KEY: &str = "__raid_crate_v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Reward {
    pub coins: i64,
    /// Zero means free banknotes.
    pub item_id: u32,
    pub count: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct Receipt {
    last_battle: i64,
    session: String,
    progress: u8,
    #[serde(default = "legacy_required_wins")]
    required: u8,
    paid_day: Option<i64>,
    reward: Option<Reward>,
}

fn legacy_required_wins() -> u8 {
    3
}

impl Receipt {
    fn load(state: &State) -> Result<Self, String> {
        match state.systems.as_ref().and_then(|s| s.preferences.get(KEY)) {
            None => Ok(Self::default()),
            Some(v) => Self::deserialize(v).map_err(|e| e.to_string()),
        }
    }

    fn progress_at(&self, now: i64) -> u8 {
        if self.paid_day.is_some_and(|d| daily::day(now) <= d) {
            REQUIRED_WINS
        } else if self.progress == self.required {
            0
        } else {
            // A lower goal can bring an unpaid player within one win of a crate.
            self.progress.min(REQUIRED_WINS - 1)
        }
    }
}

pub fn progress(state: &State, wall_seconds: i64) -> u8 {
    Receipt::load(state)
        .unwrap_or_default()
        .progress_at(wall_seconds)
}

fn result(state: &State) -> Option<Receipt> {
    let current = state.mission.as_ref()?;
    if current.battle.mission != RAID || current.battle.result.as_deref() != Some("win") {
        return None;
    }
    let receipt = Receipt::load(state).ok()?;
    (receipt.session == current.id && receipt.last_battle > 0).then_some(receipt)
}

/// Frozen for this result even if the player leaves the dialog open over midnight.
pub fn result_progress(state: &State) -> Option<u8> {
    Some(result(state)?.progress)
}

pub fn reward(state: &State) -> Option<Reward> {
    result(state)?.reward
}

pub fn coins(level: i64) -> i64 {
    CRATE_COINS[daily::band(level)]
}

fn draw(level: i64, mut random: impl FnMut() -> Result<u32, String>) -> Result<Reward, String> {
    // Drop the incomplete last bucket to keep all 100 outcomes equiprobable.
    let mut word = random()?;
    while word >= u32::MAX - u32::MAX % 100 {
        word = random()?;
    }
    let mut ticket = word % 100;
    for (i, weight) in CRATE_PERCENT.into_iter().enumerate() {
        if ticket < weight {
            return Ok(Reward {
                coins: coins(level),
                item_id: CRATE_ITEMS[i],
                count: CRATE_QUANTITIES[i],
            });
        }
        ticket -= weight;
    }
    unreachable!("crate probabilities sum to 100")
}

/// Called only in the server's locked profile transaction, after replay settlement.
/// One active raid per account makes committed result IDs strictly increasing.
pub fn settle(
    state: &mut State,
    scene: &Scene,
    result_id: i64,
    now: i64,
    random: impl FnMut() -> Result<u32, String>,
) -> Result<bool, String> {
    let Some(session) = state.mission.as_ref() else {
        return Ok(false);
    };
    if session.battle.mission != RAID
        || session.battle.result.as_deref() != Some("win")
        || session
            .battle
            .pvp_score()
            .is_none_or(|score| score.stars != 3)
    {
        return Ok(false);
    }
    let mut receipt = Receipt::load(state)?;
    if result_id <= receipt.last_battle || session.id == receipt.session {
        return Ok(false);
    }
    receipt.last_battle = result_id;
    receipt.session.clone_from(&session.id);
    receipt.reward = None;
    let previous = receipt.progress_at(now);
    receipt.required = REQUIRED_WINS;
    receipt.progress = previous.saturating_add(1).min(REQUIRED_WINS);
    if previous == REQUIRED_WINS - 1 {
        let prize = draw(state.resources["level"], random)?;
        let awards = [
            Award {
                kind: "playMoney".into(),
                item_id: 0,
                count: prize.coins.to_string(),
            },
            Award {
                kind: if prize.item_id == 0 {
                    "realMoney"
                } else {
                    "item"
                }
                .into(),
                item_id: prize.item_id,
                count: prize.count.to_string(),
            },
        ];
        daily::credit_awards(state, scene, &awards, now)?;
        state.sync_preferences();
        receipt.reward = Some(prize);
        receipt.paid_day = Some(daily::day(now));
    }
    state
        .systems
        .as_mut()
        .ok_or("Missing preferences")?
        .preferences
        .insert(KEY.into(), serde_json::json!(receipt));
    Ok(receipt.reward.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{battle::Battle, mission::Session};
    use std::{collections::BTreeMap, path::Path};

    #[test]
    fn changing_goal_does_not_open_a_second_crate() {
        let old = Receipt {
            progress: 2,
            required: 2,
            paid_day: Some(0),
            ..Default::default()
        };
        assert_eq!(old.progress_at(0), REQUIRED_WINS);
        assert_eq!(old.progress_at(86400), 0);
        let pending = Receipt {
            progress: 4,
            required: 5,
            ..old
        };
        assert_eq!(pending.progress_at(86400), REQUIRED_WINS - 1);
    }

    #[test]
    fn rewards_cover_all_rolls_and_daily_level_bands() {
        let mut frequencies = BTreeMap::new();
        for word in 0..100 {
            let r = draw(14, || Ok(word)).unwrap();
            *frequencies.entry((r.item_id, r.count)).or_insert(0) += 1;
        }
        assert_eq!(
            frequencies,
            BTreeMap::from([
                ((4801, 2), 25),
                ((4804, 2), 25),
                ((4000, 1), 20),
                ((4008, 2), 15),
                ((4802, 1), 5),
                ((4805, 1), 5),
                ((0, 5), 5),
            ])
        );
        assert_eq!(
            [5, 9, 10, 14, 15, 19, 20, 29, 30, 40].map(coins),
            [300, 300, 600, 600, 900, 900, 1200, 1200, 2400, 2400]
        );
        let mut words = [u32::MAX, 95].into_iter();
        assert_eq!(draw(5, || Ok(words.next().unwrap())).unwrap().item_id, 0);
    }

    #[test]
    fn only_perfect_wins_carry_and_only_one_crate_is_paid_per_moscow_day() {
        let scene =
            Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
        let mut state = State::seed(&scene, "crates".into()).unwrap();
        state.resources.insert("level".into(), 15);
        state.inventory.remove("4801");
        state.sync_preferences();
        let balance = state.resources["playMoney"];
        let mut battle =
            Battle::new(scene.combat.as_ref().unwrap(), "pvptutorial_1", vec![]).unwrap();
        battle.result = Some("win".into());
        for u in &mut battle.units {
            u.hp = 0;
        }
        battle.pvp.as_mut().unwrap().headquarters_destroyed = true;
        state.mission = Some(Session {
            id: "tutorial".into(),
            opened: 1,
            camera_serial: 0,
            camera: [0.; 3],
            upgrade_classes: None,
            reward_eligible: true,
            battle,
        });
        let midnight = 21 * 3600;
        let no_roll = || -> Result<u32, String> { panic!("unexpected random roll") };
        assert!(!settle(&mut state, &scene, 1, 1, no_roll).unwrap());
        let b = &mut state.mission.as_mut().unwrap().battle;
        b.mission = RAID.into();
        b.result = Some("lose".into());
        assert!(!settle(&mut state, &scene, 2, 1, no_roll).unwrap());
        let b = &mut state.mission.as_mut().unwrap().battle;
        b.result = Some("win".into());
        for u in &mut b.units {
            u.hp = 1;
        }
        assert!(!settle(&mut state, &scene, 3, 1, no_roll).unwrap());
        assert_eq!(progress(&state, 1), 0);
        for u in &mut state.mission.as_mut().unwrap().battle.units {
            u.hp = 0;
        }
        let win = |s: &mut State, id: i64, now, word| {
            s.mission.as_mut().unwrap().id = format!("raid-{id}");
            settle(s, &scene, id, now, || Ok(word)).unwrap()
        };
        assert!(!win(&mut state, 4, midnight - 2, 0));
        assert!(!win(&mut state, 5, midnight - 1, 0));
        assert!(!settle(&mut state, &scene, 5, midnight, no_roll).unwrap());
        assert_eq!(progress(&state, midnight), 2);
        assert!(win(&mut state, 6, midnight, 0));
        assert_eq!(
            reward(&state),
            Some(Reward {
                item_id: 4801,
                count: 2,
                coins: 900
            })
        );
        assert_eq!(state.resources["playMoney"], balance + 900);
        assert_eq!(state.inventory["4801"], 2);
        assert!(!settle(&mut state, &scene, 6, midnight + 1, no_roll).unwrap());
        assert_eq!(progress(&state, midnight + 86400), 0);
        assert_eq!(result_progress(&state), Some(3));
        assert!(!win(&mut state, 7, midnight + 2, 95));
        assert_eq!(result_progress(&state), Some(3));
        assert_eq!(reward(&state), None);
        let cash = state.resources["realMoney"];
        let free = state.systems.as_ref().unwrap().integer("realMoneyFree");
        assert!(!win(&mut state, 8, midnight + 86400, 95));
        assert!(!win(&mut state, 9, midnight + 86400, 95));
        assert!(win(&mut state, 10, midnight + 86400, 95));
        assert_eq!(state.resources["playMoney"], balance + 1800);
        assert_eq!(state.resources["realMoney"], cash + 5);
        assert_eq!(
            state.systems.as_ref().unwrap().integer("realMoneyFree"),
            free + 5
        );
    }
}
