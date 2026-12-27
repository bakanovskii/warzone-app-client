//! ProductionItems.spawnProductItemsFromServerResponse and SpawnedItem (OK).
//! Only the confirmed receipt is split. Neither prices nor recipe output
//! amounts can tell us what actually fit into storage.
use super::{Effect, Playback, gather_sound, hud_target, position, random};
use crate::{Camera, Scene, hud, interface::View, production::State};

pub(super) const FLIGHT: f64 = 0.5;
pub(super) const POPUP: f64 = 2.;
const AUTO_PICKUP: f64 = 6.;
// Flash authored pixels to the client’s half-size UI coordinates.
const POINT: f64 = 0.5;

#[derive(Clone, Copy)]
pub(super) struct Drop {
    velocity: [f64; 2],
    // Screen-space takeoff position, so a pan mid-flight cannot move the HUD target.
    start: Option<[f64; 2]>,
    pub(super) held: bool,
}

fn split(count: i64, mut next: impl FnMut() -> f64, mut emit: impl FnMut(i64)) {
    let mut left = count;
    let rolls = (1. + next()).powi(4).floor() as i64;
    for i in (1..=rolls).rev() {
        if left <= 0 {
            break;
        }
        // MathUtil.randRange truncates the random term before the AS int cast.
        let step = (next() * (3. * count as f64 / i as f64 + 1.)).floor() as i64;
        let part = (count / i).saturating_add(step).clamp(1, left);
        emit(part);
        left -= part;
    }
}

fn uniform() -> f64 {
    f64::from(random()) / (f64::from(u32::MAX) + 1.)
}

impl Playback {
    pub(super) fn spawn_production(
        &mut self,
        scene: &Scene,
        state: &State,
        a: &crate::production::Action,
        seconds: f64,
        held: bool,
    ) {
        let Some(config) = &scene.interface else {
            return;
        };
        let mut rows = Vec::new();
        // Keep the product first. A bonus (XP or item) shares the same timer
        // and horizontal spacing, irrespective of the map's lexical key order.
        for (key, id) in [("playMoney", 1), ("fuel", 4), ("iron", 5), ("exp", 2)] {
            if let Some(&amount) = a.gains.get(key)
                && amount > 0
                && config
                    .symbols
                    .contains_key(&format!("falling_resource_{id}"))
            {
                rows.push((id, amount));
            }
        }
        for (key, &amount) in &a.gains {
            if amount > 0
                && let Some(id) = key
                    .strip_prefix("item:")
                    .and_then(|k| k.parse::<u32>().ok())
                && id >= 100
                && config.symbols.contains_key(&format!("falling_item_{id}"))
            {
                rows.push((id, amount));
            }
        }
        if rows.is_empty() {
            return;
        }
        let origin = position(state, &a.uid);
        let mut di = -uniform();
        let delta = 1. / (rows.len() * 3) as f64;
        let mut instance = 0;
        for (id, amount) in rows {
            split(amount, uniform, |count| {
                let velocity = [
                    (di + uniform() * 0.2) * 200.,
                    -500. - (10. * (di + uniform() * 0.5)).powi(2),
                ];
                self.effects.push(Effect {
                    production: Some(Drop {
                        velocity,
                        held,
                        start: None,
                    }),
                    mission: None,
                    lifetime: AUTO_PICKUP,
                    instance,
                    drop_sound_pending: true,
                    position: origin,
                    recipe: id,
                    sequence: a.sequence,
                    count,
                    cosmetic: true,
                    from_hit: false,
                    offset: [0.; 2],
                    at: seconds + instance as f64 * 0.5,
                    fly: None,
                    path: None,
                });
                di += delta;
                instance += 1;
            });
        }
    }

    pub(super) fn release_production(&mut self, id: Option<u32>) {
        for e in &mut self.effects {
            if id.is_none_or(|id| id == e.recipe)
                && let Some(drop) = &mut e.production
            {
                drop.held = false;
            }
        }
    }

    /// Opening a panel collects already launched pieces. A panel that stays
    /// open also collects each subsequent piece, but never before its launch.
    pub fn collect_production(&mut self, seconds: f64) {
        for e in &mut self.effects {
            if e.production.is_some() && e.fly.is_none() && seconds >= e.at {
                e.fly = Some(seconds);
                self.sounds.push(gather_sound(e.recipe));
            }
        }
    }
}

fn target(scene: &Scene, camera: &Camera, id: u32) -> [f64; 2] {
    if id >= 100
        && let Some(main) = scene.interface.as_ref().and_then(|c| c.symbols.get("main"))
        && let Some([x, y, w, h]) = main.buttons.get("inventory_btn")
    {
        let scale = hud::scale(camera);
        return [
            camera.width as f64 / scale - main.size[0] - 5. + x + w / 2.,
            camera.height as f64 / scale - 45. + y + h / 2.,
        ];
    }
    hud_target(id, camera)
}

fn flight(start: [f64; 2], target: [f64; 2], age: f64) -> [f64; 2] {
    let p = (age / FLIGHT).clamp(0., 1.);
    [
        start[0] + (target[0] - start[0]) * p * (2. - p),
        start[1] + (target[1] - start[1]) * p * p,
    ]
}

impl Effect {
    pub(super) fn drop_point(
        &self,
        drop: Drop,
        scene: &Scene,
        camera: &Camera,
        seconds: f64,
    ) -> [f64; 2] {
        let [x, y] = camera.screen(scene.projection.project(self.position[0], self.position[1]));
        let scale = hud::scale(camera);
        let t = (seconds - self.at).clamp(0., 0.6);
        [
            x / scale + POINT * drop.velocity[0] * t,
            y / scale + POINT * (drop.velocity[1] + 850. * t) * t,
        ]
    }

    pub(super) fn capture_production_start(&mut self, scene: &Scene, camera: &Camera) {
        if let (Some(mut drop), Some(fly)) = (self.production, self.fly)
            && drop.start.is_none()
        {
            drop.start = Some(self.drop_point(drop, scene, camera, fly));
            self.production = Some(drop);
        }
    }

    pub(super) fn draw_production(
        &self,
        drop: Drop,
        view: &mut View,
        scene: &Scene,
        camera: &Camera,
        seconds: f64,
    ) {
        let Some(config) = &scene.interface else {
            return;
        };
        let id = self.recipe;
        let scale = hud::scale(camera);
        let start = drop
            .start
            .unwrap_or_else(|| self.drop_point(drop, scene, camera, self.fly.unwrap_or(seconds)));
        let elapsed = self.fly.map(|at| seconds - at);
        if elapsed.is_none_or(|t| t < FLIGHT) {
            let [x, y] = elapsed.map_or(start, |t| flight(start, target(scene, camera, id), t));
            let kind = if id < 100 { "resource" } else { "item" };
            if let Some(icon) = config.symbols.get(&format!("falling_{kind}_{id}")) {
                let k = if id < 100 {
                    1.
                } else {
                    40. / icon.size[0].max(1.)
                };
                let begin = view.draws.len();
                view.add(icon, [x / k, y / k], scale * k, |_| true, |_| None, None);
                for d in &mut view.draws[begin..] {
                    d.node.id = format!("bonus:{id}:{}", d.node.id);
                }
            }
        }
        let Some(t) = elapsed else {
            return;
        };
        let Some(text) = config.symbols.get("falling_count") else {
            return;
        };
        let p = (t / POPUP).clamp(0., 1.);
        let remaining = (1. - p).powi(2);
        let item = if id >= 100 {
            scene.item_name(id, "")
        } else {
            ""
        };
        let label = if item.is_empty() {
            format!("+{}", self.count)
        } else if self.count == 1 {
            item.to_owned()
        } else {
            format!("+{} {item}", self.count)
        };
        let begin = view.draws.len();
        view.add(
            text,
            [start[0], start[1] - 15. - POINT * 75. * (1. - remaining)],
            scale,
            |_| true,
            |n| (n.id == "count_text").then(|| label.clone()),
            None,
        );
        // ResourceTypes.RESOURCE_COLORS / RESOURCE_GLOW_COLORS by semantic type.
        let (color, glow) = match id {
            1 => (0xffd200, 0x452100),
            2 => (0xc2ff24, 0x242f00),
            _ => (0xcccccc, 0),
        };
        for d in &mut view.draws[begin..] {
            d.node.id = format!("bonus:{id}:count");
            d.node.parents.push("source_falling_count".into());
            if !item.is_empty() {
                d.node.rect[0] -= 50. * scale;
                d.node.rect[2] += 100. * scale;
            }
            d.node.color = color;
            d.node.shadow = None;
            if let Some(effect) = &mut d.node.glow {
                effect.color = glow;
                effect.strength = 20.;
            }
            d.opacity = (remaining * 255.) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_drops_match_ok_rounding_and_conserve_amounts() {
        let mut sample = [0.5, 0.2, 0.2, 0.].into_iter();
        let mut parts = Vec::new();
        split(25, || sample.next().unwrap(), |n| parts.push(n));
        assert_eq!(parts, [8, 9, 8]);
        for amount in [0, 1, 2, 3, 10, 25, 125, i32::MAX as i64] {
            for roll in 0..100 {
                for step in [0., 0.25, 0.5, 0.9999999] {
                    let mut values =
                        std::iter::once(roll as f64 / 100.).chain(std::iter::repeat(step));
                    let mut result = Vec::new();
                    split(amount, || values.next().unwrap(), |n| result.push(n));
                    assert_eq!(result.iter().sum::<i64>(), amount);
                    assert!(result.len() <= 15 && result.iter().all(|n| *n > 0));
                }
            }
        }
        assert_eq!(flight([0., 0.], [100., 100.], 0.25), [75., 25.]);
        assert_eq!(flight([0., 0.], [100., 100.], 0.5), [100., 100.]);
    }

    #[test]
    fn level_up_shows_the_new_xp_immediately_even_with_drops_in_flight() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "level-up".into()).unwrap();
        state
            .resources
            .extend([("exp".into(), 22), ("level".into(), 1)]);
        let uid = state.entities.keys().next().unwrap().clone();
        let recipe = scene.economy.as_ref().unwrap().buildings[&1007].recipes[0];
        let collect = |state: &mut State| {
            state.revision += 1;
            *state.resources.get_mut("exp").unwrap() += 1;
            let mut gains = [("exp".into(), 1)].into();
            state
                .update_level(&scene, 1_800_000_000, &mut gains)
                .unwrap();
            state.actions.push(crate::production::Action {
                rules: None,
                shop: None,
                source: None,
                sequence: state.revision,
                at: 0,
                at_ms: None,
                uid: uid.clone(),
                recipe,
                kind: crate::production::EventKind::Collect.into(),
                gains,
                entropy: vec![],
                quest_events_pending: vec![],
            });
        };
        let mut playback = Playback::default();
        playback.initialize(state.revision);
        collect(&mut state);
        playback.update(&scene, &state, 0.);
        assert_eq!(playback.hud_values(&scene, &state, 0).texts["exp"], "22");
        collect(&mut state);
        collect(&mut state);
        playback.update(&scene, &state, 0.1);
        assert_eq!(state.resources["level"], 2);
        assert_eq!(playback.hud_values(&scene, &state, 0).texts["exp"], "25");
        assert_eq!(playback.effects.iter().filter(|e| e.recipe == 2).count(), 3);
    }

    #[test]
    fn production_drops_only_hold_confirmed_delivery_until_arrival() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "partial-drop".into()).unwrap();
        let mut playback = Playback::default();
        playback.initialize(state.revision);
        let uid = state.entities.keys().next().unwrap().clone();
        let recipe = scene.economy.as_ref().unwrap().buildings[&1007].recipes[0];
        // The well produced a full shift, only 3 units fitted into storage.
        state.revision += 1;
        state.resources.insert("fuel".into(), 135);
        state.actions.push(crate::production::Action {
            rules: None,
            shop: None,
            source: None,
            sequence: state.revision,
            at: 0,
            at_ms: None,
            uid,
            recipe,
            kind: crate::production::EventKind::Collect.into(),
            gains: [("fuel".into(), 3), ("exp".into(), 1), ("iron".into(), 0)].into(),
            entropy: vec![],
            quest_events_pending: vec![],
        });
        let saved = state.resources.clone();
        playback.update(&scene, &state, 0.);
        let fuel = |p: &Playback| {
            p.hud_values(&scene, &state, 0).texts["fuel"]
                .parse::<i64>()
                .unwrap()
        };
        assert_eq!(fuel(&playback), 132);
        assert_eq!(
            playback
                .effects
                .iter()
                .filter(|e| e.recipe == 4)
                .map(|e| e.count)
                .sum::<i64>(),
            3
        );
        assert_eq!(playback.effects.last().unwrap().recipe, 2);
        for (i, e) in playback.effects.iter().enumerate() {
            assert_eq!(e.at, i as f64 * 0.5);
            assert!(e.count > 0);
        }
        let first = playback.effects[0].count;
        playback.collect_production(0.);
        assert_eq!(
            playback.effects.iter().filter(|e| e.fly.is_some()).count(),
            1
        );
        playback.update(&scene, &state, 0.499);
        assert_eq!(fuel(&playback), 132);
        playback.update(&scene, &state, 0.5);
        assert_eq!(fuel(&playback), 132 + first);
        playback.update(&scene, &state, 6.49);
        assert_eq!(playback.effects[0].fly, None);
        playback.update(&scene, &state, 6.5);
        assert_eq!(playback.effects[0].fly, Some(6.5));
        playback.update(&scene, &state, 12.);
        assert!(playback.effects.is_empty());
        assert_eq!(fuel(&playback), 135);
        assert_eq!(state.resources, saved);
        playback.initialize(state.revision);
        playback.update(&scene, &state, 13.);
        assert!(playback.effects.is_empty());
    }
}
