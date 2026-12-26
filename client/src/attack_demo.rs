//! Opt-in desktop demonstrations. Never serialize the profile or its receipts.

use serde::Serialize;
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::Path,
};
use warzone_app_client::{
    Scene,
    battle::{Battle, LabScenario, Mission, VisualEvent},
    mission::{Command, Session},
    online::RAID,
};

#[derive(Serialize)]
struct Start {
    mission: Mission,
    scenario: String,
    simulations: usize,
}

#[derive(Serialize)]
struct Order<'a> {
    format: &'static str,
    index: usize,
    scripted: bool,
    kind: &'static str,
    command: &'a Command,
    energy_delta: i32,
    before: &'a Battle,
    after: &'a Battle,
    events: &'a [VisualEvent],
    #[serde(flatten)]
    start: Option<&'a Start>,
}

pub struct Recorder {
    file: Option<File>,
    index: usize,
    session: String,
    scripted: bool,
    start: Start,
}

fn snapshot(battle: &Battle) -> Battle {
    let mut copy = battle.clone();
    copy.clear_pvp_playtest_history();
    copy.log.clear();
    // Keep distinct copies of the same troop identifiable without exporting
    // inventory keys. Commands refer to the public battle IDs (player_N).
    for (i, slot) in copy.roster.iter_mut().enumerate() {
        slot.uid = format!("troop_{}", i + 1);
    }
    for unit in &mut copy.units {
        if let Some(id) = &unit.profile {
            unit.profile = battle
                .roster
                .iter()
                .position(|slot| &slot.uid == id)
                .map(|i| copy.roster[i].uid.clone());
        }
    }
    copy
}

fn kind(command: &Command, maneuver: bool) -> Option<&'static str> {
    Some(match command {
        Command::Place(..) | Command::Unplace(_) | Command::Reposition(..) => "placement",
        Command::Start => "start",
        Command::Attack(..) | Command::AttackAll(_) | Command::AttackFrom(..) => "fire",
        Command::Move(..) if maneuver => "free_move",
        Command::Move(..) => "move",
        Command::Skip if maneuver => "free_skip",
        Command::Skip => "skip",
        Command::FinishPvp
        | Command::Surrender
        | Command::Retreat
        | Command::PvpTimeout
        | Command::PvpDialogue
        | Command::RefillEnergy
        | Command::AdvanceDialogue => "other",
        _ => return None,
    })
}

impl Recorder {
    pub fn open(
        path: &Path,
        scene: &Scene,
        session: &Session,
        scenario: LabScenario,
        simulations: usize,
        scripted: bool,
    ) -> Option<Self> {
        if session.battle.mission != RAID || session.battle.phase != "placement" {
            return None;
        }
        let mut mission = (**scene.combat.as_ref()?.missions.get(RAID)?).clone();
        if let Some(opponent) = &mut mission.opponent {
            opponent.name.clear();
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(path).map_err(warn).ok()?;
        println!("Запись учебной атаки в {}", path.display());
        Some(Self {
            file: Some(file),
            index: 0,
            session: session.id.clone(),
            scripted,
            start: Start {
                mission,
                scenario: format!("{scenario:?}").to_ascii_lowercase(),
                simulations,
            },
        })
    }

    pub fn snapshot(&self, session: &Session) -> Option<Battle> {
        (self.file.is_some() && self.session == session.id && session.battle.mission == RAID)
            .then(|| snapshot(&session.battle))
    }

    pub fn committed(&mut self, before: Battle, command: &Command, next: Option<&Session>) {
        let Some(after) = next.and_then(|session| self.snapshot(session)) else {
            self.file = None;
            return;
        };
        let Some(kind) = kind(command, before.maneuvering().is_some()) else {
            return;
        };
        let row = Order {
            format: "warzone-attack-demo-v1",
            index: self.index,
            scripted: self.scripted,
            kind,
            command,
            energy_delta: after.energy - before.energy,
            before: &before,
            after: &after,
            events: &after.visuals,
            start: matches!(command, Command::Start).then_some(&self.start),
        };
        if let Some(file) = &mut self.file
            && let Err(error) = append(file, &row)
        {
            warn(error);
            self.file = None;
        }
        self.index += 1;
        if after.result.is_some() {
            self.file = None;
        }
    }
}

fn append(file: &mut File, row: &Order<'_>) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(row)?;
    bytes.push(b'\n');
    file.write_all(&bytes)
}

fn warn(error: io::Error) {
    eprintln!("Не удалось сохранить запись атаки. Игра продолжится без записи. {error}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use warzone_app_client::battle::ArmyUnit;

    #[test]
    fn classify_orders_without_merging_free_maneuvers_into_paid_turns() {
        let actor = "player_1".to_string();
        let target = "lab-3".to_string();
        let movement = Command::Move(actor.clone(), [47, 45]);
        assert_eq!(kind(&movement, false), Some("move"));
        assert_eq!(kind(&movement, true), Some("free_move"));
        assert_eq!(kind(&Command::Skip, false), Some("skip"));
        assert_eq!(kind(&Command::Skip, true), Some("free_skip"));
        for fire in [
            Command::Attack(actor.clone(), target.clone()),
            Command::AttackFrom(actor, target.clone(), [47, 45]),
            Command::AttackAll(target),
        ] {
            assert_eq!(kind(&fire, false), Some("fire"));
        }
        assert_eq!(kind(&Command::Return, false), None);
    }

    #[test]
    fn snapshots_keep_duplicate_troops_distinct_without_private_identifiers() {
        let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
        let roster = ["private-1", "private-2"]
            .into_iter()
            .map(|id| ArmyUnit {
                uid: id.to_string(),
                type_id: 2017,
            })
            .collect();
        let mut b = Battle::new(scene.combat.as_ref().unwrap(), "mission_1", roster).unwrap();
        b.log.push("private-log".into());
        b.units[0].profile = Some("private-2".into());
        b.units[1].profile = Some("private-1".into());
        let public = snapshot(&b);
        assert_eq!(public.units[0].profile.as_deref(), Some("troop_2"));
        assert_eq!(public.units[1].profile.as_deref(), Some("troop_1"));
        assert_eq!(public.units[0].uid, b.units[0].uid);
        assert_eq!(b.roster[0].uid, "private-1");
        assert!(!serde_json::to_string(&public).unwrap().contains("private-"));
    }
}
