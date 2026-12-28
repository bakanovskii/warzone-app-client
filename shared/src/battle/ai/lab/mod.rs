// Compiled into the native battle module so training uses the same move
// generator and resolution as a raid.
const LAB_ARMY: [u32; 4] = [2009, 2017, 2017, 2005];
const LAB_FEATURES: usize = 7;
const LAB_SEARCH: u32 = 2;
const LAB_COVER: u32 = 3;
const LAB_NEURAL: u32 = 4;
const LAB_TACTICS: u32 = 5;
const LAB_HEADQUARTERS_DEFENCE: u32 = 6;
const LAB_REFINEMENT: u32 = 7;
const LAB_COUNTERPLAY: u32 = 8;
const LAB_SELECTIVE_COUNTERPLAY: u32 = 9;
const LAB_ENDGAME: u32 = 10;
const LAB_PROTECT_INTERCEPTOR: u32 = 11;
const LAB_PROTECT_ARTILLERY_COUNTER: u32 = 12;
const LAB_PROTECT_EXISTING_COUNTER: u32 = 13;

// Movement needed to join a stationary volley. A selected melee attacker
// can charge instead, so that case uses Unit::attack_gap.
impl Unit {
    fn direct_fire_gap(&self, distance: i32) -> i32 {
        (distance - self.distance)
            .max(self.min_distance() - distance)
            .max(0)
    }

    fn volley_gap(&self, distance: i32) -> i32 {
        self.direct_fire_gap(distance)
            .min(self.attack_gap(distance))
    }
}

include!("ranker.rs");
include!("tactics.rs");
include!("refinement.rs");
include!("counterplay.rs");
include!("endgame.rs");

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    format: u32,
    pub epoch: u32,
    weights: [f64; LAB_FEATURES],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    network: Option<std::sync::Arc<LabNetwork>>,
    #[serde(skip)]
    branch_limit: Option<usize>,
}

impl Checkpoint {
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let checkpoint: Self = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if !(1..=LAB_PROTECT_EXISTING_COUNTER).contains(&checkpoint.format)
            || checkpoint.epoch == 0
            || checkpoint
                .weights
                .iter()
                .any(|w| !w.is_finite() || w.abs() > 100.)
            || checkpoint.format == LAB_NEURAL && checkpoint.network.is_none()
            || checkpoint.format < LAB_NEURAL && checkpoint.network.is_some()
            || checkpoint
                .network
                .as_ref()
                .is_some_and(|model| !model.valid())
        {
            return Err("Некорректная версия модели PvP".into());
        }
        Ok(checkpoint)
    }

    fn score(&self, row: &[f64; LAB_FEATURES]) -> f64 {
        self.weights.iter().zip(row).map(|(w, x)| w * x).sum()
    }

    pub fn set_branch_limit(&mut self, limit: usize) -> Result<(), String> {
        if self.format < LAB_SEARCH || limit == 0 {
            return Err("A positive branch limit requires a search checkpoint".into());
        }
        self.branch_limit = Some(limit);
        Ok(())
    }

    fn search_limit(&self) -> Option<usize> {
        self.branch_limit
            .or_else(|| self.network.as_ref().map(|network| network.branches))
    }
}

const LAB_BOARD: [i32; 4] = [53, 55, 34, 26];
const LAB_FULL_BASE: [i32; 4] = [32, 34, 74, 68];

fn lab_mission(
    scene: &crate::Scene,
    seed: usize,
    name: String,
    fog: [i32; 4],
) -> Result<Mission, String> {
    let combat = scene.combat.as_ref().ok_or("Missing combat data")?;
    let mut mission = (**combat
        .missions
        .get("pvptutorial_1")
        .ok_or("Missing PvP map")?)
    .clone();
    mission.mission = crate::online::RAID.into();
    mission.mission_id = crate::online::RAID_ID;
    mission.title = "Тренировочный рейд".into();
    mission.no_bonuses = true;
    mission.entities.clear();
    mission.obstacles.clear();
    mission.triggers.clear();
    mission.locked.clear();
    mission.zones = vec![Zone {
        name: "landing".into(),
        x: 43,
        y: 43,
        w: 6,
        h: 10,
        kind: 2,
    }];
    mission.fog = fog;
    mission.map_data.clear();
    let water = &scene.world.as_ref().ok_or("Missing base map")?.water;
    let [x, y, width, height] = fog;
    for x in x..x + width {
        for y in y..y + height {
            if water
                .get(x as usize)
                .and_then(|row| row.as_bytes().get(y as usize))
                == Some(&b'1')
            {
                mission.map_data.push([x, y, 7000]);
            }
        }
    }
    mission.opponent = Some(crate::online::Opponent {
        owned_plots: Default::default(),
        relocated_fields: Default::default(),
        lifetime_honor: None,
        name,
        level: 5,
        resources: [0; 3],
        recovery: None,
        loot_divisor: None,
        honor: [0; 4],
        upgraded_guards: Default::default(),
        inactive_buildings: vec![],
        unfinished_buildings: Default::default(),
        construction_stages: Default::default(),
    });
    let defenders = match seed % 4 {
        0 => [2011, 2017, 2017, 2005],
        1 => [2017, 2017, 2017, 2001],
        2 => [2009, 2009, 2005, 2005],
        _ => [2001, 2015, 2017, 2007],
    };
    let mut add = |id, x, y| {
        mission.entities.push(SeedEntity {
            uid: format!("lab-{}", mission.entities.len()),
            id,
            x: f64::from(x),
            y: f64::from(y),
            d: "nw".into(),
            fraction: "enemy".into(),
        });
    };
    add(1000, 55, 48);
    add(1003, 52, 44 + (seed / 4 % 2) as i32);
    add(1007, 52, 52 - (seed / 8 % 2) as i32);
    for (i, id) in defenders.into_iter().enumerate() {
        add(id, 50 + ((seed >> (i + 2)) % 2) as i32, 46 + i as i32 * 2);
    }
    Ok(mission)
}

fn lab_army(seed: usize) -> [u32; 4] {
    match seed % 3 {
        1 => [2017; 4],
        2 => [2011, 2007, 2005, 2015],
        _ => LAB_ARMY,
    }
}

pub fn configure_lab(
    scene: &mut crate::Scene,
    checkpoint: Option<Checkpoint>,
    scenario: LabScenario,
    objective: Option<LabObjective>,
) -> Result<String, String> {
    configure_lab_game(scene, checkpoint, None, scenario, objective)
}

pub fn configure_self_play_lab(
    scene: &mut crate::Scene,
    policy_path: &std::path::Path,
    value_path: &std::path::Path,
    simulations: usize,
    scenario: LabScenario,
    objective: Option<LabObjective>,
) -> Result<String, String> {
    let mut controller = LabSelfPlayController::load(policy_path, value_path, simulations)?;
    controller.puzzle = scenario.puzzle().map(|p| p.id.as_str());
    configure_lab_game(
        scene,
        None,
        Some(controller),
        scenario,
        objective
            .or(scenario.default_objective())
            .or(Some(LabObjective::Raid)),
    )
}

pub fn configure_pvp_playtest(
    scene: &mut crate::Scene,
    policy_path: &std::path::Path,
    value_path: &std::path::Path,
    simulations: usize,
) -> Result<(), String> {
    let controller = LabSelfPlayController::load(policy_path, value_path, simulations)?;
    let combat = scene.combat.as_mut().ok_or("Missing PvP combat pack")?;
    combat.lab_self_play = Some(std::sync::Arc::new(controller));
    combat.lab_objective = Some(LabObjective::Pvp);
    Ok(())
}

fn configure_lab_game(
    scene: &mut crate::Scene,
    checkpoint: Option<Checkpoint>,
    controller: Option<LabSelfPlayController>,
    scenario: LabScenario,
    objective: Option<LabObjective>,
) -> Result<String, String> {
    let (layout, seed, title) = scenario.setup();
    let duel = scenario == LabScenario::Duel;
    let puzzle = scenario.puzzle();
    if puzzle
        .zip(objective)
        .is_some_and(|(p, mode)| p.objective() != mode)
    {
        return Err("Цель учебной позиции задана её правилами".into());
    }
    let objective = objective.or(scenario.default_objective());
    let mut name = checkpoint.as_ref().map_or_else(
        || "PvP · Обычный ИИ".into(),
        |c| format!("PvP · Версия {} · Эпоха {}", c.format, c.epoch),
    );
    if let Some(model) = &controller {
        name = format!("PvP · PUCT{} · {}", model.simulations, model.policy.format);
    }
    if let Some(title) = title {
        name = format!("{name} · {title}");
    }
    if let Some(objective) = objective {
        name = format!("{name} · {}", objective.title());
    }
    let mut mission = lab_mission(scene, seed, name.clone(), LAB_BOARD)?;
    layout.apply(&mut mission);
    if let Some(puzzle) = puzzle {
        puzzle.arrange(&mut mission);
    }
    if duel {
        mission.entities.truncate(4);
    }
    if let Some(objective) = objective
        && puzzle.is_none()
    {
        objective.prepare(&mut mission);
    }
    if mission.entities.iter().any(|entity| entity.id == 3002) {
        let fences = &mut scene.world.as_mut().unwrap().fences;
        if !fences.contains_key(&3002) {
            // The arena's fence has combat data but no prepared sprite.
            // Reuse connected wire art for the same collision footprint.
            let wire = fences
                .get(&3001)
                .ok_or("Missing training fence art")?
                .clone();
            fences.insert(3002, wire);
        }
    }
    crate::online::install_raid(scene, mission)?;
    if let Some(interface) = &mut scene.interface {
        interface.symbols.remove("pvp_confirm");
    }
    let combat = scene.combat.as_mut().unwrap();
    combat.lab_checkpoint = checkpoint;
    combat.lab_self_play = controller.map(std::sync::Arc::new);
    combat.lab_objective = objective;
    combat.lab_roster_limit = duel.then_some(1);
    let army: Vec<_> = match puzzle {
        Some(p) => p.attack.iter().map(|u| u.0).collect(),
        None if duel => vec![2009; 4],
        None => lab_army(seed).to_vec(),
    };
    // Reuse the starter archives, adding practice troops only to the disposable profile.
    let catalog = &scene.world.as_ref().unwrap().catalog;
    let prepare = |entity: &mut crate::Entity, id| -> Result<(), String> {
        let unit = catalog.get(&id).ok_or("Missing training troop")?;
        entity.type_id = id;
        entity.name = unit.name.clone();
        entity.width = unit.width;
        entity.height = unit.height;
        entity.tracks = unit
            .variants
            .get(&entity.direction)
            .ok_or("Missing training troop facing")?
            .clone();
        entity.archived["type"] = id.into();
        entity.archived["isInBattle"] = false.into();
        Ok(())
    };
    let mut count = 0;
    let mut template = None;
    for (entity, &id) in scene
        .entities
        .iter_mut()
        .filter(|e| e.type_id == 2001)
        .zip(&army)
    {
        prepare(entity, id)?;
        template.get_or_insert_with(|| entity.clone());
        count += 1;
    }
    if count < army.len() {
        let template = template
            .filter(|_| puzzle.is_some())
            .ok_or("Missing starter troops in this asset pack")?;
        let mut profile = crate::production::State::seed(scene, String::new())?;
        let cells: Vec<_> = profile
            .owned_plots()?
            .into_iter()
            .flat_map(|[x, y]| {
                (6 * x..6 * x + 6).flat_map(move |x| (6 * y..6 * y + 6).map(move |y| [x, y]))
            })
            .collect();
        for (slot, &id) in army.iter().enumerate().skip(count) {
            let mut entity = template.clone();
            prepare(&mut entity, id)?;
            let placement = crate::world::PlacementCheck::new(&profile, scene);
            let [x, y] = cells
                .iter()
                .copied()
                .find(|&[x, y]| placement.check(id, "", x, y, entity.direction).is_ok())
                .ok_or("No space for the practice army in this asset pack")?;
            entity.uid = format!("puzzle-starter-{slot:04}");
            entity.x = f64::from(x);
            entity.y = f64::from(y);
            entity.archived["x"] = (x + OFFSET).into();
            entity.archived["y"] = (y + OFFSET).into();
            entity.archived["uid"] = entity.uid.clone().into();
            if profile
                .entities
                .insert(entity.uid.clone(), entity.archived.clone())
                .is_some()
            {
                return Err("Duplicate practice troop identity".into());
            }
            scene.entities.push(entity);
        }
    }
    Ok(name)
}

struct LabBranch {
    decision: Option<Decision>,
    position: Battle,
    features: [f64; LAB_FEATURES],
    hq_intercept: bool,
}

#[derive(Debug, Default)]
pub(crate) struct LabDecisionLog {
    rows: std::sync::Mutex<Vec<Value>>,
    sample_outcomes: bool,
}

struct LabScoredBranch {
    score: f64,
    tactical: Option<f64>,
    decision: Option<Decision>,
    features: [f64; LAB_FEATURES],
    context: Option<[f64; LAB_CONTEXT_INPUTS]>,
    position: Option<Battle>,
    outcome: Option<f64>,
}

impl Planner<'_> {
    fn lab_branches(
        &mut self,
        c: &Config,
        baseline: Option<Decision>,
        format: u32,
    ) -> Vec<LabBranch> {
        let search = format >= LAB_SEARCH;
        let tactics = format >= LAB_TACTICS;
        let hq_intercept = (format >= LAB_REFINEMENT)
            .then(|| self.lab_hq_intercept(format))
            .flatten();
        let mut options = vec![baseline];
        let mut add = |decision: Option<Decision>| {
            if !options
                .iter()
                .any(|old| old.as_ref().map(|d| &d.plan) == decision.as_ref().map(|d| &d.plan))
            {
                options.push(decision);
            }
        };
        add(None);
        let mut shots = self.attack_options(true);
        shots.sort_by_key(|shot| Reverse(shot.rank - 180 * i64::from(shot.risk)));
        let mut targets = BTreeSet::new();
        for shot in shots
            .iter()
            .filter(|shot| !tactics || targets.insert(shot.target))
            .take(4)
        {
            add(Some(DecisionReason::RankedAttack.select(shot.plan())));
        }
        if search {
            let (mut withdrawals, _) = self.withdrawals(&shots, self.outmatched());
            withdrawals.sort_by_key(|w| {
                let cover = self.screen_cover(w.guard, *w.route.last().unwrap());
                Reverse((w.useful, self.withdrawal_priority(w), cover))
            });
            for retreat in withdrawals.into_iter().take(3) {
                add(Some(
                    DecisionReason::RankedWithdrawal
                        .select(Plan::Move(retreat.guard, retreat.route)),
                ));
            }
            if let Some(plan) = self.counterpressure() {
                add(Some(DecisionReason::Counterpressure.select(plan)));
            }
        } else {
            for i in self.guards.clone() {
                let risk = self.danger(i, self.b.units[i].cell());
                if risk > 0
                    && let Some(route) = self.retreat(i, risk)
                {
                    add(Some(
                        DecisionReason::RankedWithdrawal.select(Plan::Move(i, route)),
                    ));
                    break;
                }
            }
        }
        if let Some(plan) = self.reinforce_guns().or_else(|| self.territory()) {
            add(Some(DecisionReason::ReinforceGuns.select(plan)));
        }
        if tactics {
            for plan in self.lab_armored_moves() {
                add(Some(DecisionReason::ArmoredAssault.select(plan)));
            }
        }
        if let Some(plan) = &hq_intercept {
            add(Some(
                DecisionReason::InterceptAtHeadquarters.select(plan.clone()),
            ));
        }
        if (format == LAB_COUNTERPLAY
            || (LAB_SELECTIVE_COUNTERPLAY..=LAB_ENDGAME).contains(&format)
                && self.guards.len() == 1)
            && let Some(plan) = self.lab_safe_reposition()
        {
            add(Some(DecisionReason::ReinforceGuns.select(plan)));
        }
        options
            .into_iter()
            .filter_map(|decision| {
                let support = match decision.as_ref().map(|d| &d.plan) {
                    Some(Plan::Attack(i, t, _)) => self.shooters(*i, *t),
                    _ => vec![],
                };
                let mut position = self.b.clone();
                position.queue_garrison_action(decision.clone(), support);
                position.execute(c).ok()?;
                let features = lab_features(self.b, &position, c);
                let hq_intercept = hq_intercept.as_ref().is_some_and(|plan| {
                    decision
                        .as_ref()
                        .is_some_and(|decision| &decision.plan == plan)
                });
                Some(LabBranch {
                    decision,
                    position,
                    features,
                    hq_intercept,
                })
            })
            .collect()
    }

    fn choose_checkpoint(
        &mut self,
        c: &Config,
        baseline: Option<Decision>,
        checkpoint: &Checkpoint,
    ) -> Option<Decision> {
        let search = checkpoint.format >= LAB_SEARCH;
        let cover = checkpoint.format >= LAB_COVER;
        let headquarters_under_fire = checkpoint.format >= LAB_HEADQUARTERS_DEFENCE
            && self.player_hits.iter().any(|&(_, target)| {
                let unit = &self.b.units[target];
                unit.id == 1000 && unit.hp > 0
            });
        let simulation = search.then(|| {
            let mut simulation = c.clone();
            simulation.lab_checkpoint = None;
            simulation.lab_rollout = true;
            simulation.lab_decisions = None;
            simulation
        });
        let candidates = self.lab_branches(c, baseline.clone(), checkpoint.format);
        let candidate_count = candidates.len();
        let playtest = (!c.lab_rollout)
            .then(|| std::env::var_os("WARZONE_AI_RECORD"))
            .flatten();
        let capture = c.lab_decisions.is_some() || playtest.is_some();
        let sample_outcomes = candidate_count > 1
            && self.b.energy.rem_euclid(4) == 1
            && c.lab_decisions
                .as_ref()
                .is_some_and(|log| log.sample_outcomes);
        let endgame = checkpoint.format == LAB_ENDGAME
            && (1..=2).contains(&self.guards.len())
            && (1..=2).contains(&self.own.len());
        let mut branches: Vec<_> = checkpoint
            .shortlist(self.b, candidates)
            .into_iter()
            .map(|branch| {
                let learned = checkpoint.score(&branch.features);
                let tactical = simulation.as_ref().map(|config| {
                    if checkpoint.format >= LAB_TACTICS {
                        let refinement = (checkpoint.format >= LAB_REFINEMENT)
                            .then(|| self.lab_refinement(&branch, checkpoint.format));
                        lab_tactical_value(
                            config,
                            self.b,
                            &branch.position,
                            headquarters_under_fire,
                            refinement.as_ref(),
                        )
                    } else {
                        lab_search_value(config, self.b, &branch.position, cover)
                    }
                });
                // The learned preference breaks close ties. Bound it so it
                // cannot erase a concrete advantage in the simulated trade.
                let score = tactical.map_or(learned, |value| {
                    value
                        + 0.005 * learned / (1. + learned.abs())
                        + checkpoint
                            .network
                            .as_ref()
                            .map_or(0., |model| model.outcome_adjustment(self.b, &branch, value))
                });
                let context = (capture && checkpoint.format >= LAB_COUNTERPLAY)
                    .then(|| lab_rank_context(self.b, &branch));
                let outcome = simulation
                    .as_ref()
                    .filter(|_| sample_outcomes)
                    .and_then(|config| lab_continuation_value(config, self.b, &branch.position));
                LabScoredBranch {
                    score,
                    tactical,
                    decision: branch.decision,
                    features: branch.features,
                    context,
                    position: endgame.then_some(branch.position),
                    outcome,
                }
            })
            .collect();
        let rank = |a: &LabScoredBranch, b: &LabScoredBranch| b.score.total_cmp(&a.score);
        branches.sort_by(rank);
        if endgame
            && branches.len() > 1
            && branches[0].score - branches[1].score <= 0.30
            && let Some(config) = simulation.as_ref()
            && let Some(opening) = branches[0]
                .position
                .as_ref()
                .and_then(|branch| lab_continuation_value(config, self.b, branch))
        {
            let leading = branches[0].score;
            for branch in branches.iter_mut().skip(1).take(2) {
                if leading - branch.score <= 0.30
                    && let Some(value) = branch
                        .position
                        .as_ref()
                        .and_then(|branch| lab_continuation_value(config, self.b, branch))
                {
                    let variation = (0.40 * (value - opening)).clamp(-0.60, 0.60);
                    branch.score += variation;
                    if let Some(tactical) = &mut branch.tactical {
                        *tactical += variation;
                    }
                }
            }
            branches.sort_by(rank);
        }
        if !c.lab_rollout && std::env::var("WARZONE_AI_TRACE").as_deref() == Ok("1") {
            let options: Vec<_> = branches.iter().take(3).map(|branch| {
                let move_info = match branch.decision.as_ref().map(|d| &d.plan) {
                    Some(Plan::Move(i, route)) => json!({"actor": self.b.units[*i].id, "from": self.b.units[*i].cell().map(|x| x - OFFSET), "to": route.last().map(|p| p.map(|x| x - OFFSET))}),
                    Some(Plan::Attack(i, t, route)) => json!({"actor": self.b.units[*i].id, "from": self.b.units[*i].cell().map(|x| x - OFFSET), "target": self.b.units[*t].cell().map(|x| x - OFFSET), "charge": route.as_ref().and_then(|r| r.last()).map(|p| p.map(|x| x - OFFSET))}),
                    None => json!({"hold": true}),
                };
                let mut item = json!({"score": branch.score, "move": move_info, "reason": branch.decision.as_ref().map(|d| format!("{:?}", d.reason))});
                if let Some(value) = branch.tactical {
                    item["lookahead"] = json!(value);
                }
                item
            }).collect();
            eprintln!(
                "ai_lab {}",
                json!({"turn": self.b.energy, "epoch": checkpoint.epoch, "options": options})
            );
        }
        if capture {
            let candidates: Vec<_> = branches
                .iter()
                .map(|branch| {
                    let mut row = json!({
                        "plan": branch.decision.as_ref().map(|decision| &decision.plan),
                        "score": branch.score,
                        "lookahead": branch.tactical,
                        "features": branch.features,
                        "reason": branch.decision.as_ref().map(|decision| format!("{:?}", decision.reason)),
                    });
                    if let Some(context) = branch.context {
                        row["rank_features"] = json!(context);
                    }
                    if let Some(outcome) = branch.outcome {
                        row["outcome_score"] = json!(outcome);
                    }
                    row
                })
                .collect();
            let mut record = json!({
                "turn": self.b.energy,
                "player_hits": self.player_hits,
                "candidates": candidates,
                "candidate_count": candidate_count,
                "branch_limit": checkpoint.search_limit(),
                "chosen_candidate": (!candidates.is_empty()).then_some(0),
            });
            if let Some(records) = &c.lab_decisions {
                record["units"] = json!(self.b.units);
                records
                    .rows
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(record);
            } else if let Some(path) = playtest {
                record["position"] = json!(self.b);
                record["format"] = "warzone-lab-playtest-v1".into();
                record["checkpoint"] = json!(checkpoint);
                record["mission"] = json!(c.missions.get(&self.b.mission));
                record["objective"] = json!(c.lab_objective);
                if let Err(error) = lab_append_playtest(std::path::Path::new(&path), &record) {
                    eprintln!("AI playtest position could not be saved: {error}");
                }
            }
        }
        branches
            .into_iter()
            .next()
            .map_or(baseline, |branch| branch.decision)
    }
}

fn lab_append_playtest(path: &std::path::Path, record: &Value) -> std::io::Result<()> {
    use std::io::Write;
    let mut line = serde_json::to_vec(record)?;
    line.push(b'\n');
    std::fs::OpenOptions::new()
        .append(true)
        .open(path)?
        .write_all(&line)
}

pub fn inspect_lab_position(
    scene: &crate::Scene,
    path: &std::path::Path,
    turn: i32,
    checkpoint: Option<&Checkpoint>,
    rollout_turns: usize,
    use_recorded_reply: bool,
) -> Result<Value, String> {
    use std::io::BufRead;
    if rollout_turns > 12 {
        return Err("Review at most 12 turns per continuation".into());
    }
    if use_recorded_reply && rollout_turns == 0 {
        return Err("A recorded reply requires --rollout".into());
    }
    let source = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let from_json = |error: serde_json::Error| error.to_string();
    let parse = |line: std::io::Result<String>| {
        serde_json::from_str::<Value>(&line.map_err(|error| error.to_string())?).map_err(from_json)
    };
    let mut lines = std::io::BufReader::new(source).lines().map(parse);
    while let Some(record) = lines.next() {
        let record = record?;
        if record["format"] != "warzone-lab-playtest-v1" || record["turn"] != turn {
            continue;
        }
        let battle: Battle =
            serde_json::from_value(record["position"].clone()).map_err(from_json)?;
        let mission: Mission =
            serde_json::from_value(record["mission"].clone()).map_err(from_json)?;
        let hits: Vec<(usize, usize)> =
            serde_json::from_value(record["player_hits"].clone()).map_err(from_json)?;
        if battle.energy != turn
            || battle.mission != mission.mission
            || hits
                .iter()
                .any(|&(i, j)| i >= battle.units.len() || j >= battle.units.len())
        {
            return Err("Invalid battle state in the playtest".into());
        }
        let stored: Checkpoint =
            serde_json::from_value(record["checkpoint"].clone()).map_err(from_json)?;
        let checkpoint = checkpoint.unwrap_or(&stored);
        let mut config = scene
            .combat
            .as_deref()
            .ok_or("Missing combat data")?
            .clone();
        config
            .missions
            .insert(battle.mission.clone(), mission.into());
        config.lab_rollout = true;
        config.lab_objective =
            serde_json::from_value(record["objective"].clone()).map_err(from_json)?;
        let decisions = std::sync::Arc::new(LabDecisionLog::default());
        config.lab_decisions = Some(decisions.clone());
        let map = battle.collisions(&config);
        let mut planner = Planner::new(&battle, &map, battle.own());
        planner.player_hits = hits;
        let base = planner.choose();
        planner.choose_checkpoint(&config, base, checkpoint);
        let replayed = decisions
            .rows
            .lock()
            .map_err(|error| error.to_string())?
            .pop();
        let mut recorded_reply = None;
        if use_recorded_reply
            && let Some(original) = record["candidates"]
                .as_array()
                .and_then(|rows| rows.first())
        {
            let plan = serde_json::from_value::<Option<Plan>>(original["plan"].clone())
                .map_err(from_json)?;
            let after_original = lab_apply_review_plan(&config, &battle, plan)?;
            for candidate in lines.by_ref() {
                let candidate = candidate?;
                if candidate["format"] == "warzone-lab-playtest-v1"
                    && candidate["turn"] == turn.saturating_add(1)
                {
                    recorded_reply =
                        lab_recorded_reply(&config, &after_original, &candidate, &stored)?;
                    break;
                }
            }
        }
        let continuations = if rollout_turns > 0 {
            let options = replayed
                .iter()
                .filter_map(|row| row["candidates"].as_array())
                .flat_map(|rows| rows.iter().take(3))
                .chain(
                    record["candidates"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .take(1),
                );
            let plans: Vec<_> = options
                .map(|row| {
                    serde_json::from_value::<Option<Plan>>(row["plan"].clone()).map_err(from_json)
                })
                .collect::<Result<_, _>>()?;
            Some(lab_compare_continuations(
                &config,
                &battle,
                checkpoint,
                plans,
                rollout_turns,
                recorded_reply,
            )?)
        } else {
            None
        };
        return Ok(json!({
            "checkpoint": checkpoint,
            "recorded": record["candidates"],
            "replayed": replayed,
            "continuations": continuations,
            "recorded_reply": recorded_reply,
        }));
    }
    Err(format!("Turn {turn} was not found in {}", path.display()))
}

fn lab_value(unit: &Unit) -> f64 {
    if unit.hp <= 0 {
        return 0.;
    }
    f64::from(unit.hp) + f64::from(unit.attack + unit.range()) * 0.75
}

fn lab_features(before: &Battle, after: &Battle, c: &Config) -> [f64; LAB_FEATURES] {
    let own = after.own();
    let map = after.collisions(c);
    let planner = Planner::new(after, &map, own.clone());
    let mut features = [0.; LAB_FEATURES];
    for (i, (old, unit)) in before.units.iter().zip(&after.units).enumerate() {
        let lost = (lab_value(old) - lab_value(unit)) / 16.;
        if old.own {
            features[0] += lost;
        } else if old.enemy {
            features[1] += lost;
        } else if old.kind == "building" {
            features[2] += lost;
        }
        if unit.hp <= 0 || unit.own {
            continue;
        }
        if unit.enemy || unit.kind == "building" {
            let risk = planner.incoming(i, unit.cell(), None).min(unit.hp);
            let column = if unit.enemy { 3 } else { 4 };
            features[column] = features[column].max(f64::from(risk) / 16.);
            if unit.enemy {
                features[5] += own
                    .iter()
                    .filter(|&&t| unit.direct_fire_at(unit.distance_to(&after.units[t])))
                    .count() as f64
                    / 8.;
            }
        }
    }
    // Occupying ground near a threat gives the trainer a way to distinguish
    // two non-firing moves with the same immediate material outcome.
    features[6] = planner
        .guards
        .iter()
        .filter_map(|&i| {
            own.iter()
                .map(|&t| after.units[i].attack_gap(after.units[i].distance_to(&after.units[t])))
                .min()
        })
        .map(|gap| 1. / (1. + f64::from(gap)))
        .sum::<f64>()
        / 4.;
    features
}

fn lab_outcome(before: &Battle, after: &Battle) -> f64 {
    let mut score = 0.;
    for (old, unit) in before.units.iter().zip(&after.units) {
        let lost = lab_value(old) - lab_value(unit);
        if old.own {
            score += lost;
        } else if old.enemy {
            score -= lost;
        } else if old.kind == "building" {
            score -= lost * if old.id == 1000 { 2. } else { 1. };
        }
    }
    score / 16.
}

fn lab_reply_to(b: &Battle, t: usize) -> Option<(i32, usize)> {
    let target = &b.units[t];
    if target.hp <= 0 || !target.player_target() {
        return None;
    }
    let (i, actor) = b
        .units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.own && u.hp > 0 && u.attack_at(u.distance_to(target)))
        .max_by_key(|(_, u)| u.damage_to(target))?;
    let support: i32 = b
        .units
        .iter()
        .enumerate()
        .filter(|(j, u)| *j != i && u.own && u.hp > 0 && u.direct_fire_at(u.distance_to(target)))
        .map(|(_, u)| u.damage_to(target))
        .sum();
    Some((support + actor.damage_to(target), i))
}

fn lab_replies(b: &Battle, cover: bool) -> Vec<(usize, usize)> {
    let mut replies = Vec::new();
    for (t, target) in b
        .units
        .iter()
        .enumerate()
        .filter(|(_, u)| u.hp > 0 && u.player_target())
    {
        if let Some((hit, i)) = lab_reply_to(b, t) {
            let lethal_gun = cover && ranged_unit(target) && hit >= target.hp;
            replies.push((
                Reverse((lethal_gun, hit + i32::from(target.id == 1000) * 2)),
                i,
                t,
            ));
        }
    }
    replies.sort();
    replies
        .into_iter()
        .take(3)
        .map(|(_, i, t)| (i, t))
        .collect()
}

fn lab_headquarters(b: &Battle) -> Option<&Unit> {
    b.units
        .iter()
        .find(|u| u.id == 1000 && u.hp > 0 && !u.damaged)
}

fn lab_headquarters_approaches(c: &Config, b: &Battle) -> Vec<(usize, [i32; 2])> {
    let hq = lab_headquarters(b);
    lab_approaches(c, b, |_| hq)
}

fn lab_garrison_approaches(c: &Config, b: &Battle) -> Vec<(usize, [i32; 2])> {
    let (guards, _) = b.attackers();
    lab_approaches(c, b, |unit| {
        guards
            .iter()
            .map(|&i| &b.units[i])
            .min_by_key(|target| unit.distance_to(target))
    })
}

fn lab_approaches<'a>(
    c: &Config,
    b: &Battle,
    target_for: impl Fn(&Unit) -> Option<&'a Unit>,
) -> Vec<(usize, [i32; 2])> {
    let mut attackers: Vec<_> = b
        .own()
        .into_iter()
        .filter(|&i| b.units[i].speed > 0 && b.units[i].attack > 0)
        .filter_map(|i| target_for(&b.units[i]).map(|target| (i, target)))
        .collect();
    if attackers.is_empty() {
        return vec![];
    }
    let map = b.collisions(c);
    attackers.sort_by_key(|&(i, target)| {
        let u = &b.units[i];
        (u.attack_gap(u.distance_to(target)), Reverse(u.attack))
    });
    attackers
        .into_iter()
        .take(2)
        .filter_map(|(i, target)| {
            let u = &b.units[i];
            let [x, y] = u.cell();
            let speed = u.speed.clamp(1, 32);
            let distance = u.distance_to(target);
            if u.direct_fire_at(distance) {
                return None;
            }
            let field = Field::new(&map, [x, y], u.heavy, speed as usize, |_| 0);
            let tile = ((x - speed).max(1)..=(x + speed).min(126))
                .flat_map(|x| ((y - speed).max(1)..=(y + speed).min(126)).map(move |y| [x, y]))
                .filter(|&p| {
                    Battle::free(&map, p) && field.steps[idx(p[0], p[1])] <= speed as usize
                })
                .filter(|&p| {
                    u.direct_fire_gap(target.distance_from(p)) < u.direct_fire_gap(distance)
                })
                .min_by_key(|&p| {
                    (
                        u.direct_fire_gap(target.distance_from(p)),
                        target.distance_from(p),
                        field.steps[idx(p[0], p[1])],
                        p,
                    )
                })?;
            Some((i, tile.map(|n| n - OFFSET)))
        })
        .collect()
}

fn lab_defensive_position(c: &Config, b: &Battle) -> f64 {
    let own = b.own();
    let map = b.collisions(c);
    let planner = Planner::new(b, &map, own);
    let mut counter = 0_f64;
    let mut pressure = 0_f64;
    let hq = lab_headquarters(b);
    for &t in &planner.own {
        let raider = &b.units[t];
        let mut can_be_stopped = false;
        for &i in &planner.guards {
            let guard = &b.units[i];
            // A one-shot threat matters if its gun lives through the reply.
            // Count it before an actual shot, so forcing the raider back has
            // value even in a branch where neither side loses health.
            if guard.direct_fire_at(guard.distance_to(raider))
                && guard.damage_to(raider) >= raider.hp
            {
                let injury = planner.incoming(i, guard.cell(), None);
                if injury < guard.hp {
                    counter = counter.max((lab_value(raider) - f64::from(injury) * 0.5) / 16.);
                    can_be_stopped = true;
                }
            }
        }
        if let Some(hq) = hq.filter(|_| !can_be_stopped) {
            let gap = raider.attack_gap(raider.distance_to(hq));
            pressure = pressure.max(f64::from(raider.attack) / (8. * (1. + f64::from(gap))));
        }
    }
    counter - pressure
}

fn lab_unanswered_gun_loss(branch: &Battle, reply: &Battle) -> f64 {
    branch
        .units
        .iter()
        .zip(&reply.units)
        .filter_map(|(old, new)| {
            if !old.enemy || !ranged_unit(old) || old.hp <= 0 || new.hp > 0 {
                return None;
            }
            let mut attackers = reply
                .visuals
                .iter()
                .filter_map(|event| {
                    let VisualEvent::Attack {
                        uid,
                        target,
                        damage,
                        ..
                    } = event
                    else {
                        return None;
                    };
                    (target == &old.uid && *damage > 0)
                        .then(|| branch.index(uid))
                        .flatten()
                        .filter(|&i| branch.units[i].own)
                })
                .peekable();
            (attackers.peek().is_some()
                && attackers.all(|i| reply.units[i].hp >= branch.units[i].hp))
            .then(|| lab_value(old) / 16.)
        })
        .sum()
}

fn lab_search_value(c: &Config, before: &Battle, branch: &Battle, cover: bool) -> f64 {
    let mut worst: Option<f64> = None;
    let mut consider = |reply: &Battle| {
        let exposed = if cover {
            lab_unanswered_gun_loss(branch, reply)
        } else {
            0.
        };
        let score = lab_outcome(before, reply) + lab_defensive_position(c, reply) - exposed;
        worst = Some(worst.map_or(score, |old| old.min(score)));
    };
    for (i, t) in lab_replies(branch, cover) {
        let mut reply = branch.clone();
        if reply.player_attack(c, i, t) == Ok(true) {
            consider(&reply);
        }
    }
    let approaches = if branch.units.iter().any(|unit| unit.id == 1000) {
        lab_headquarters_approaches(c, branch)
    } else {
        lab_garrison_approaches(c, branch)
    };
    for (i, destination) in approaches {
        let mut reply = branch.clone();
        if reply.player_move(c, i, destination) == Ok(true) {
            consider(&reply);
        }
    }
    let mut reply = branch.clone();
    if reply.skip(c) == Ok(true) {
        consider(&reply);
    }
    let position = lab_defensive_position(c, branch);
    worst.map_or_else(
        || lab_outcome(before, branch) + position,
        |value| value + position * 0.35,
    )
}

struct LabExample {
    features: [f64; LAB_FEATURES],
    label: f64,
}

fn lab_start(
    scene: &crate::Scene,
    seed: usize,
    checkpoint: Option<&Checkpoint>,
    layout: LabLayout,
    objective: LabObjective,
    suite: LabSuite,
    deployment_seed: Option<u64>,
) -> Result<(Config, Battle), String> {
    let mut config = scene
        .combat
        .as_deref()
        .ok_or("Missing combat data")?
        .clone();
    config.lab_checkpoint = checkpoint.cloned();
    config.lab_rollout = true;
    let fog = if suite == LabSuite::FullGarrison {
        LAB_FULL_BASE
    } else {
        LAB_BOARD
    };
    let mut mission = lab_mission(scene, seed, "Обучение".into(), fog)?;
    if objective == LabObjective::Pvp {
        // A live meeting with equal-level opponents and an honor stake of 100.
        mission.opponent.as_mut().unwrap().honor = [-100, 33, 67, 100];
    }
    layout.apply(&mut mission);
    let standard_army = lab_army(seed);
    let varied_army = if suite.varied_armies() {
        Some(
            layout
                .varied_army(&mut mission, seed, suite, &config.defs)
                .ok_or("Missing varied army positions")?,
        )
    } else {
        None
    };
    let army = varied_army.as_deref().unwrap_or(&standard_army);
    objective.prepare(&mut mission);
    if suite.restricts_battlefield() {
        if objective != LabObjective::Elimination {
            return Err("The small arena is configured for elimination".into());
        }
        LabLayout::restrict(&mut mission, [43, 43], [21, 14]);
    }
    config
        .missions
        .insert(crate::online::RAID.into(), mission.into());
    let roster = army
        .iter()
        .enumerate()
        .map(|(i, &type_id)| ArmyUnit {
            uid: format!("lab-player-{i}"),
            type_id,
        })
        .collect();
    let mut battle = Battle::new(&config, crate::online::RAID, roster)?;
    battle.initialize_pvp(&config, || Ok(13))?;
    let mut landing_cells = deployment_seed.map(|seed| {
        let mission = &config.missions[crate::online::RAID];
        let mut cells: Vec<_> = mission
            .zones
            .iter()
            .filter(|zone| zone.kind == 2)
            .flat_map(|zone| {
                (zone.x..zone.x + zone.w)
                    .flat_map(move |x| (zone.y..zone.y + zone.h).map(move |y| [x, y]))
            })
            .collect();
        let mut rng = SelfPlayRng(seed);
        for i in (1..cells.len()).rev() {
            let j = (rng.uniform() * (i + 1) as f64) as usize;
            cells.swap(i, j);
        }
        cells.into_iter()
    });
    for (i, &id) in army.iter().enumerate() {
        if let Some(cells) = &mut landing_cells {
            loop {
                let cell = cells
                    .next()
                    .ok_or("Not enough valid random landing cells")?;
                if battle.place(&config, cell, id)? {
                    break;
                }
            }
            continue;
        }
        let [x, y] = if varied_army.is_some() {
            let [x, y] = [[44, 44], [46, 46], [47, 44]][seed % 3];
            [x + (i % 2) as i32, y + (i / 2) as i32 * 2]
        } else {
            [
                45 + ((seed >> i) % 4) as i32,
                46 + ((seed / 3) % 2) as i32 + i as i32,
            ]
        };
        if !battle.place(&config, [x, y], id)? {
            return Err(format!("Invalid training landing at {x},{y}"));
        }
    }
    battle.start(&config)?;
    Ok((config, battle))
}

fn lab_attack(c: &Config, battle: &mut Battle, variation: usize) -> Result<bool, String> {
    for (i, t) in lab_replies(battle, true)
        .into_iter()
        .cycle()
        .skip(variation % 3)
        .take(3)
    {
        if battle.player_attack(c, i, t)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn lab_approach(c: &Config, battle: &mut Battle) -> Result<bool, String> {
    lab_approach_targets(c, battle, false)
}

fn lab_approach_targets(c: &Config, battle: &mut Battle, garrison: bool) -> Result<bool, String> {
    let approaches = if garrison {
        lab_garrison_approaches(c, battle)
    } else {
        lab_headquarters_approaches(c, battle)
    };
    for (i, destination) in approaches {
        if battle.player_move(c, i, destination)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn lab_training_case(scene: &crate::Scene, seed: usize) -> Result<Vec<Vec<LabExample>>, String> {
    let (config, mut battle) = lab_start(
        scene,
        seed,
        None,
        LabLayout::Open,
        LabObjective::Headquarters,
        LabSuite::Legacy,
        None,
    )?;
    let mut examples = Vec::new();
    for turn in 0..8 {
        if battle.result.is_some() {
            break;
        }
        let map = battle.collisions(&config);
        let mut planner = Planner::new(&battle, &map, battle.own());
        let baseline = planner.choose();
        let mut rows = Vec::new();
        for branch in planner.lab_branches(&config, baseline, LAB_COVER) {
            rows.push(LabExample {
                features: branch.features,
                label: lab_search_value(&config, &battle, &branch.position, true),
            });
        }
        if rows.len() > 1 {
            examples.push(rows);
        }
        if (seed + turn).is_multiple_of(3) && lab_approach(&config, &mut battle)? {
            continue;
        }
        if !lab_attack(&config, &mut battle, seed + turn)? {
            battle.skip(&config)?;
        }
    }
    Ok(examples)
}

include!("arena.rs");
include!("self_play.rs");
include!("hyena.rs");
include!("raid_attack.rs");
include!("raid_controller.rs");
include!("plan_search.rs");
include!("objective_guard.rs");
include!("raid_deep.rs");
include!("puzzles.rs");
#[cfg(test)]
mod puzzle_audit;
include!("duel.rs");
include!("pvp_value.rs");
include!("policy.rs");
include!("board_teacher.rs");
include!("course_selector.rs");
include!("reply_router.rs");

fn lab_metrics(cases: &[Vec<LabExample>], checkpoint: Option<&Checkpoint>) -> Value {
    let mut sum = 0.;
    let mut regret = 0.;
    for rows in cases {
        let best_label = rows
            .iter()
            .map(|r| r.label)
            .fold(f64::NEG_INFINITY, f64::max);
        let selected = checkpoint.map_or(&rows[0], |model| {
            rows.iter()
                .reduce(|best, row| {
                    if model.score(&row.features) > model.score(&best.features) {
                        row
                    } else {
                        best
                    }
                })
                .unwrap()
        });
        sum += selected.label;
        regret += best_label - selected.label;
    }
    let n = cases.len().max(1) as f64;
    json!({"epoch": checkpoint.map(|c| c.epoch), "mean_outcome": sum / n, "mean_regret": regret / n})
}

pub fn train_lab(scene: &crate::Scene, directory: &std::path::Path) -> Result<Value, String> {
    let mut train = Vec::new();
    let mut validation = Vec::new();
    for seed in 0..64 {
        let cases = lab_training_case(scene, seed)?;
        if seed % 5 == 4 {
            validation.extend(cases);
        } else {
            train.extend(cases);
        }
    }
    if train.is_empty() || validation.is_empty() {
        return Err("The training arena did not produce enough candidate moves".into());
    }
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let mut metrics = vec![lab_metrics(&validation, None)];
    let mut checkpoint = Checkpoint {
        format: LAB_COVER,
        epoch: 0,
        weights: [0.; LAB_FEATURES],
        network: None,
        branch_limit: None,
    };
    for epoch in 1..=32 {
        checkpoint.epoch = epoch;
        for rows in &train {
            for row in &rows[1..] {
                let first = &rows[0];
                let difference: [f64; LAB_FEATURES] =
                    std::array::from_fn(|i| row.features[i] - first.features[i]);
                let error =
                    (row.label - first.label - checkpoint.score(&difference)).clamp(-4., 4.);
                let step = 0.03 / (1. + f64::from(epoch) / 12.);
                for (w, x) in checkpoint.weights.iter_mut().zip(difference) {
                    *w += step * (error * x - 0.002 * *w);
                }
            }
        }
        if [1, 8, 32].contains(&epoch) {
            let bytes = serde_json::to_vec_pretty(&checkpoint).map_err(|e| e.to_string())?;
            std::fs::write(directory.join(format!("epoch-{epoch:02}.json")), bytes)
                .map_err(|e| e.to_string())?;
            metrics.push(lab_metrics(&validation, Some(&checkpoint)));
        }
    }
    let report = json!({
        "format": LAB_COVER,
        "training_positions": train.len(),
        "validation_positions": validation.len(),
        "metric": "Minimum outcome after a sampled shot, approach toward headquarters, or hold and the baseline response, with a penalty for losing a ranged guard without responding to its attackers. Checkpoint results here measure the learned ranking alone.",
        "checkpoints": metrics
    });
    std::fs::write(
        directory.join("report.json"),
        serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(report)
}

#[cfg(test)]
#[test]
fn practice_checkpoint_survives_the_localization_roundtrip() {
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let mut scene = crate::Scene::load(&pack).unwrap();
    let checkpoint = Checkpoint {
        format: 1,
        epoch: 8,
        weights: [1.; LAB_FEATURES],
        network: None,
        branch_limit: None,
    };
    configure_lab(&mut scene, Some(checkpoint), LabScenario::Standard, None).unwrap();
    scene.select_language(1).unwrap();
    let combat = scene.combat.as_ref().unwrap();
    assert_eq!(combat.lab_checkpoint.as_ref().unwrap().epoch, 8);
    let on_disk: Config = serde_json::from_value(serde_json::to_value(combat).unwrap()).unwrap();
    assert!(on_disk.lab_checkpoint.is_none());
}

include!("blockade.rs");
include!("attack_reply.rs");
