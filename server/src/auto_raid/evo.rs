use super::*;
use warzone_app_client::{
    battle::{CollisionCell, Config, GRID, OFFSET, RaidAttackModel, Unit},
    save::digest,
};

pub(super) const FAMILY: &str = "attack-evo18-p3-v9";
pub(super) const NAME: &str = "attack-evo18-p3-v9-hyena-v1";
pub(super) const CLASSIC: &str = "attack-evo18-p3-v9-classic";

pub(super) const SPATIAL: &str = "attack-spatial-707-v1";

pub(super) fn load() -> anyhow::Result<Model> {
    load_evo(NAME, Some(hyena()?))
}

pub(super) fn load_spatial() -> anyhow::Result<Model> {
    load_evo(SPATIAL, Some(hyena()?))
}

fn hyena() -> anyhow::Result<&'static [u8]> {
    let hyena = include_bytes!("../../models/attack-evo18-p3-v9/hyena-v1.json");
    anyhow::ensure!(
        digest(hyena) == "0d8eabd58deef2537d01da0fe620175dfd7edd0388215ba54afe0fd25d9c8774",
        "Unexpected Hyena movement checkpoint"
    );
    Ok(hyena)
}

pub(super) fn load_classic() -> anyhow::Result<Model> {
    load_evo(CLASSIC, None)
}

fn load_evo(name: &'static str, hyena: Option<&'static [u8]>) -> anyhow::Result<Model> {
    let policy = include_bytes!("../../models/attack-evo18-p3-v9/player.actor.json");
    let value = include_bytes!("../../models/attack-evo18-p3-v9/player.actor.leaf");
    anyhow::ensure!(
        digest(policy) == "f3fc5c5fb6ac2971670e3aa68190d41d0c747f33824012057fde3cbf47bfbd96"
            && digest(value) == "45c749e7a4ccd9d3c214262d3093503d183de68383061de674dd3afc9db7f254",
        "Unexpected Evo18 attack checkpoint pair"
    );
    let mut model = RaidAttackModel::from_checkpoints(policy, value).map_err(anyhow::Error::msg)?;
    if name == SPATIAL {
        model = model.with_spatial_opening().map_err(anyhow::Error::msg)?;
    }
    Ok(Arc::new(Evo { name, model, hyena }))
}

struct Evo {
    name: &'static str,
    model: RaidAttackModel,
    hyena: Option<&'static [u8]>,
}

impl Attacker for Evo {
    fn name(&self) -> &'static str {
        self.name
    }

    fn session(&self, scene: &Scene) -> Result<RaidAttackSession> {
        let session = RaidAttackSession::new(scene).map_err(Error::internal)?;
        match self.hyena {
            Some(weights) => session.with_hyena_policy(weights).map_err(Error::internal),
            None => Ok(session),
        }
    }

    fn decide(
        &self,
        scene: &Scene,
        state: &State,
        session: &mut RaidAttackSession,
        deadline: Instant,
    ) -> Result<Command> {
        let c = scene.combat.as_ref().unwrap();
        let battle = &state.mission.as_ref().unwrap().battle;
        if battle.phase == "placement" {
            return landing(battle, c);
        }
        session
            .decide(&self.model, battle, deadline)
            .map_err(Error::internal)
    }
}

// Archived attacks were trained on deployed armies. Use the bot's own
// roster and legal descent zone before handing combat to the checkpoint.
fn landing(battle: &Battle, c: &Config) -> Result<Command> {
    let arena = battle
        .pvp
        .as_ref()
        .ok_or_else(|| Error::bad("Expected PvP battle"))?;
    let has_loot = |u: &Unit| {
        arena
            .loot
            .iter()
            .any(|l| l.uid == u.uid && l.contents != l.stolen)
    };
    let priority = |u: &Unit| {
        (
            u.id == 1000,
            has_loot(u),
            u.attack > 0,
            u.kind == "building",
            -u.hp,
        )
    };
    let targets = battle
        .units
        .iter()
        .filter(|u| u.hp > 0 && !u.damaged && u.player_target());
    let Some(objective) = targets.clone().max_by_key(|u| priority(u)) else {
        return Err(Error::bad("No attack target"));
    };
    deploy(battle, c, objective)
}

fn deploy(battle: &Battle, c: &Config, objective: &Unit) -> Result<Command> {
    let next = battle
        .roster
        .iter()
        .map(|u| u.type_id)
        .filter(|&id| battle.available(id) > 0)
        .max_by_key(|id| {
            let def = &c.defs[id];
            (def.distance, def.attack)
        });
    if let Some(id) = next {
        let map = battle.collisions(c);
        let point = c.missions[RAID]
            .zones
            .iter()
            .filter(|z| z.kind == 2)
            .flat_map(|z| (z.x..z.x + z.w).flat_map(move |x| (z.y..z.y + z.h).map(move |y| [x, y])))
            .map(|cell| cell.map(|v| v + OFFSET))
            .filter(|&[x, y]| {
                (1..GRID - 1).contains(&x)
                    && (1..GRID - 1).contains(&y)
                    && map[(x * GRID + y) as usize] == CollisionCell::Free
            })
            .min_by_key(|&cell| battle.raid_landing_key(id, c.defs[&id].distance, objective, cell));
        if let Some(point) = point {
            return Ok(Command::Place(point.map(|v| v - OFFSET), id));
        }
    }
    if battle.units.iter().any(|u| u.own) {
        Ok(Command::Start)
    } else {
        Err(Error::bad("У бота нет места для высадки"))
    }
}
