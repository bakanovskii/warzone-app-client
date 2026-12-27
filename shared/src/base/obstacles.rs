//! SceneMain.deleteItemStart/Confirm and original delayed block0x86768.
use crate::production::EventKind;
use crate::{
    Scene, Track,
    construction::Bonus,
    production::{Action, State, number, order::progression},
    systems::Award,
    tuning::{OBSTACLE_CLEAR_HISTORY, OBSTACLE_CLEAR_SECONDS},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
const PENDING: &str = "__native_obstacle_clears";

// Only pre-archive profiles can carry a separate duration preference.
fn timer_key(uid: &str) -> String {
    format!("__obstacle_seconds_{uid}")
}

fn recorded_seconds(seconds: Option<&serde_json::Value>) -> Result<i64, String> {
    match seconds {
        None => Ok(OBSTACLE_CLEAR_HISTORY[0]),
        Some(v) => v
            .as_i64()
            .filter(|&n| n == OBSTACLE_CLEAR_SECONDS || OBSTACLE_CLEAR_HISTORY.contains(&n))
            .ok_or_else(|| "Invalid obstacle duration".into()),
    }
}

struct Clearing<'a> {
    start: &'a Action,
    deadline: i64,
    rewards: &'static [Bonus; 2],
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Config {
    pub types: BTreeMap<u32, Vec<Bonus>>,
    pub tractor: Track,
}
impl Config {
    pub(crate) fn validate_rules(&self) -> Result<(), String> {
        if self.types.is_empty()
            || self.types.len() > 128
            || self.types.iter().any(|(id, bs)| {
                !(8000..8100).contains(id)
                    || bs.len() != 2
                    || bs[0].kind != "experience"
                    || bs[1].kind != "playMoney"
                    || bs.iter().any(|b| {
                        b.count < 0
                            || b.count >= i32::MAX as i64
                            || !(0..=100).contains(&b.probability)
                    })
            })
        {
            return Err("Invalid obstacle clearing rules".into());
        }
        Ok(())
    }

    pub(crate) fn validate_art(&self, scene: &Scene) -> Result<(), String> {
        let t = &self.tractor;
        let image = scene
            .textures
            .get(&t.texture)
            .ok_or("Missing tractor atlas")?;
        if !t.fps.is_finite()
            || t.fps <= 0.
            || t.fps > 240.
            || t.frames.is_empty()
            || t.frames.len() > 2000
            || t.frames.iter().any(|f| {
                f.len() > 128
                    || f.iter().any(|p| {
                        p.src[0]
                            .checked_add(p.src[2])
                            .is_none_or(|n| n > image.width)
                            || p.src[1]
                                .checked_add(p.src[3])
                                .is_none_or(|n| n > image.height)
                            || p.rect.iter().any(|n| !n.is_finite())
                            || p.rect[2] <= 0.
                            || p.rect[3] <= 0.
                    })
            })
        {
            return Err("Invalid tractor animation bounds".into());
        }
        Ok(())
    }
}
impl State {
    pub(crate) fn hidden_obstacle(&self, uid: &str) -> bool {
        // Keep both receipts valid. Clearing either in an old save frees the cell.
        super::home::STACKED.iter().any(|pair| {
            (uid == pair.hidden && self.entities.contains_key(pair.visible))
                || (uid == pair.visible
                    && self
                        .entities
                        .get(pair.hidden)
                        .is_some_and(|v| v["isDeleted"] == true))
        })
    }

    pub fn pending_obstacle_clears(&self) -> Result<BTreeMap<String, i64>, String> {
        match self
            .systems
            .as_ref()
            .and_then(|s| s.preferences.get(PENDING))
        {
            None => Ok(BTreeMap::new()),
            Some(v) => {
                serde_json::from_value(v.clone()).map_err(|_| "Invalid pending clearings".into())
            }
        }
    }
    fn save_pending_clears(&mut self, items: &BTreeMap<String, i64>) -> Result<(), String> {
        let p = &mut self
            .systems
            .as_mut()
            .ok_or("Missing preferences")?
            .preferences;
        if items.is_empty() {
            p.remove(PENDING);
        } else {
            p.insert(
                PENDING.into(),
                serde_json::to_value(items).map_err(|e| e.to_string())?,
            );
        }
        Ok(())
    }
    pub fn can_clear_obstacle(&self, scene: &Scene, uid: &str) -> Result<(), String> {
        let v = self
            .entities
            .get(uid)
            .ok_or(msg!(obstacles.obstacle_not_found; self.language_id()))?;
        if self.mission.is_some() && !self.mission_paused()
            || v["isDeleted"] == true
            || self.hidden_obstacle(uid)
            || v["isInBattle"] == true
            || !scene
                .obstacles
                .as_ref()
                .is_some_and(|c| c.types.contains_key(&(number(v, "type") as u32)))
        {
            return Err(
                msg!(obstacles.this_obstacle_cannot_be_cleared_now; self.language_id()).into(),
            );
        }
        if !crate::expansions::owns_point(
            self,
            (number(v, "x") - 16) as i32,
            (number(v, "y") - 16) as i32,
        ) {
            return Err(msg!(obstacles.buy_this_plot_first; self.language_id()).into());
        }
        Ok(())
    }
    pub fn clear_obstacle(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
    ) -> Result<(Self, String), String> {
        self.clear_obstacle_checked(scene, uid, wall, false)
    }
    pub(crate) fn clear_obstacle_checked(
        &self,
        scene: &Scene,
        uid: &str,
        wall: i64,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        self.can_clear_obstacle(scene, uid)?;
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        if now.saturating_add(OBSTACLE_CLEAR_SECONDS) > i64::from(i32::MAX) {
            return Err(msg!(production.timer_outside_supported_range; self.language_id()).into());
        }
        let mut next = self.clone();
        let id = number(&next.entities[uid], "type") as u32;
        next.entities.get_mut(uid).unwrap()["isDeleted"] = true.into();
        if next.selected.as_deref() == Some(uid) {
            next.selected = None;
        }
        let mut pending = next.pending_obstacle_clears()?;
        if pending.len() >= 1024 {
            return Err(msg!(obstacles.simultaneous_limit; self.language_id()).into());
        }
        pending.insert(uid.into(), now);
        next.save_pending_clears(&pending)?;
        let level = next.resources["level"];
        let systems = next.systems.as_mut().ok_or("Missing quest state")?;
        systems.achievement("remove_obstacles", 1, false);
        if let Some(c) = &scene.progression {
            systems.event(c, level, 30, 99999)?;
        }
        next.building_receipt(
            now,
            uid,
            id,
            EventKind::ObstacleClear,
            BTreeMap::new(),
            vec![],
        )?;
        next.validate_transition(scene, authoritative)?;
        Ok((
            next,
            msg!(obstacles.clearing_started; self.language_id()).into(),
        ))
    }
    fn clearing_order(&self, uid: &str, started: i64) -> Result<Clearing<'_>, String> {
        let start = self
            .actions
            .for_uid_kind(uid, "obstacle_clear")
            .next_back()
            .filter(|a| a.at == started)
            .ok_or("Missing clearing start")?;
        let rules = progression::resolve(start)?;
        let saved = self
            .systems
            .as_ref()
            .and_then(|s| s.preferences.get(&timer_key(uid)));
        let seconds = if start.rules.is_none() {
            recorded_seconds(saved)?
        } else if saved.is_none() {
            rules.obstacle_clear_seconds
        } else {
            return Err("Unexpected duration override for archived obstacle".into());
        };
        Ok(Clearing {
            start,
            deadline: started
                .checked_add(seconds)
                .ok_or("Obstacle timer overflow")?,
            rewards: rules
                .obstacles
                .get(&start.recipe)
                .ok_or("Missing archived obstacle")?,
        })
    }

    fn next_clearing(&self, scene: &Scene) -> Result<Option<i64>, String> {
        if scene.obstacles.is_none() {
            return Ok(None);
        }
        let mut next = None;
        for (uid, at) in self.pending_obstacle_clears()? {
            let deadline = self.clearing_order(&uid, at)?.deadline;
            next = Some(next.map_or(deadline, |t: i64| t.min(deadline)));
        }
        Ok(next)
    }

    pub(crate) fn obstacle_deadline_ms(&self, scene: &Scene) -> Result<Option<i64>, String> {
        self.next_clearing(scene)?
            .map(|t| {
                t.checked_mul(1000)
                    .ok_or_else(|| "Obstacle timer overflow".into())
            })
            .transpose()
    }

    pub fn obstacles_due(&self, scene: &Scene, wall: i64) -> Result<bool, String> {
        let Some(deadline) = self.next_clearing(scene)? else {
            return Ok(false);
        };
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        Ok(now >= deadline)
    }
    pub fn settle_obstacles(
        &self,
        scene: &Scene,
        wall: i64,
        entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<Self>, String> {
        self.settle_obstacles_checked(scene, wall, false, entropy)
    }
    pub(crate) fn settle_obstacles_checked(
        &self,
        scene: &Scene,
        wall: i64,
        authoritative: bool,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<Option<Self>, String> {
        if !self.obstacles_due(scene, wall)? {
            return Ok(None);
        }
        let now = self.clock(scene.economy.as_ref().ok_or("Missing clock")?, wall)?;
        if now < self.last_action_time {
            return Err(msg!(bank.the_clock_has_been_set_back, ru).into());
        }
        let mut next = self.clone();
        let mut pending = self.pending_obstacle_clears()?;
        let mut due = Vec::new();
        for (uid, &at) in &pending {
            let order = self.clearing_order(uid, at)?;
            if now >= order.deadline {
                due.push(order);
            }
        }
        for order in due {
            let uid = &order.start.uid;
            let id = order.start.recipe;
            let mut gains = BTreeMap::new();
            let mut words = vec![];
            // Block0x86768 rolls XP first, then coins;100% still consumes a word.
            for bonus in order.rewards {
                if bonus.probability > 0 {
                    let word = entropy()?;
                    words.push(word);
                    if ((word % 100) as i64) < bonus.probability {
                        next.award(
                            &Award {
                                kind: bonus.kind.clone(),
                                count: bonus.count.to_string(),
                                item_id: 0,
                            },
                            scene,
                            now,
                            &mut gains,
                        )?;
                    }
                }
            }
            next.update_level(scene, now, &mut gains)?;
            pending.remove(uid);
            next.save_pending_clears(&pending)?;
            next.building_receipt(now, uid, id, EventKind::ObstacleBonus, gains, words)?;
            next.actions
                .last_mut()
                .unwrap()
                .rules
                .clone_from(&order.start.rules);
        }
        next.validate_transition(scene, authoritative)?;
        Ok(Some(next))
    }
    pub fn validate_obstacles(&self, scene: &Scene) -> Result<(), String> {
        if scene.obstacles.is_none() {
            return Ok(());
        }
        let pending = self.pending_obstacle_clears()?;
        if pending.len() > 1024 {
            return Err("Too many pending clearings".into());
        }
        let mut expected = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for seed in scene.entities.iter().filter(|e| e.kind == "obstacles") {
            let mut original = seed.archived.clone();
            let starts: Vec<_> = self
                .actions
                .for_uid(&(seed.uid))
                .filter(|a| a.uid == seed.uid && a.kind == "obstacle_clear")
                .collect();
            let bonuses: Vec<_> = self
                .actions
                .for_uid(&(seed.uid))
                .filter(|a| a.uid == seed.uid && a.kind == "obstacle_bonus")
                .collect();
            if !starts.is_empty() {
                if starts.len() != 1 || bonuses.len() > 1 || original["isDeleted"] == true {
                    return Err("Repeated obstacle clearing".into());
                }
                let a = starts[0];
                if a.recipe != seed.type_id
                    || !a.gains.is_empty()
                    || !a.entropy.is_empty()
                    || a.source.is_some()
                    || a.shop.is_some()
                    || !a.quest_events_pending.is_empty()
                {
                    return Err("Invalid clearing receipt".into());
                }
                original["isDeleted"] = true.into();
                seen.insert(seed.uid.clone());
                let order = self.clearing_order(&seed.uid, a.at)?;
                if let Some(b) = bonuses.first() {
                    if b.recipe != seed.type_id
                        || b.rules != a.rules
                        || b.at < order.deadline
                        || b.sequence <= a.sequence
                        || b.entropy.len()
                            != order.rewards.iter().filter(|b| b.probability > 0).count()
                    {
                        return Err("Invalid clearing reward order".into());
                    }
                    let mut words = b.entropy.iter();
                    let mut coin = 0;
                    let mut xp = 0;
                    for rule in order.rewards {
                        if rule.probability > 0
                            && ((**words.next().as_ref().unwrap() % 100) as i64) < rule.probability
                        {
                            if rule.kind == "playMoney" {
                                coin += rule.count;
                            } else {
                                xp += rule.count;
                            }
                        }
                    }
                    if b.gains.get("playMoney").copied().unwrap_or(0) != coin
                        || ![0, xp].contains(&b.gains.get("exp").copied().unwrap_or(0))
                        || b.source.is_some()
                        || b.shop.is_some()
                        || !b.quest_events_pending.is_empty()
                        || b.gains
                            .keys()
                            .any(|k| !["exp", "playMoney", "realMoney"].contains(&k.as_str()))
                    {
                        return Err("Invalid obstacle random reward".into());
                    }
                } else {
                    expected.insert(seed.uid.clone(), a.at);
                }
            } else if !bonuses.is_empty() {
                return Err("Reward without obstacle clearing".into());
            }
            if self.entities[&seed.uid] != original {
                return Err("Obstacle archive differs from source and clearing receipt".into());
            }
        }
        if pending != expected
            || self
                .actions
                .iter()
                .any(|a| a.kind.starts_with("obstacle_") && !seen.contains(&a.uid))
        {
            return Err("Invalid saved clearing queue".into());
        }
        Ok(())
    }
}

/// SPAnimation starts at its creation time, independently of the wall-clock
/// second used by the completion callback. Keep that phase ephemeral.
#[derive(Default)]
pub struct Playback {
    starts: std::cell::RefCell<BTreeMap<String, (i64, f64)>>,
}
impl Playback {
    pub fn elapsed(&self, uid: &str, at: i64, now: i64, seconds: f64) -> f64 {
        let mut starts = self.starts.borrow_mut();
        let entry = starts
            .entry(uid.into())
            .or_insert((at, seconds - (now - at).max(0) as f64));
        if entry.0 != at {
            *entry = (at, seconds);
        }
        (seconds - entry.1).max(0.)
    }
}
/// Display-only detached source sprite and tractor; they never occupy/pick cells.
pub fn effects(
    view: &mut crate::interface::View,
    scene: &Scene,
    state: &State,
    camera: &crate::Camera,
    now: i64,
    seconds: f64,
    playback: Option<&Playback>,
) {
    let Some(c) = &scene.obstacles else {
        return;
    };
    let Some(template) = scene
        .interface
        .as_ref()
        .and_then(|c| c.symbols.get("main"))
        .and_then(|s| s.nodes.iter().find(|n| n.kind == "image"))
    else {
        return;
    };
    if state.mission.is_some() && !state.mission_paused() {
        return;
    }
    let Ok(pending) = state.pending_obstacle_clears() else {
        return;
    };
    if let Some(playback) = playback {
        playback
            .starts
            .borrow_mut()
            .retain(|uid, _| pending.contains_key(uid));
    }
    for (uid, at) in pending {
        let Ok(order) = state.clearing_order(&uid, at) else {
            continue;
        };
        if now < at || now >= order.deadline {
            continue;
        }
        let Some(entity) = state.entities.get(&uid) else {
            continue;
        };
        let id = number(entity, "type") as u32;
        let tracks = scene
            .entities
            .iter()
            .find(|e| e.uid == uid)
            .map(|e| e.tracks.as_slice())
            .or_else(|| {
                scene
                    .world
                    .as_ref()?
                    .catalog
                    .get(&id)?
                    .variants
                    .get(&(number(entity, "direction") as u32))
                    .map(Vec::as_slice)
            });
        let Some(tracks) = tracks else { continue };
        let anchor = camera.screen(scene.projection.project(
            (number(entity, "x") - 16) as f64,
            (number(entity, "y") - 16) as f64,
        ));
        let elapsed = playback.map_or((now - at) as f64, |p| p.elapsed(&uid, at, now, seconds));
        for (name, tracks) in [
            ("clearing_tractor", std::slice::from_ref(&c.tractor)),
            ("clearing_obstacle", tracks),
        ] {
            for t in tracks {
                for p in t.frame(elapsed) {
                    let mut n = template.clone();
                    n.id = format!("{name}:{uid}");
                    n.parents.clear();
                    n.group.clear();
                    n.kind = "image".into();
                    n.texture = t.texture.clone();
                    n.text.clear();
                    // Retained UI images support full textures; the tractor uses a
                    // trimmed atlas, supplied as a cropped symbolic draw below.
                    n.rect = [
                        anchor[0] + p.rect[0] * camera.zoom,
                        anchor[1] + p.rect[1] * camera.zoom,
                        p.rect[2] * camera.zoom,
                        p.rect[3] * camera.zoom,
                    ];
                    n.source = Some(p.src);
                    view.draws.push(crate::interface::Draw {
                        node: n,
                        clip: None,
                        progress: 1.,
                        opacity: 255,
                        grayscale: false,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod visual_review94_checks {
    #[test]
    fn stacked_obstacles_require_only_one_clear_without_changing_archive_identity() {
        use crate::{
            Scene,
            production::State,
            world::{SE, expansion_position},
        };
        let mut scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let plots = scene
            .progression
            .as_mut()
            .unwrap()
            .seed_preferences
            .get_mut("expansionsMap")
            .unwrap();
        for plot in [[6, 3], [7, 4]] {
            let id = (1..1000)
                .find(|&id| expansion_position(id).unwrap() == plot)
                .unwrap();
            plots[id.to_string()] = 1.into();
        }
        let state = State::seed(&scene, "stacked".into()).unwrap();
        let world = state.world_entities(&scene).unwrap();
        let mut cells = std::collections::BTreeSet::new();
        assert!(
            world
                .iter()
                .filter(|e| e.kind == "obstacles")
                .all(|e| cells.insert([e.x as i32, e.y as i32]))
        );
        for pair in crate::base::home::STACKED {
            let (first, second) = (pair.visible, pair.hidden);
            let obstacle = world.iter().find(|e| e.uid == first).unwrap();
            let (x, y) = (obstacle.x as i32, obstacle.y as i32);
            assert!(state.can_clear_obstacle(&scene, second).is_err());
            assert!(state.placement_type(&scene, 2001, "", x, y, SE).is_err());
            let (cleared, _) = state.clear_obstacle(&scene, first, 1_800_000_000).unwrap();
            cleared.validate(&scene).unwrap();
            assert_eq!(cleared.entities[second], state.entities[second]);
            assert!(cleared.placement_type(&scene, 2001, "", x, y, SE).is_ok());
            assert!(
                cleared
                    .world_entities_for_defence(&scene)
                    .unwrap()
                    .iter()
                    .all(|e| e.uid != first && e.uid != second)
            );
            let mut older = state.clone();
            older.entities.get_mut(second).unwrap()["isDeleted"] = true.into();
            assert!(older.hidden_obstacle(first));
        }
    }

    #[test]
    fn original_clearing_timer_survives_reload_and_unknown_terms_are_rejected() {
        let scene = crate::Scene::load(
            &std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"),
        )
        .unwrap();
        let seed = crate::production::State::seed(&scene, "timer".into()).unwrap();
        let uid = seed
            .entities
            .keys()
            .find(|uid| seed.can_clear_obstacle(&scene, uid).is_ok())
            .unwrap();
        let wall = 1_800_000_000;
        let mut clearing = seed.clear_obstacle(&scene, uid, wall).unwrap().0;
        clearing.actions.last_mut().unwrap().rules = None;
        let key = super::timer_key(uid);
        clearing.systems.as_mut().unwrap().preferences.remove(&key);
        let mut reloaded: crate::production::State =
            serde_json::from_slice(&serde_json::to_vec(&clearing).unwrap()).unwrap();
        let start = reloaded.pending_obstacle_clears().unwrap()[uid];
        assert_eq!(
            reloaded.obstacle_deadline_ms(&scene).unwrap(),
            Some((start + 5) * 1000)
        );
        assert!(!reloaded.obstacles_due(&scene, wall + 4).unwrap());
        assert!(reloaded.obstacles_due(&scene, wall + 5).unwrap());
        let settled = reloaded
            .settle_obstacles(&scene, wall + 5, || Ok(42))
            .unwrap()
            .unwrap();
        settled.validate_obstacles(&scene).unwrap();
        reloaded.systems.as_mut().unwrap().set(key, -1);
        assert!(reloaded.obstacles_due(&scene, wall + 5).is_err());
        assert!(reloaded.validate_obstacles(&scene).is_err());
    }

    #[test]
    fn tractor_keeps_the_original_drops_across_reload_and_rebalance() {
        use crate::{Scene, production::State};
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let seed = State::seed(&scene, "obstacle-history".into()).unwrap();
        let uid = seed
            .entities
            .keys()
            .find(|uid| seed.can_clear_obstacle(&scene, uid).is_ok())
            .unwrap();
        let wall = 1_800_000_000;
        let (active, _) = seed.clear_obstacle(&scene, uid, wall).unwrap();
        let start = active.actions.last().unwrap();
        let current = start.rules.clone().unwrap();
        let mut changed = scene.clone();
        let rewards = changed
            .obstacles
            .as_mut()
            .unwrap()
            .types
            .get_mut(&start.recipe)
            .unwrap();
        rewards[0].count = 7;
        rewards[1].probability = 0;
        for legacy in [false, true] {
            let mut pending = active.clone();
            if legacy {
                pending.actions.last_mut().unwrap().rules = None;
            }
            let mut pending: State =
                serde_json::from_slice(&serde_json::to_vec(&pending).unwrap()).unwrap();
            pending.fold_profile(&changed, 0).unwrap();
            let duration = if legacy {
                5
            } else {
                super::OBSTACLE_CLEAR_SECONDS
            };
            assert!(
                !pending
                    .obstacles_due(&changed, wall + duration - 1)
                    .unwrap()
            );
            let mut unknown = pending.clone();
            unknown.actions.last_mut().unwrap().rules = Some("unknown".into());
            assert!(unknown.obstacles_due(&changed, wall + duration).is_err());
            let done = pending
                .settle_obstacles(&changed, wall + duration, || Ok(42))
                .unwrap()
                .unwrap();
            let reward = done.actions.last().unwrap();
            assert_eq!(reward.rules, pending.actions.last().unwrap().rules);
            assert_eq!(reward.entropy, [42, 42]);
            assert_eq!(reward.gains["exp"], 1);
            assert_eq!(reward.gains["playMoney"], 10);
            done.validate(&changed).unwrap();
            assert!(
                done.settle_obstacles(&changed, wall + duration, || panic!("duplicate bonus"))
                    .unwrap()
                    .is_none()
            );
            let mut forged = done.clone();
            forged
                .actions
                .last_mut()
                .unwrap()
                .gains
                .insert("playMoney".into(), 99);
            assert!(forged.validate_obstacles(&changed).is_err());
            let mut mismatch = done;
            mismatch.actions.last_mut().unwrap().rules = legacy.then(|| current.clone());
            assert!(mismatch.validate_obstacles(&changed).is_err());
        }
    }

    #[test]
    fn tractor_clock_starts_at_creation_phase_and_does_not_follow_wall_fraction() {
        let p = super::Playback::default();
        assert_eq!(p.elapsed("tree", 100, 100, 17.72), 0.);
        assert!((p.elapsed("tree", 100, 100, 17.82) - 0.1).abs() < 1e-9);
        assert!((p.elapsed("tree", 100, 101, 18.82) - 1.1).abs() < 1e-9);
        assert_eq!(p.elapsed("tree", 105, 105, 22.9), 0.);
    }
}
