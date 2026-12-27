//! Cumulative thresholds come from the shared balance catalog.
use crate::{production::State, systems::Config, tuning::PLAYER_MAX_LEVEL};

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
            .filter(|n| (1..=PLAYER_MAX_LEVEL).contains(n))
            .unwrap_or(0);
        self.resources["level"].max(attained)
    }
}
