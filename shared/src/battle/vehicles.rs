//! Vehicle abilities share the battle queue, collision map and saved turn.
use super::*;

pub const TANK: u32 = 2011;
use crate::tuning::{HYENA_MANEUVER_TILES, TANK_PIERCE_DIVISOR};

#[derive(Clone, Copy)]
pub(super) struct PiercingShot {
    pub target: usize,
    pub damage: i32,
    pub exit: [i32; 2],
}

#[derive(Default)]
pub(super) struct ShotPreview {
    pub facings: BTreeMap<String, String>,
    pub losses: Vec<(usize, i32)>,
}

impl CellBounds {
    // Clip the segment to the footprint at half-cell boundaries. Use a
    // common denominator for both axes so tangencies agree on native and web.
    fn crosses_building(self, from: [i32; 2], delta: [i32; 2]) -> bool {
        let [dx, dy] = delta.map(i32::abs);
        let scale = 2 * dx.max(1) * dy.max(1);
        let (mut enter, mut exit) = (0, scale);
        for axis in 0..2 {
            let d = delta[axis];
            let lo = self.low[axis] - from[axis];
            let hi = self.high[axis] - from[axis];
            if d == 0 {
                if lo > 0 || hi < 0 {
                    return false;
                }
                continue;
            }
            let step = scale / (2 * d);
            let a = (2 * lo - 1) * step;
            let b = (2 * hi + 1) * step;
            enter = enter.max(a.min(b));
            exit = exit.min(a.max(b));
        }
        // Cross at least one full tile along the major axis and hit the
        // next tile immediately. Don't skim a corner or skip empty cells.
        (exit - enter) * dx.max(dy) >= scale && (scale - exit) * dx.max(dy) <= scale
    }

    fn adjusted_exit(
        self,
        from: [i32; 2],
        candidates: impl Iterator<Item = (usize, CellBounds)>,
    ) -> Option<(usize, [i32; 2])> {
        let [cx, cy] = [0, 1].map(|i| self.low[i] + self.high[i] - 2 * from[i]);
        let mut best = None;
        for (index, bounds) in candidates {
            // Only the part of the second footprint touching the first
            // one matters. This also handles long, rotated buildings.
            let [xs, ys] = [0, 1]
                .map(|i| bounds.low[i].max(self.low[i] - 1)..=bounds.high[i].min(self.high[i] + 1));
            if xs.is_empty() || ys.is_empty() {
                continue;
            }
            for x in xs {
                for y in ys.clone() {
                    let p = [x, y];
                    if !inside(x, y) || self.distance_from(p) != 1 {
                        continue;
                    }
                    let (dx, dy) = (x - from[0], y - from[1]);
                    let dot = i64::from(cx * dx + cy * dy);
                    let cross = i64::from(cx * dy - cy * dx).abs();
                    // tan(22.5 degrees) = sqrt(2) - 1. Keep the centre
                    // direction within half of an eight-way facing step.
                    if dot <= 0
                        || (dot + cross).pow(2) > 2 * dot.pow(2)
                        || !self.crosses_building(from, [dx, dy])
                    {
                        continue;
                    }
                    // Minimum angle, then nearest cell and stable grid order.
                    let dist = dx * dx + dy * dy;
                    if best.is_none_or(|(c, d, r, q, _)| (cross * d, dist, p) < (c * dot, r, q)) {
                        best = Some((cross, dot, dist, p, index));
                    }
                }
            }
        }
        best.map(|(_, _, _, p, i)| (i, p))
    }
}

impl Battle {
    pub fn maneuvering(&self) -> Option<&str> {
        self.maneuver.as_deref().filter(|_| self.result.is_none())
    }

    /// Upper bound on the commands still needed before the garrison replies.
    pub fn maneuvers_remaining(&self) -> usize {
        self.maneuvering()
            .map_or(0, |_| 1 + self.maneuver_queue.len())
    }

    pub(super) fn travel_limit(&self, u: &Unit) -> i32 {
        match self.maneuvering() {
            None => u.speed,
            Some(uid) if uid == u.uid => HYENA_MANEUVER_TILES.min(u.speed),
            Some(_) => 0,
        }
    }

    // Aim through the centre of the entire rotated footprint. Grid coordinates
    // are tile centres. Doubled coordinates keep even-sized buildings exact.
    fn exit_cell(from: [i32; 2], first: &Unit) -> Option<[i32; 2]> {
        let [w, h] = if first.kind == "unit" {
            [1, 1]
        } else {
            first.size()
        };
        if w <= 0 || h <= 0 || w > GRID || h > GRID || first.distance_from(from) == 0 {
            return None;
        }
        let [x, y] = first.cell();
        let cx = 2 * x - (1 - w % 2);
        let cy = 2 * y - (1 - h % 2);
        let (dx, dy) = (cx - 2 * from[0], cy - 2 * from[1]);
        // Advance the ray to the first outside row or column of tile centres.
        // On an exact half-tile tie continue in the direction of the shot.
        let (n, d) = if (w + 1) * dy.abs() <= (h + 1) * dx.abs() {
            (w + 1, dx.abs())
        } else {
            (h + 1, dy.abs())
        };
        if d == 0 {
            return None;
        }
        let project = |center: i32, delta: i32| {
            (center * d + delta * n + d - i32::from(delta < 0)).div_euclid(2 * d)
        };
        let p = [project(cx, dx), project(cy, dy)];
        (inside(p[0], p[1]) && first.distance_from(p) == 1).then_some(p)
    }

    pub(super) fn piercing_shot(&self, a: usize, t: usize) -> Option<PiercingShot> {
        let gun = &self.units[a];
        if !self.vehicle_skills || gun.id != TANK || gun.attack <= 0 {
            return None;
        }
        let first = &self.units[t];
        let from = gun.cell();
        let eligible = |u: &Unit| {
            u.hp > 0
                && !u.damaged
                && u.uid != first.uid
                && if gun.own {
                    u.player_target()
                } else {
                    u.own
                        && !u.passable_decor()
                        && matches!(u.kind.as_str(), "unit" | "building" | "decor")
                }
        };
        let direct = Self::exit_cell(from, first).and_then(|p| {
            self.units
                .iter()
                .position(|u| u.distance_from(p) == 0 && eligible(u))
                .map(|i| (i, p))
        });
        let (target, exit) = direct.or_else(|| {
            if first.kind != "building"
                || first.size() == [1, 1]
                || first.distance_from(from) == 0
                || !inside(from[0], from[1])
                || first.size().iter().any(|n| !(1..=GRID).contains(n))
            {
                return None;
            }
            let candidates = self
                .units
                .iter()
                .enumerate()
                .filter(|(_, u)| eligible(u))
                .map(|(i, u)| (i, u.distance_bounds()));
            first.distance_bounds().adjusted_exit(from, candidates)
        })?;
        Some(PiercingShot {
            target,
            exit,
            damage: reduced_damage(gun.attack, TANK_PIERCE_DIVISOR),
        })
    }

    pub(super) fn penetration(&self, a: usize, t: usize) -> Option<(usize, i32)> {
        self.piercing_shot(a, t).map(|s| (s.target, s.damage))
    }

    pub(super) fn shot_facing(&self, a: usize, t: usize, shot: Option<PiercingShot>) -> String {
        let gun = &self.units[a];
        let aim = shot.map_or_else(|| self.units[t].cell(), |s| s.exit);
        direction(gun.cell(), aim, &gun.direction)
    }

    // Aim and damage are derived from the same ray for every tank.
    pub(super) fn piercing_preview(&self, shooters: &[usize], target: usize) -> ShotPreview {
        let mut hits = BTreeMap::<usize, i32>::new();
        let mut facings = BTreeMap::new();
        for &shooter in shooters {
            let shot = self.piercing_shot(shooter, target);
            facings.insert(
                self.units[shooter].uid.clone(),
                self.shot_facing(shooter, target, shot),
            );
            if let Some(s) = shot {
                let hp = hits.entry(s.target).or_default();
                *hp = hp.saturating_add(s.damage).min(self.units[s.target].hp);
            }
        }
        ShotPreview {
            facings,
            losses: hits.into_iter().collect(),
        }
    }

    fn has_step(&self, map: &[CollisionCell], i: usize) -> bool {
        let [x, y] = self.units[i].cell();
        self.units[i].speed > 0
            && WAVE.iter().any(|(dx, dy)| {
                let p = [x + dx, y + dy];
                p.iter().all(|v| (1..=126).contains(v)) && Self::free(map, p)
            })
    }

    // Only actual shooters qualify, even when the selected vehicle is out
    // of range. All shots in a volley count together, including overkill.
    pub(super) fn maneuver_candidates(
        &self,
        _c: &Config,
        t: usize,
        selected: Option<usize>,
    ) -> VecDeque<String> {
        let mut waiting = VecDeque::new();
        if !self.vehicle_skills
            || self.tutorial.is_some()
            || (!self.maneuver_after_shot && (self.units[t].kind != "unit" || !self.will_die(t)))
        {
            return waiting;
        }
        #[cfg(not(target_os = "emscripten"))]
        // Split PvP searches complete the free steps inside the attacking ply.
        // Scripted rollouts and puzzles still have their original turn limits.
        if _c.lab_manual_defence
            || _c.bounded_puzzle()
            || (_c.lab_split_turns && _c.lab_objective != Some(LabObjective::Pvp))
            || (_c.lab_rollout && !_c.lab_split_turns)
        {
            return waiting;
        }
        // queue_player_volley enqueues at most one shot per unit. Prefer
        // the selected shooter, then keep the original firing order.
        for shot in &self.queue {
            if let Queued::Attack(a, victim) = *shot
                && victim == t
                && self.can_maneuver(a)
            {
                let uid = self.units[a].uid.clone();
                if Some(a) == selected {
                    waiting.push_front(uid);
                } else {
                    waiting.push_back(uid);
                }
            }
        }
        waiting
    }

    fn can_maneuver(&self, i: usize) -> bool {
        let u = &self.units[i];
        u.own && self.alive(i) && crate::balance::hyena(u.id) && u.attack > 0
    }

    // Resolve the volley (including infections), move or skip before
    // checking the next vehicle's paths. The garrison acts only once.
    pub(super) fn resolve_before_reply(&mut self, c: &Config) -> Result<bool, String> {
        self.execute_queue(c, false)?;
        // A lab duel or elimination raid can end on this volley without a
        // PvP star. Let the usual result check run before offering a move.
        #[cfg(not(target_os = "emscripten"))]
        if !self.maneuver_queue.is_empty() && !c.lab_rollout && self.lab_victory_without_star(c) {
            self.maneuver_queue.clear();
        }
        let score = self.pvp_score();
        if !self.maneuver_queue.is_empty()
            && self.result.is_none()
            && !self.story.as_ref().is_some_and(|s| s.message.is_some())
            && !score.is_some_and(|score| score.stars == 3)
        {
            let mut waiting = std::mem::take(&mut self.maneuver_queue);
            waiting.retain(|uid| self.index(uid).is_some_and(|i| self.can_maneuver(i)));
            // Leave boxed-in shooters in the queue. An ally moving first
            // may open their exit. Never force a skip if none can move.
            let map = self.collisions(c);
            if let Some(pos) = waiting
                .iter()
                .position(|uid| self.index(uid).is_some_and(|i| self.has_step(&map, i)))
            {
                // A free step is a saved command boundary. Keep the HQ marker
                // in sync now, leaving star dialogue and settlement to pvp_results.
                if let (Some(arena), Some(score)) = (&mut self.pvp, score) {
                    arena.headquarters_destroyed = score.headquarters;
                }
                self.maneuver = waiting.remove(pos);
                self.maneuver_queue = waiting;
                return Ok(true);
            }
        }
        self.maneuver_queue.clear();
        let mut events = std::mem::take(&mut self.visuals);
        self.enemy_turn(c);
        self.execute_player_turn(c)?;
        events.append(&mut self.visuals);
        self.visuals = events;
        Ok(true)
    }

    pub(super) fn validate_maneuver(&self, c: &Config) -> Result<(), String> {
        if self.maneuver.is_none() && self.maneuver_queue.is_empty() {
            return Ok(());
        }
        let mut seen = BTreeSet::new();
        if !self.vehicle_skills
            || self.phase != "battle"
            || self.result.is_some()
            || self.tutorial.is_some()
            || self.energy < 1
            || self.maneuver_queue.len() >= self.units.len()
            || !self.maneuver.as_ref().is_some_and(|uid| {
                self.index(uid)
                    .is_some_and(|i| self.has_step(&self.collisions(c), i))
            })
            || self.maneuver.iter().chain(&self.maneuver_queue).any(|uid| {
                !seen.insert(uid) || !self.index(uid).is_some_and(|i| self.can_maneuver(i))
            })
        {
            return Err("Invalid pending vehicle maneuver".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn field(gun: u32) -> (Config, Battle) {
        let c:Config = serde_json::from_value(json!({
            "defs":{"2009":{"group":"units","alias":"Hyena","model":"test","width":1,"height":1,"health":9,"attack":5,"distance":4,"speed":3,"ability":0,"heavy":true},
                "2011":{"group":"units","alias":"ST","model":"test","width":1,"height":1,"health":10,"attack":5,"distance":3,"speed":2,"ability":7,"heavy":true},
                "2001":{"group":"units","alias":"Trooper","model":"test","width":1,"height":1,"health":5,"attack":1,"distance":4,"speed":2,"ability":0,"heavy":false}},
            "missions":{"arena":{"mission":"arena","mission_id":1,"title":"Test","entities":[
                {"uid":"ifv","id":gun,"x":10,"y":10,"fraction":"player"},
                {"uid":"near","id":2001,"x":12,"y":10,"fraction":"enemy"},
                {"uid":"far","id":2001,"x":13,"y":10,"fraction":"enemy"}],
                "obstacles":[],"zones":[],"triggers":[],"fractions":[],"locked":[],"fog":[0,0,128,128],"map_data":[]}},
            "sprites":{},"animations":{}
        })).unwrap();
        let mut b = Battle::new(&c, "arena", vec![]).unwrap();
        b.phase = "battle".into();
        b.units[0].own = true;
        b.units[0].enemy = false;
        (c, b)
    }
    #[test]
    fn maneuver_costs_no_second_energy_and_preserves_a_single_reply() {
        for heavy in [true, false] {
            let (c, mut b) = field(2009);
            b.units[1].heavy = heavy;
            b.units[2].mode = 2;
            assert!(b.player_attack_all(&c, 1).unwrap());
            assert_eq!(b.units[0].hp, 9);
            assert_eq!(b.energy, 1);
            assert_eq!(b.maneuvering(), Some("ifv"));
            let mut b: Battle = serde_json::from_value(serde_json::to_value(&b).unwrap()).unwrap();
            b.validate_maneuver(&c).unwrap();
            assert!(!b.player_attack_all(&c, 2).unwrap());
            assert!(!b.player_move(&c, 0, [7, 10]).unwrap());
            assert!(!b.player_move(&c, 2, [12, 10]).unwrap());
            let mut stay = b.clone();
            assert!(stay.skip(&c).unwrap());
            assert_eq!(stay.energy, 1);
            assert_eq!(stay.units[0].hp, 8);
            assert!(stay.maneuvering().is_none());
            assert!(b.player_move(&c, 0, [8, 10]).unwrap());
            assert_eq!(b.units[0].cell(), [8 + OFFSET, 10 + OFFSET]);
            assert_eq!(b.units[0].hp, 9);
            assert_eq!(b.energy, 1);
            assert_eq!(b.maneuvering(), None);
        }
    }

    fn squad() -> (Config, Battle) {
        let (c, mut b) = field(2009);
        b.units[2].mode = 2;
        for (uid, x, y) in [("leader", 10, 11), ("wing", 10, 12), ("reserve", 5, 10)] {
            let mut u = b.units[0].clone();
            u.uid = uid.to_owned();
            u.x = (x + OFFSET) as f64;
            u.y = (y + OFFSET) as f64;
            b.units.push(u);
        }
        (c, b)
    }

    #[test]
    fn maneuver_volley_all_shooters_move_or_skip_before_one_reply() {
        let (c, mut b) = squad();
        // One shot alone is lethal, but all three participated.
        assert!(b.player_attack(&c, 3, 1).unwrap());
        assert_eq!(b.maneuvering(), Some("leader"));
        assert_eq!(b.energy, 1);
        assert_eq!(
            b.visuals
                .iter()
                .filter(|e| matches!(e, VisualEvent::Attack { .. }))
                .count(),
            3
        );
        assert!(!b.player_attack_all(&c, 2).unwrap());
        assert!(!b.player_move(&c, 0, [8, 10]).unwrap());
        assert!(!b.player_move(&c, 3, [7, 11]).unwrap());
        assert!(b.player_move(&c, 3, [8, 11]).unwrap());
        assert_eq!(b.maneuvering(), Some("ifv"));
        assert!(matches!(b.visuals.as_slice(), [VisualEvent::Move { uid, .. }] if uid == "leader"));
        let mut b: Battle = serde_json::from_value(serde_json::to_value(&b).unwrap()).unwrap();
        b.validate_maneuver(&c).unwrap();
        assert_eq!(b.maneuvering(), Some("ifv"));
        assert_eq!(b.units[3].cell(), [8 + OFFSET, 11 + OFFSET]);
        assert!(!b.player_move(&c, 3, [9, 11]).unwrap());
        assert!(b.skip(&c).unwrap());
        assert_eq!(b.maneuvering(), Some("wing"));
        assert!(b.visuals.is_empty());
        assert!(b.units.iter().filter(|u| u.own).all(|u| u.hp == 9));
        assert!(b.player_move(&c, 4, [10, 14]).unwrap());
        assert!(
            matches!(b.visuals.as_slice(), [VisualEvent::Move { uid, .. }, VisualEvent::Attack { uid: foe, .. }] if uid == "wing" && foe == "far")
        );
        assert_eq!(b.maneuvering(), None);
        assert_eq!(b.energy, 1);
    }

    #[test]
    fn maneuver_volley_shared_kill_skips_each_vehicle_once_without_replaying_events() {
        let (c, mut b) = squad();
        b.units[1].hp = 14;
        // The selected reserve did not fire. Only its three allies may move.
        assert!(b.player_attack(&c, 5, 1).unwrap());
        assert!(b.units[1].hp <= 0);
        for uid in ["ifv", "leader", "wing"] {
            b.validate_maneuver(&c).unwrap();
            assert_eq!(b.maneuvering(), Some(uid));
            assert!(b.skip(&c).unwrap());
            assert_eq!(b.energy, 1);
            if uid != "wing" {
                assert!(b.visuals.is_empty());
            }
        }
        assert!(matches!(b.visuals.as_slice(), [VisualEvent::Attack { uid, .. }] if uid == "far"));
        assert_eq!(b.maneuvering(), None);
        assert!(b.skip(&c).unwrap());
        assert_eq!(b.energy, 2);
    }

    #[test]
    fn maneuver_volley_rechecks_blocked_vehicles_after_each_move() {
        let (mut c, mut b) = squad();
        // One open tile at the far end of a one-tile corridor.
        c.missions.get_mut("arena").unwrap().fog = [10 + OFFSET, 10 + OFFSET, 1, 4];
        assert!(b.player_attack_all(&c, 1).unwrap());
        for (i, y, remaining) in [(4, 13, 3), (3, 12, 2), (0, 11, 1)] {
            assert_eq!(b.maneuvering(), Some(b.units[i].uid.as_str()));
            assert_eq!(b.maneuvers_remaining(), remaining);
            b.validate_maneuver(&c).unwrap();
            assert!(b.player_move(&c, i, [10, y]).unwrap());
        }
        assert_eq!(b.maneuvers_remaining(), 0);
        assert_eq!(b.energy, 1);
    }

    #[test]
    fn maneuver_save_rejects_duplicate_and_unknown_vehicles_and_clears_on_surrender() {
        let (c, mut b) = squad();
        assert!(b.player_attack_all(&c, 1).unwrap());
        let mut bad = b.clone();
        bad.maneuver = None;
        assert!(bad.validate_maneuver(&c).is_err());
        for uid in ["ifv", "wing", "near", "far", "missing"] {
            let mut bad = b.clone();
            bad.maneuver_queue.push_back(uid.to_owned());
            assert!(bad.validate_maneuver(&c).is_err());
        }
        assert!(b.surrender().unwrap());
        assert!(b.maneuver.is_none() && b.maneuver_queue.is_empty());
        b.validate_maneuver(&c).unwrap();
    }

    #[test]
    fn maneuver_follows_each_shot_even_if_the_target_survives() {
        for kind in ["unit", "building", "decor"] {
            let (c, mut b) = field(2009);
            b.units[1].kind = kind.into();
            b.units[1].attack = 0;
            b.units[1].hp = 10;
            b.units[1].hp_max = 10;
            for turn in 1..=2 {
                assert!(b.player_attack(&c, 0, 1).unwrap());
                assert_eq!(b.units[1].hp, 10 - 5 * turn);
                assert_eq!(b.maneuvering(), Some("ifv"));
                assert!(b.skip(&c).unwrap());
                assert_eq!(b.energy, turn);
                assert_eq!(b.maneuvering(), None);
            }
        }
    }

    #[test]
    fn nonlethal_building_volley_grants_each_shooter_one_free_step() {
        let (c, mut b) = squad();
        b.units[1].kind = "building".into();
        b.units[1].hp = 20;
        b.units[1].hp_max = 20;
        b.units[1].attack = 0;
        assert!(b.player_attack(&c, 3, 1).unwrap());
        assert_eq!(b.units[1].hp, 5);
        for uid in ["leader", "ifv", "wing"] {
            assert_eq!(b.maneuvering(), Some(uid));
            assert!(b.skip(&c).unwrap());
        }
        assert_eq!(b.maneuvering(), None);
        assert_eq!(b.energy, 1);
        assert!(matches!(b.visuals.as_slice(), [VisualEvent::Attack { uid, .. }] if uid == "far"));
    }

    #[test]
    fn legacy_vehicle_battles_still_require_a_squad_kill() {
        for (kind, hp, expected) in [
            ("unit", 5, Some("ifv")),
            ("unit", 6, None),
            ("building", 5, None),
        ] {
            let (c, mut b) = field(2009);
            b.units[1].kind = kind.into();
            b.units[1].hp = hp;
            let mut wire = serde_json::to_value(b).unwrap();
            wire.as_object_mut().unwrap().remove("maneuver_after_shot");
            let mut b: Battle = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(&b).unwrap(), wire);
            assert!(b.player_attack(&c, 0, 1).unwrap());
            assert_eq!(b.maneuvering(), expected);
        }
    }
    #[test]
    fn piercing_volley_resolves_each_ray_even_after_a_lethal_first_shot() {
        let (c, mut b) = field(TANK);
        // Two shots from the west converge. A third from the north exits south.
        let mut west = b.units[0].clone();
        west.x -= 1.;
        west.uid = "west".into();
        west.attack = 7;
        let mut north = west.clone();
        north.uid = "north".into();
        north.x = b.units[1].x;
        north.y -= 2.;
        let mut south = b.units[2].clone();
        south.uid = "south".into();
        south.x = b.units[1].x;
        south.y += 1.;
        b.units[2].hp = 10;
        b.units[2].hp_max = 10;
        b.units.extend([west, north, south]);
        for selected in [None, Some(4)] {
            let mut turn = b.clone();
            let (_, shooters) = turn.preview_volley(&c, selected, 1).unwrap();
            assert_eq!(shooters, vec![0, 3, 4]);
            assert_eq!(
                turn.piercing_preview(&shooters, 1).losses,
                vec![(2, 7), (5, 4)]
            );
            assert!(turn.player_attack_from(&c, selected, 1, None).unwrap());
            assert_eq!(turn.energy, 1);
            assert!(turn.units[1].hp <= 0);
            assert_eq!((turn.units[2].hp, turn.units[5].hp), (3, 1));
            let hits = turn
                .visuals
                .iter()
                .filter_map(|e| match e {
                    VisualEvent::Attack {
                        uid,
                        target,
                        damage,
                        ..
                    } if target == "far" || target == "south" => {
                        Some((uid.as_str(), target.as_str(), *damage))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                hits,
                [("ifv", "far", 3), ("west", "far", 4), ("north", "south", 4)]
            );
        }
    }

    #[test]
    fn piercing_only_hits_the_next_tile_for_half_current_attack() {
        for (power, hit) in [(5, 3), (8, 4)] {
            let (c, mut b) = field(TANK);
            b.units[0].attack = power;
            assert_eq!(b.units[0].damage_to(&b.units[1]), power);
            assert!(b.player_attack(&c, 0, 1).unwrap());
            assert_eq!(b.energy, 1);
            assert_eq!(b.units[2].hp, 5 - hit);
            assert!(b.units[0].resists_infantry());
            assert!(b.visuals.iter().any(|e|matches!(e, VisualEvent::Attack{target,damage,..} if target=="far" && *damage==hit)));
        }
        let (_, mut b) = field(TANK);
        b.units[2].x += 1.;
        assert_eq!(b.penetration(0, 1), None);
        b.units[2].x -= 1.;
        b.units[1].y += 2.;
        b.units[2].y += 3.;
        assert_eq!(b.penetration(0, 1), Some((2, 3)));
        b.units[2].own = true;
        assert_eq!(b.penetration(0, 1), None);
    }
    #[test]
    fn old_battles_do_not_acquire_vehicle_skills_on_reload() {
        for gun in [TANK, 2009] {
            let (c, b) = field(gun);
            let mut wire = serde_json::to_value(b).unwrap();
            wire.as_object_mut().unwrap().remove("vehicle_skills");
            wire.as_object_mut().unwrap().remove("maneuver_after_shot");
            let mut restored: Battle = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(&restored).unwrap(), wire);
            assert!(restored.player_attack(&c, 0, 1).unwrap());
            assert_eq!(restored.units[2].hp, 5);
            assert!(restored.maneuvering().is_none());
        }
    }

    fn building_shot(id: u32, n: i32, anchor: [i32; 2], rear: [i32; 2]) -> (Config, Battle) {
        let (mut c, mut b) = field(TANK);
        let def = c.defs[&2001].clone();
        c.defs.insert(id, def);
        for (u, [x, y]) in b.units.iter_mut().zip([[0, 0], anchor, rear]) {
            u.x = f64::from(32 + x);
            u.y = f64::from(32 + y);
            u.attack = 0;
            u.speed = 0;
            u.mode = 0;
        }
        b.units[0].attack = 7;
        b.units[0].distance = 5;
        let first = &mut b.units[1];
        first.kind = "building".into();
        first.id = id;
        first.w = n;
        first.h = n;
        first.hp = 20;
        first.hp_max = 20;
        (c, b)
    }

    #[test]
    fn piercing_adjusts_through_tent_and_hq_and_matches_preview() {
        for (id, n, anchor, rear, expected) in [
            (1003, 2, [-3, 0], [-5, 0], "nw"),
            (1000, 4, [-1, -4], [-4, -5], "n"),
        ] {
            let (c, mut b) = building_shot(id, n, anchor, rear);
            assert_ne!(
                Battle::exit_cell([32, 32], &b.units[1]),
                Some(b.units[2].cell())
            );
            let preview = b.piercing_preview(&[0], 1);
            assert_eq!(preview.losses, [(2, 4)]);
            assert_eq!(preview.facings["ifv"], expected);
            assert!(b.player_attack_all(&c, 1).unwrap());
            assert_eq!((b.units[1].hp, b.units[2].hp), (13, 1));
            assert_eq!(b.units[0].direction, expected);
        }
    }

    #[test]
    fn piercing_rejects_side_angles_gaps_grazes_and_one_tile_adjustments() {
        for (n, anchor, rear) in [
            (4, [-1, -4], [-4, -3]), // 34.7 degrees
            (2, [-3, 0], [-6, 0]),   // empty cell behind the tent
            (2, [-3, 0], [-2, 0]),   // near side
            (2, [-3, 0], [-5, 1]),   // ray misses the footprint
            (1, [-3, 0], [-4, 1]),   // no adjustment through a tower
        ] {
            let (_, b) = building_shot(1003, n, anchor, rear);
            assert_eq!(b.penetration(0, 1), None, "{anchor:?} {rear:?}");
        }
        let bounds = CellBounds {
            low: [3, 0],
            high: [4, 1],
        };
        assert!(!bounds.crosses_building([0, 0], [5, 3])); // corner only
        assert!(!bounds.crosses_building([0, 0], [4, 2])); // less than a tile
        assert!(bounds.crosses_building([0, 0], [5, 1]));
    }

    #[test]
    fn piercing_locks_central_and_adjusted_rays_before_a_lethal_volley() {
        for (y, alternative) in [(-1, 0), (0, -2)] {
            let (c, mut b) = building_shot(1000, 4, [-3, 0], [-6, y]);
            let mut other = b.units[2].clone();
            other.uid = "other".into();
            other.y = f64::from(32 + alternative);
            let mut tank = b.units[0].clone();
            tank.x += 1.;
            tank.uid = "second".into();
            b.units.extend([other, tank]);
            for i in [0, 4] {
                assert_eq!(b.penetration(i, 1), Some((2, 4)));
                b.units[2].hp = 0;
                assert_eq!(b.penetration(i, 1), Some((3, 4)));
                b.units[2].hp = 1;
            }
            assert_eq!(b.piercing_preview(&[0, 4], 1).losses, [(2, 1)]);
            assert!(b.player_attack_all(&c, 1).unwrap());
            assert_eq!(b.units[1].hp, 6);
            assert!(b.units[2].hp <= 0);
            assert_eq!(b.units[3].hp, 5);
        }
    }

    #[test]
    fn piercing_adjustment_uses_rotated_bounds_and_the_edge_of_a_second_building() {
        let (_, mut b) = building_shot(1003, 2, [-3, 0], [-6, 1]);
        b.units[1].w = 3;
        b.units[1].direction = "sw".into();
        b.units[2].kind = "building".into();
        b.units[2].w = 3;
        b.units[2].h = 2;
        b.units[2].direction = "se".into();
        b.units[2].y += 1.;
        assert_eq!(b.piercing_shot(0, 1).unwrap().exit, [27, 33]);
        b.units[2].own = true;
        assert!(b.piercing_shot(0, 1).is_none());
    }

    #[test]
    fn piercing_covers_every_side_of_large_and_rotated_targets() {
        let (_, mut b) = field(TANK);
        let mut count = 0;
        for (id, kind, w, h) in [
            (2001, "unit", 1, 1),
            (3001, "decor", 1, 1),
            (3002, "decor", 1, 1),
            (3010, "decor", 1, 1),
            (3011, "decor", 1, 1),
            (1022, "building", 1, 1),
            (1003, "building", 2, 2),
            (1020, "building", 3, 3),
            (1000, "building", 4, 4),
            (1040, "building", 3, 3),
            (1051, "building", 4, 4),
            (1011, "building", 2, 3),
            (1000, "building", 5, 5),
        ] {
            for (direction, xw, yh) in [("se", w, h), ("sw", h, w), ("nw", w, h), ("ne", h, w)] {
                let primary = &mut b.units[1];
                primary.kind = kind.into();
                primary.id = id;
                primary.w = w;
                primary.h = h;
                primary.direction = direction.into();
                primary.x = 64.;
                primary.y = 64.;
                for (dx, dy) in WAVE {
                    b.units[0].x = f64::from(64 - dx * 5);
                    b.units[0].y = f64::from(64 - dy * 5);
                    // Check the integer path against the continuous ray
                    // intersecting the first outer row and column.
                    let [cx, cy] = [
                        63.5 + 0.5 * f64::from(xw % 2),
                        63.5 + 0.5 * f64::from(yh % 2),
                    ];
                    let [vx, vy] = [cx - b.units[0].x, cy - b.units[0].y];
                    let left = 64 - xw / 2;
                    let top = 64 - yh / 2;
                    let tx = if vx > 0. { left + xw } else { left - 1 };
                    let ty = if vy > 0. { top + yh } else { top - 1 };
                    let t = ((f64::from(tx) - cx) / vx)
                        .abs()
                        .min(((f64::from(ty) - cy) / vy).abs());
                    let sample = |c: f64, d: f64| {
                        if d < 0. {
                            (c + d * t - 0.5).ceil()
                        } else {
                            (c + d * t + 0.5).floor()
                        }
                    };
                    b.units[2].x = sample(cx, vx);
                    b.units[2].y = sample(cy, vy);
                    assert_eq!(
                        b.penetration(0, 1),
                        Some((2, 3)),
                        "{id} {direction} {dx} {dy}"
                    );
                    b.units[2].x += f64::from(dx);
                    b.units[2].y += f64::from(dy);
                    assert_eq!(b.penetration(0, 1), None);
                    count += 1;
                }
            }
        }
        assert_eq!(count, 416);
    }

    #[test]
    fn piercing_oblique_shots_use_actual_centre_and_stop_at_map_edges() {
        let (_, mut b) = field(TANK);
        let first = &mut b.units[1];
        first.kind = "building".into();
        first.direction = "se".into();
        first.x = 64.;
        first.y = 64.;
        first.w = 5;
        first.h = 5;
        for (from, exit) in [
            ([59, 64], [67, 64]),
            ([59, 63], [67, 65]),
            ([59, 62], [67, 65]),
            ([59, 61], [67, 66]),
            ([59, 59], [67, 67]),
            ([69, 65], [61, 63]),
            ([65, 69], [63, 61]),
        ] {
            assert_eq!(Battle::exit_cell(from, first), Some(exit), "{from:?}");
        }
        first.w = 2;
        first.h = 3;
        assert_eq!(Battle::exit_cell([60, 62], first), Some([65, 65]));
        first.direction = "sw".into();
        assert_eq!(Battle::exit_cell([60, 62], first), Some([66, 64]));
        first.x = 0.;
        first.w = 1;
        first.h = 1;
        assert_eq!(Battle::exit_cell([2, 64], first), None);
        first.x = 64.;
        assert_eq!(Battle::exit_cell([62, 63], first), Some([65, 65]));
        assert_eq!(Battle::exit_cell([66, 65], first), Some([63, 63]));
    }

    #[test]
    fn piercing_hits_destructible_objects_and_stops_after_one_victim() {
        for (id, kind, damage) in [
            (3001, "decor", 3),
            (3002, "decor", 3),
            (3010, "decor", 3),
            (3011, "decor", 3),
            (1022, "building", 3),
            (2001, "unit", 3),
            (3004, "decor", 0),
            (3009, "decor", 0),
            (8002, "obstacle", 0),
        ] {
            let (mut c, mut b) = field(TANK);
            let mut third = b.units[2].clone();
            third.x += 1.;
            third.uid = "beyond".into();
            b.units.push(third);
            b.units[2].kind = kind.into();
            b.units[2].id = id;
            let def = c.defs[&2001].clone();
            c.defs.insert(id, def);
            let preview = b.piercing_preview(&[0], 1).losses;
            assert_eq!(preview.first().map_or(0, |p| p.1), damage);
            assert!(b.player_attack(&c, 0, 1).unwrap());
            assert_eq!(b.units[2].hp, 5 - damage, "{id}");
            assert_eq!(b.units[3].hp, 5);
            assert_eq!(b.energy, 1);
        }
    }

    #[test]
    fn piercing_finds_the_edge_of_a_second_hq_and_caps_combined_damage() {
        let (_, mut b) = field(TANK);
        b.units[2].kind = "building".into();
        b.units[2].w = 4;
        b.units[2].h = 4;
        b.units[2].x += 2.;
        b.units[2].y += 2.;
        assert_eq!(b.penetration(0, 1), Some((2, 3)));
        b.units.push(b.units[0].clone());
        assert_eq!(b.piercing_preview(&[0, 3], 1).losses, vec![(2, 5)]);
        b.units[2].damaged = true;
        assert!(b.piercing_preview(&[0, 3], 1).losses.is_empty());
    }
}
