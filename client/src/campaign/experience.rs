//! Apply the live XP curve after loading the original pack so old save hashes
//! stay valid. Both the HUD and gameplay use the same cumulative thresholds.
use crate::{Scene, production::State, systems::Config};

const PREVIOUS_LEVEL: &str = "__level_before_xp_curve";
const INTRO_LEVEL: i64 = 10;
const MAX_LEVEL: i64 = 40;

pub(crate) fn configure(scene: &mut Scene) {
    let Some(config) = &mut scene.progression else {
        return;
    };
    let mut previous = 0;
    let mut total = 0;
    for level in &mut config.levels {
        let step = level.experience - previous;
        previous = level.experience;
        let progress = (level.id - INTRO_LEVEL).clamp(0, MAX_LEVEL - INTRO_LEVEL);
        let factor = 5_f64.powf(progress as f64 / (MAX_LEVEL - INTRO_LEVEL) as f64);
        total += (step as f64 * factor).round() as i64;
        level.experience = total;
        if let Some(economy) = &mut scene.economy {
            economy.level_experience.insert(level.id, total);
        }
    }
    config
        .seed_preferences
        .insert(PREVIOUS_LEVEL.into(), 0.into());
}

impl Config {
    pub fn level_at(&self, experience: i64) -> i64 {
        self.levels
            .iter()
            .rev()
            .find(|l| l.experience <= experience)
            .map_or(1, |l| l.id)
    }
}

impl State {
    /// Preserve previously earned rewards and access receipts when the same XP
    /// maps to a lower level. A zero marker identifies a new profile.
    pub(crate) fn adopt_experience_curve(&mut self, scene: &Scene) -> bool {
        let (Some(config), Some(systems)) = (&scene.progression, &mut self.systems) else {
            return false;
        };
        if systems.preferences.contains_key(PREVIOUS_LEVEL) {
            return false;
        }
        let old = self.resources["level"];
        let level = config.level_at(self.resources["exp"]).min(old);
        systems.set(PREVIOUS_LEVEL.into(), old);
        self.resources.insert("level".into(), level);
        systems.set("level".into(), level);
        true
    }

    pub fn level_before_xp_curve(&self) -> i64 {
        self.systems
            .as_ref()
            .map_or(0, |p| p.integer(PREVIOUS_LEVEL))
    }

    pub(crate) fn highest_level_reached(&self) -> i64 {
        self.resources["level"].max(self.level_before_xp_curve())
    }
}
