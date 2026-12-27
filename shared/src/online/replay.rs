//! Read-only playback of committed PvP steps. No rules, opponent AI or profile
//! operations are run while viewing an archive.
use crate::{
    battle::{Mission, Unit, VisualEvent},
    online_delta::JsonDelta,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct Recording {
    pub mission: Mission,
    /// Public battle UIDs only. Inventory identifiers stay on the server.
    #[serde(default)]
    pub attacker_models: std::collections::BTreeMap<String, String>,
    pub units: Vec<Unit>,
    pub steps: Vec<Step>,
    pub defender_won: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Step {
    pub units: Option<JsonDelta>,
    pub events: Vec<VisualEvent>,
}

impl Step {
    pub fn apply(&self, units: &mut Vec<Unit>) -> Result<(), String> {
        match &self.units {
            Some(patch @ JsonDelta::Array { .. }) => patch.apply_unit_array(units),
            Some(_) => Err("Invalid replay unit patch".into()),
            None => Ok(()),
        }
    }
}

#[cfg(feature = "ui")]
mod controls;
#[cfg(feature = "ui")]
pub use controls::{Control, Controls};
