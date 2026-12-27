//! Original offline NPC5990 arena. Separate from mission AI and mission awards.
use super::*;
use crate::pvp::{self, TutorialTerms};
impl Battle {
    pub fn pvp_intro_active(&self, c: &Config) -> bool {
        self.pvp
            .as_ref()
            .is_some_and(|p| p.intro < c.pvp.as_ref().map_or(0, |c| c.steps.len()))
    }
    pub fn pvp_step<'a>(&self, c: &'a Config) -> Option<&'a pvp::Step> {
        c.pvp.as_ref()?.steps.get(self.pvp.as_ref()?.intro)
    }
    pub fn pvp_message<'a>(&'a self, c: &'a Config) -> Option<&'a str> {
        if self.result.is_some() {
            return None;
        }
        self.pvp_step(c)
            .map(|s| s.text.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| self.pvp.as_ref()?.messages.front().map(String::as_str))
    }
    pub fn initialize_pvp(
        &mut self,
        c: &Config,
        mut entropy: impl FnMut() -> Result<u32, String>,
    ) -> Result<(), String> {
        let config = c
            .pvp
            .as_ref()
            .ok_or(msg!(mission.missing_pvp_tutorial_data, ru))?;
        if self.pvp.as_ref().is_none_or(|p| !p.loot.is_empty()) {
            return Err("PvP arena already initialized or unavailable".into());
        }
        let mut words = vec![];
        let opponent = c.missions[&self.mission].opponent.as_ref();
        let divisor = opponent.and_then(|o| o.loot_divisor);
        let tutorial_terms = (opponent.is_none()
            && TutorialTerms::CURRENT != TutorialTerms::ORIGINAL)
            .then_some(TutorialTerms::CURRENT);
        let terms = tutorial_terms.unwrap_or(TutorialTerms::ORIGINAL);
        let loot = config.loot.allocate(
            &self.units,
            opponent.map_or(terms.resources, |o| o.resources),
            divisor,
            divisor.map(|_| pvp::GoldReserve::WithWarehouses(crate::tuning::GOLD_RESERVE_DIVISOR)),
            terms.loot_ppm,
            || {
                let w = entropy()?;
                words.push(w);
                Ok(w)
            },
        )?;
        let p = self.pvp.as_mut().unwrap();
        p.tutorial_terms = tutorial_terms;
        p.raid_loot_v2 = divisor.is_some();
        p.warehouse_gold = divisor.is_some();
        p.loot = loot;
        p.entropy = words;
        if opponent.is_some() {
            p.intro = config.steps.len();
            p.first_star_shown = true;
            p.finish_hint_acknowledged = true;
            return Ok(());
        }
        // The scenario's sole BeginPlaceUnits trigger sets the guard's AI mode.
        self.fire(c, 205, json!({}), 0)?;
        Ok(())
    }
    pub fn advance_pvp(&mut self, c: &Config) -> Result<bool, String> {
        let Some(p) = self.pvp.as_mut() else {
            return Ok(false);
        };
        if self.phase == "battle"
            && let Some(dismissed) = p.messages.pop_front()
        {
            if dismissed == "#pvp_end_game_short_info" {
                p.finish_hint_acknowledged = true;
            }
            if dismissed == "#pvptutorial_1_1star_3_alice_left" {
                let z = c.missions[&self.mission]
                    .zones
                    .iter()
                    .find(|z| z.name == "hq_camera")
                    .ok_or("Missing original headquarters camera")?;
                self.camera_request = Some(crate::battle_camera::Request {
                    serial: self.camera_request.as_ref().map_or(1, |r| r.serial + 1),
                    point: [z.x + z.w / 2, z.y + z.h / 2],
                    milliseconds: 2000,
                });
            }
            self.pvp_results()?;
            return Ok(true);
        }
        let config = c.pvp.as_ref().ok_or("Missing PvP tutorial")?;
        if p.intro >= config.steps.len() || self.phase != "placement" || self.result.is_some() {
            return Ok(false);
        }
        p.intro += 1;
        while let Some(step) = self.pvp_step(c).filter(|s| s.action == 1) {
            let name = step
                .directive
                .strip_prefix("scroll:")
                .ok_or("Unsupported PvP camera directive")?;
            let z = c.missions[&self.mission]
                .zones
                .iter()
                .find(|z| z.name == name)
                .ok_or("Missing PvP tutorial zone")?;
            self.camera_request = Some(crate::battle_camera::Request {
                serial: self.camera_request.as_ref().map_or(1, |r| r.serial + 1),
                point: [z.x + z.w / 2, z.y + z.h / 2],
                milliseconds: 2000,
            });
            self.pvp.as_mut().unwrap().intro += 1;
        }
        Ok(true)
    }
    pub fn pvp_score(&self) -> Option<pvp::Score> {
        let arena = self.pvp.as_ref()?;
        Some(pvp::score_at(
            &self.units,
            arena.headquarters_destroyed,
            arena.destruction_threshold(),
        ))
    }
    pub fn pvp_honor_terms(&self, c: &Config) -> Option<[i64; 4]> {
        let terms = self
            .pvp
            .as_ref()?
            .tutorial_terms
            .unwrap_or(TutorialTerms::ORIGINAL);
        Some(
            c.missions
                .get(&self.mission)?
                .opponent
                .as_ref()
                .map_or(terms.honor, |o| o.honor),
        )
    }
    /// The same per-opponent terms drive settlement, the result and live HUD.
    pub fn pvp_honor_reward(&self, c: &Config) -> Option<i64> {
        let stars = if self.result.as_deref() == Some("lose") {
            0
        } else {
            self.pvp_score()?.stars.min(3) as usize
        };
        Some(self.pvp_honor_terms(c)?[stars])
    }
    pub(super) fn pvp_results(&mut self) -> Result<(), String> {
        if self.phase != "battle" || self.result.is_some() {
            return Ok(());
        }
        let score = self.pvp_score().ok_or("Missing PvP score")?;
        self.pvp.as_mut().unwrap().headquarters_destroyed = score.headquarters;
        if self.own().is_empty() {
            // The final volley can earn a star and kill the last raider in the same turn.
            let arena = self.pvp.as_mut().unwrap();
            arena.messages.clear();
            arena.last_stars = score.stars;
            self.result = Some(if score.stars > 0 { "win" } else { "lose" }.into());
            return Ok(());
        }
        if self.pvp.as_ref().is_some_and(|p| !p.messages.is_empty()) {
            return Ok(());
        }
        let changed = score.stars != self.pvp.as_ref().unwrap().last_stars;
        self.pvp.as_mut().unwrap().last_stars = score.stars;
        if score.stars == 3 {
            self.result = Some("win".into());
            return Ok(());
        }
        if changed && score.stars == 1 && !self.pvp.as_ref().unwrap().first_star_shown {
            let p = self.pvp.as_mut().unwrap();
            p.first_star_shown = true;
            p.messages = [
                "#pvptutorial_1_1star_1_alice_left",
                "#pvptutorial_1_1star_2_skalov_right",
                "#pvptutorial_1_1star_3_alice_left",
                "#pvptutorial_1_1star_4_alice_left",
            ]
            .into_iter()
            .map(String::from)
            .collect();
            return Ok(());
        }
        // Dismissing the first-star dialogue does not change the score. Show
        // the return hint as soon as that queue drains, without waiting for
        // another star. Its acknowledgement keeps subsequent checks silent.
        if score.stars > 0 && !self.pvp.as_ref().unwrap().finish_hint_acknowledged {
            self.pvp
                .as_mut()
                .unwrap()
                .messages
                .push_back("#pvp_end_game_short_info".into());
        }
        Ok(())
    }
    pub(crate) fn pvp_can_finish(&self) -> bool {
        self.phase == "battle"
            && self.result.is_none()
            && !self.own().is_empty()
            && !self
                .pvp
                .as_ref()
                .is_some_and(|p| !p.messages.is_empty() || !p.finish_hint_acknowledged)
            && self.pvp_score().is_some_and(|s| s.stars > 0)
    }

    pub fn finish_pvp(&mut self) -> Result<bool, String> {
        if !self.pvp_can_finish() {
            return Ok(false);
        }
        self.result = Some("win".into());
        Ok(true)
    }
    pub(super) fn pvp_camera_valid(&self, c: &Config, r: &crate::battle_camera::Request) -> bool {
        self.pvp
            .as_ref()
            .zip(c.pvp.as_ref())
            .is_some_and(|(p, config)| {
                config
                    .steps
                    .iter()
                    .take(p.intro)
                    .filter_map(|s| s.directive.strip_prefix("scroll:"))
                    .chain(p.first_star_shown.then_some("hq_camera"))
                    .any(|name| {
                        c.missions[&self.mission].zones.iter().any(|z| {
                            z.name == name
                                && [z.x + z.w / 2, z.y + z.h / 2] == r.point
                                && r.milliseconds == 2000
                        })
                    })
            })
    }
    pub(super) fn validate_pvp(&self, c: &Config) -> Result<(), String> {
        if (self.mission == "pvptutorial_1"
            || c.missions
                .get(&self.mission)
                .is_some_and(|m| m.opponent.is_some()))
            != self.pvp.is_some()
        {
            return Err("PvP/mission mode mismatch".into());
        }
        let Some(p) = &self.pvp else { return Ok(()) };
        let rates = p.tariff()?;
        let config = c.pvp.as_ref().ok_or("Saved PvP needs source data")?;
        let allowed = [
            pvp::DESTRUCTION_HINT,
            "#pvptutorial_1_1star_1_alice_left",
            "#pvptutorial_1_1star_2_skalov_right",
            "#pvptutorial_1_1star_3_alice_left",
            "#pvptutorial_1_1star_4_alice_left",
            "#pvp_end_game_short_info",
        ];
        if self.tutorial.is_some()
            || self.story.is_some()
            || p.last_stars > 3
            || p.intro > config.steps.len()
            || self.phase == "battle" && p.intro != config.steps.len()
            || p.entropy.len() > 4096
            || p.attackers.len() > 1000
            || p.messages.len() > 4
            || p.messages.iter().any(|s| !allowed.contains(&s.as_str()))
            || self.phase == "placement" && !p.messages.is_empty()
        {
            return Err("Invalid saved PvP continuation".into());
        }
        let seed = Battle::new(c, &self.mission, self.roster.clone())?;
        let mut words = p.entropy.iter();
        let opponent = c.missions[&self.mission].opponent.as_ref();
        let expected = (opponent.is_none() && rates.tutorial != TutorialTerms::ORIGINAL)
            .then_some(rates.tutorial);
        if p.tutorial_terms != expected {
            return Err("Invalid tutorial PvP terms".into());
        }
        let terms = p.tutorial_terms.unwrap_or(TutorialTerms::ORIGINAL);
        let resources = opponent.map_or(terms.resources, |o| o.resources);
        let divisor = opponent.and_then(|o| o.loot_divisor);
        let reserve = match (divisor, p.raid_loot_v2, p.warehouse_gold) {
            (_, false, false) => None,
            (Some(_), true, false) => Some(pvp::GoldReserve::HeadquartersAndHarvesters),
            (Some(_), true, true) => {
                Some(pvp::GoldReserve::WithWarehouses(rates.gold_reserve_divisor))
            }
            _ => return Err("Invalid raid gold rules".into()),
        };
        let initial = rates.allocation.allocate(
            &seed.units,
            resources,
            divisor,
            reserve,
            terms.loot_ppm,
            || {
                words
                    .next()
                    .copied()
                    .ok_or("Missing original PvP allocation entropy".into())
            },
        )?;
        if words.next().is_some() || p.loot.len() != initial.len() {
            return Err("Invalid PvP allocation transcript".into());
        }
        for (l, expected) in p.loot.iter().zip(initial) {
            if l.uid != expected.uid
                || (0..3).any(|r| {
                    l.contents[r] < 0
                        || l.stolen[r] < 0
                        || l.contents[r].checked_add(l.stolen[r]) != Some(expected.contents[r])
                })
            {
                return Err("PvP loot lost its source allocation".into());
            }
        }
        if p.headquarters_destroyed != self.units.iter().any(|u| u.id == 1000 && u.hp <= 0) {
            return Err("Invalid PvP headquarters marker".into());
        }
        let mut ids = BTreeSet::new();
        for uid in &p.attackers {
            if !ids.insert(uid)
                || self
                    .index(uid)
                    .is_none_or(|i| self.units[i].kind != "unit" || self.units[i].enemy)
            {
                return Err("Invalid persistent PvP attacker identity".into());
            }
        }
        if self.result.as_deref() == Some("win") && self.pvp_score().is_none_or(|s| s.stars == 0) {
            #[cfg(not(target_os = "emscripten"))]
            if self.lab_victory_without_star(c)
                || (c.bounded_puzzle() && self.puzzle_result.is_some())
            {
                return Ok(());
            }
            return Err("PvP victory without a star".into());
        }
        Ok(())
    }
    /// enemyAttackAtThisMoment0x5bdfd and enemyNextTarget0x5c1b1. Source first
    /// chooses the lowest-health in-range victim for each attacker, then prefers
    /// a kill with the largest victim HP, else the least HP after focus fire.
    fn pvp_next_target(&mut self) -> Option<usize> {
        let (e, b) = self.attackers();
        let attackers: Vec<_> = e.into_iter().chain(b).collect();
        let own = self.own();
        for &i in &attackers {
            self.units[i].target = None;
            if !self.alive(i) {
                continue;
            }
            self.units[i].mode = 1;
            let mut target: Option<usize> = None;
            for &s in &own {
                if self.units[s].hp > 0
                    && self.units[i].attack_at(self.response_distance(i, s))
                    && target.is_none_or(|old| self.units[s].hp < self.units[old].hp)
                {
                    target = Some(s);
                }
            }
            self.units[i].target = target.map(|s| self.units[s].uid.clone());
        }
        let mut lethal = vec![];
        let mut nonlethal = vec![];
        let mut weakest = None;
        let mut remaining = 200;
        for &i in &attackers {
            if !self.alive(i) {
                continue;
            }
            let Some(t) = self.units[i].target.as_ref().and_then(|s| self.index(s)) else {
                continue;
            };
            if self.units[i].mode != 1 {
                continue;
            }
            let hp = self.units[t].hp - self.units[i].damage_to(&self.units[t]);
            if hp <= 0 {
                lethal.push(t)
            } else {
                nonlethal.push(t);
                if hp < remaining {
                    weakest = Some(t);
                    remaining = hp;
                }
            }
        }
        for t in nonlethal {
            let damage = attackers
                .iter()
                .filter(|&&i| {
                    self.alive(i) && self.units[i].attack_at(self.response_distance(i, t))
                })
                .map(|&i| self.units[i].damage_to(&self.units[t]))
                .sum::<i32>();
            let hp = self.units[t].hp - damage;
            if hp < 0 {
                lethal.push(t)
            } else if hp < remaining {
                weakest = Some(t);
                remaining = hp;
            }
        }
        if lethal.is_empty() {
            weakest
        } else {
            let mut chosen = None;
            let mut max = 0;
            for t in lethal {
                if self.units[t].hp > max {
                    max = self.units[t].hp;
                    chosen = Some(t)
                }
            }
            chosen
        }
    }
    pub(super) fn pvp_enemy_turn(&mut self, c: &Config) {
        if self.mission == crate::online::RAID {
            self.tactical_pvp_turn(c);
            return;
        }
        if let Some(t) = self.pvp_next_target() {
            let uid = self.units[t].uid.clone();
            let (e, b) = self.attackers();
            for i in e.into_iter().chain(b) {
                if self.units[i].target.as_ref() != Some(&uid) {
                    self.units[i].target = None;
                }
            }
            self.enemy_do_attack(c);
            return;
        }
        // When nobody can shoot, only mobile garrison troops approach units
        // threatening the base. Stationary defences wait for targets in range.
        let own = self.own();
        let mut threatening = vec![];
        for building in self
            .units
            .iter()
            .filter(|u| u.kind == "building" && u.hp > 0 && !matches!(u.id, 1026 | 1028))
        {
            for &s in &own {
                if self.alive(s)
                    && self.units[s].attack_at(self.units[s].distance_to(building))
                    && !threatening.contains(&s)
                {
                    threatening.push(s);
                }
            }
        }
        if threatening.is_empty() {
            return;
        }
        for s in threatening {
            let uid = self.units[s].uid.clone();
            let list = &mut self.pvp.as_mut().unwrap().attackers;
            if !list.contains(&uid) {
                list.push(uid);
            }
        }
        let visitors = self.pvp.as_ref().unwrap().attackers.clone();
        let guards = self.attackers().0;
        for i in guards {
            if !self.alive(i) {
                continue;
            }
            self.units[i].mode = 2;
            let mut target: Option<usize> = None;
            for uid in &visitors {
                let Some(s) = self.index(uid) else { continue };
                if target.is_none_or(|t| {
                    self.units[t].hp < 1
                        || self.units[s].distance_to(&self.units[i])
                            < self.units[t].distance_to(&self.units[i])
                }) {
                    target = Some(s);
                }
            }
            if let Some(t) = target {
                self.units[i].target = Some(self.units[t].uid.clone());
                self.move_min_distance(c, i, t);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tutorial_raid(c: &Config, type_id: u32) -> Battle {
        let mut battle = Battle::new(
            c,
            "pvptutorial_1",
            vec![ArmyUnit {
                uid: "tutorial-attacker".into(),
                type_id,
            }],
        )
        .unwrap();
        battle.initialize_pvp(c, || Ok(17)).unwrap();
        while battle.pvp_intro_active(c) {
            assert!(battle.advance_pvp(c).unwrap());
        }
        let cell = c.missions["pvptutorial_1"]
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
            .find(|&p| battle.placement_cell(c, p, type_id).is_some())
            .unwrap();
        assert!(battle.place(c, cell, type_id).unwrap());
        battle.start(c).unwrap();
        battle
    }

    #[test]
    fn resumed_raid_uses_its_archive_and_rejects_missing_or_incompatible_rules() {
        let mut scene = crate::Scene::load(
            &std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"),
        )
        .unwrap();
        let c = scene.combat.as_mut().unwrap();
        let wire = serde_json::to_value(tutorial_raid(c, 2009)).unwrap();
        let live = &mut c.pvp.as_mut().unwrap().loot;
        live.weights.clear();
        live.bonuses.clear();
        let resumed: Battle = serde_json::from_value(wire.clone()).unwrap();
        resumed.validate_pvp(c).unwrap();
        assert_eq!(serde_json::to_value(&resumed).unwrap(), wire);
        for (domain, message) in [
            ("combat", "needs combat rules"),
            ("loot", "Missing PvP tariff"),
        ] {
            let mut corrupted = wire.clone();
            corrupted["pvp"]["rules"][domain] = json!("unavailable");
            let mut battle: Battle = serde_json::from_value(corrupted).unwrap();
            assert!(battle.validate_pvp(c).unwrap_err().contains(message));
            let arena = battle.pvp.as_mut().unwrap();
            let before = arena.loot.clone();
            assert!(arena.hit("hq", 0, 5, 5, true, true).is_err());
            assert_eq!(before, arena.loot);
            assert!(arena.defence_truce_seconds().is_err());
        }
        let mut invalid = resumed;
        invalid.pvp.as_mut().unwrap().destruction_percent = None;
        assert!(invalid.validate_pvp(c).is_err());
    }

    #[test]
    fn tutorial_honor_and_loot_replay_with_their_original_terms() {
        let scene = crate::Scene::load(
            &std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"),
        )
        .unwrap();
        let c = scene.combat.as_ref().unwrap();
        let mut b = tutorial_raid(c, 2009);
        b.validate_pvp(c).unwrap();
        assert_eq!(b.pvp_honor_terms(c), Some(TutorialTerms::CURRENT.honor));

        let mut legacy = b.clone();
        let original = TutorialTerms::ORIGINAL;
        let arena = legacy.pvp.as_mut().unwrap();
        arena.tutorial_terms = None;
        let seed = Battle::new(c, &legacy.mission, legacy.roster.clone()).unwrap();
        arena.loot = c
            .pvp
            .as_ref()
            .unwrap()
            .loot
            .distribute(&seed.units, original.resources, None, || Ok(17))
            .unwrap();
        legacy.validate_pvp(c).unwrap();
        assert_eq!(legacy.pvp_honor_terms(c), Some(original.honor));
        let wire = serde_json::to_value(&legacy).unwrap();
        assert!(wire["pvp"].get("tutorial_terms").is_none());
        if TutorialTerms::CURRENT == original {
            assert_eq!(wire, serde_json::to_value(&b).unwrap());
        }

        let mut invalid = TutorialTerms::CURRENT;
        invalid.loot_ppm = 0;
        b.pvp.as_mut().unwrap().tutorial_terms = Some(invalid);
        assert!(b.validate_pvp(c).is_err());
    }

    #[test]
    fn headquarters_marker_survives_a_save_before_the_hyena_maneuver() {
        let scene = crate::Scene::load(
            &std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"),
        )
        .unwrap();
        let c = scene.combat.as_ref().unwrap();
        let mut b = tutorial_raid(c, 2009);
        // Use the tutorial map and dialogue with the normal raid vehicle rules.
        b.vehicle_skills = true;
        b.maneuver_after_shot = true;
        let shooter = b.own()[0];
        let hq = b.units.iter().position(|u| u.id == 1000).unwrap();
        b.units[shooter].distance = b.units[shooter].distance_to(&b.units[hq]);
        let mut damaged = b.clone();
        damaged.units[shooter].attack = 1;
        assert!(damaged.player_attack(c, shooter, hq).unwrap());
        assert!(damaged.maneuvering().is_some());
        assert_eq!(damaged.units[hq].hp, b.units[hq].hp - 1);
        assert!(!damaged.pvp_score().unwrap().headquarters);
        damaged.validate_pvp(c).unwrap();

        // Keep the real PvP allocation and start a volley one hit from taking HQ.
        b.units[hq].hp = 1;
        b.validate_pvp(c).unwrap();
        assert!(b.player_attack(c, shooter, hq).unwrap());
        assert!(b.maneuvering().is_some());
        assert!(b.pvp_score().unwrap().headquarters);
        assert!(b.pvp_message(c).is_none());
        assert_eq!(b.pvp.as_ref().unwrap().last_stars, 0);
        let mut resumed: Battle = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
        resumed.validate_maneuver(c).unwrap();
        resumed.validate_pvp(c).unwrap();
        let mut stale = resumed.clone();
        stale.pvp.as_mut().unwrap().headquarters_destroyed = false;
        assert_eq!(
            stale.validate_pvp(c).unwrap_err(),
            "Invalid PvP headquarters marker"
        );
        assert!(resumed.skip(c).unwrap());
        assert!(resumed.maneuvering().is_none());
        assert_eq!(resumed.energy, 1);
        assert_eq!(resumed.pvp.as_ref().unwrap().last_stars, 1);
        resumed.validate_pvp(c).unwrap();
    }

    #[test]
    fn first_star_unlocks_return_after_its_dialogue_without_needing_a_second_star() {
        let scene = crate::Scene::load(
            &std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"),
        )
        .unwrap();
        let c = scene.combat.as_ref().unwrap();
        for headquarters_first in [false, true] {
            for threshold in [None, Some(50)] {
                let mut battle = tutorial_raid(c, 2001);
                battle.pvp.as_mut().unwrap().destruction_percent = threshold;
                for u in &mut battle.units {
                    if u.kind == "building" && (u.id == 1000) == headquarters_first {
                        u.hp = 0;
                        u.damaged = true;
                    }
                }
                assert_eq!(battle.pvp_score().unwrap().stars, 1);
                battle.pvp_results().unwrap();
                let phrases = battle.pvp.as_ref().unwrap().messages.clone();
                assert_eq!(phrases.len(), 4);
                for phrase in phrases {
                    assert_eq!(battle.pvp_message(c), Some(phrase.as_str()));
                    assert!(!battle.finish_pvp().unwrap());
                    assert!(battle.advance_pvp(c).unwrap());
                    // Resuming a saved tutorial must keep the same dialogue order.
                    battle =
                        serde_json::from_value(serde_json::to_value(&battle).unwrap()).unwrap();
                }
                assert_eq!(battle.pvp_score().unwrap().stars, 1);
                assert_eq!(battle.pvp_message(c), Some("#pvp_end_game_short_info"));
                assert!(!battle.finish_pvp().unwrap());
                assert!(!battle.skip(c).unwrap());
                assert!(battle.advance_pvp(c).unwrap());
                assert!(battle.pvp.as_ref().unwrap().finish_hint_acknowledged);
                assert_eq!(battle.pvp_message(c), None);
                battle.pvp_results().unwrap();
                assert_eq!(battle.pvp_message(c), None);
                assert!(battle.finish_pvp().unwrap());
                assert_eq!(battle.result.as_deref(), Some("win"));
            }
        }
    }
}
