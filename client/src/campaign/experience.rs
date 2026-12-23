//! Apply the live XP curve after loading the original pack so old save hashes
//! stay valid. Both the HUD and gameplay use the same cumulative thresholds.
use crate::{Scene, production::State, systems::Config};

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
    /// Completed level achievements preserve storage access and the energy cap.
    /// They never determine whether a level-up pays out.
    pub(crate) fn highest_level_reached(&self) -> i64 {
        let attained = self
            .systems
            .as_ref()
            .and_then(|s| s.preferences.get("achievements"))
            .and_then(|a| a["get_level"]["progress"].as_i64())
            .filter(|n| (1..=MAX_LEVEL).contains(n))
            .unwrap_or(0);
        self.resources["level"].max(attained)
    }
}
