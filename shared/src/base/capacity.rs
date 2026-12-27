//! SceneMain.onProductionTouch0x88949: reserved resources, then depot/tent prompt.
use crate::{
    Scene, interface,
    production::{Command, State},
};
#[derive(Debug)]
pub struct Prompt {
    pub building: u32,
    pub offer: bool,
    pub text: String,
    pub partial: Option<PartialCollection>,
}
/// Exact terms offered for one ready shift. The authoritative state recomputes
/// this quote on confirmation, including the space reserved by pending gathers.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartialCollection {
    pub uid: String,
    pub recipe: u32,
    pub started: i64,
    pub total: i64,
    pub amount: i64,
    pub fuel: bool,
}
impl State {
    pub fn collection_capacity_prompt(&self, scene: &Scene, uid: &str, now: i64) -> Option<Prompt> {
        if self.gathering(uid)
            || self.repair_pending(scene, uid)
            || !crate::world_markers::is_ready(scene, self, uid, now)
        {
            return None;
        }
        let (id, partial) = self.collection_limit(scene, uid)?;
        let b = scene.construction.as_ref()?.buildings.get(&id)?;
        // Original isTopQuantityBuild checks the absolute level35 maximum,
        // not today's wallet; the shop handles level/access restrictions.
        let offer = self.building_count(id) < b.max_count(crate::tuning::BUILDING_LIMIT_LEVEL);
        let key = match (id, offer) {
            (1003, true) => "#you_need_supply_depot",
            (1003, false) => "#no_more_barracks",
            (_, true) => "#need_depot",
            _ => "#no_more_supplies",
        };
        Some(Prompt {
            building: id,
            partial,
            offer,
            text: interface::lang(scene, key, "").into(),
        })
    }

    /// Check the full order against the current base, including deliveries in
    /// flight. The marker may precompute this before the order finishes.
    pub(crate) fn collection_limit(
        &self,
        scene: &Scene,
        uid: &str,
    ) -> Option<(u32, Option<PartialCollection>)> {
        let mut target = None;
        if let Some(Command::Collect { .. }) = self.workshop_command(scene, uid, 0) {
            let c = scene.workshop.as_ref()?;
            let r = self.workshop_choice(scene, uid, 0)?;
            if r.unit() {
                let (used, max) = self.population(scene);
                let need = self.upgraded_stat(
                    scene,
                    r.output,
                    "population",
                    *c.population.get(&r.output)?,
                );
                if need > 0 && used + need > max {
                    target = Some(1003)
                }
            }
        }
        let mut partial = None;
        let c = scene.economy.as_ref()?;
        if let Some(Command::Collect {
            recipe, started, ..
        }) = self.command(c, uid, 0)
        {
            let r = self
                .order_terms(uid, recipe, started, u64::MAX)
                .ok()?
                .resource(recipe)
                .ok()?;
            let e = self.entities.get(uid)?;
            let reserved = self.reserved_gather_resources(scene).ok()?;
            for key in ["fuel", "iron"] {
                let Some(output) = r.outputs.get(key) else {
                    continue;
                };
                if output.count <= 0 {
                    continue;
                }
                let space = self.capacity(c, key)
                    - self.resources[key]
                    - reserved.get(key).copied().unwrap_or(0);
                if output.count <= space {
                    continue;
                }
                target = Some(1016);
                // Only fixed single-resource shifts can give an exact loss quote.
                if space > 0
                    && matches!(
                        (crate::production::number(e, "type"), key),
                        (1007, "fuel") | (1010, "iron")
                    )
                    && output.probability == 100
                    && r.outputs.iter().all(|(k, o)| k == key || o.count == 0)
                {
                    partial = Some(PartialCollection {
                        uid: uid.to_owned(),
                        recipe,
                        started,
                        total: output.count,
                        amount: space,
                        fuel: key == "fuel",
                    });
                }
                break;
            }
        }
        Some((target?, partial))
    }
}
