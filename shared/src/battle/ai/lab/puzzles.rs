// Map coordinates are in the same dry part of the raid terrain in both frontends.
const PUZZLE_ORIGIN: [i32; 2] = [47, 45];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LabPuzzleId(usize);

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct LabPuzzle {
    id: String,
    task: String,
    #[serde(default)]
    advanced: bool,
    difficulty: PuzzleDifficulty,
    family: String,
    series: Option<String>,
    source: Option<String>,
    #[serde(default = "puzzle_origin")]
    origin: [i32; 2],
    #[serde(default)]
    objective: Option<LabObjective>,
    size: [i32; 2],
    #[serde(default)]
    rocks: Vec<[i32; 2]>,
    side: SelfPlaySide,
    plies: Option<u8>,
    goal: PuzzleGoal,
    // Successive attacking moves relative to the named unit's current cell.
    // A blocked follow-up releases the attacker to choose any legal reply.
    #[serde(default)]
    attack_moves: Vec<(String, [i32; 2])>,
    #[serde(default)]
    stats: BTreeMap<String, PuzzleStats>,
    #[serde(default)]
    prove_endgame: bool,
    attack: Vec<PuzzleTroop>,
    defence: Vec<PuzzleTroop>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PuzzleDifficulty {
    Basic,
    Intermediate,
    Hard,
}

impl PuzzleDifficulty {
    fn key(self) -> &'static str {
        match self {
            Self::Basic => "basic",
            Self::Intermediate => "intermediate",
            Self::Hard => "hard",
        }
    }
}

#[derive(Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct PuzzleStats {
    health: Option<i32>,
    attack: Option<i32>,
    distance: Option<i32>,
    speed: Option<i32>,
    ability: Option<i32>,
    heavy: Option<bool>,
}

impl PuzzleStats {
    pub(super) fn profile(
        &self,
        (hp, atk, range, speed, ability, heavy): (i32, i32, i32, i32, i32, bool),
    ) -> (i32, i32, i32, i32, i32, bool) {
        (
            self.health.unwrap_or(hp),
            self.attack.unwrap_or(atk),
            self.distance.unwrap_or(range),
            self.speed.unwrap_or(speed),
            self.ability.unwrap_or(ability),
            self.heavy.unwrap_or(heavy),
        )
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct PuzzleTroop(u32, i32, i32, i32); // type, local x/y, starting HP

#[derive(Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PuzzleGoal {
    Win,
    Duel,
    AvoidDefeat,
    SafeFork([String; 3]),
    Remove(String),
    EliminateCount(usize),
    Survive(String),
    Untouched(String),
    Trade([String; 2]),
    Both([String; 2]),
    HitAndSurvive([String; 2]),
    HitAndUntouched([String; 2]),
    Opposition([String; 2]),         // Earlier, building-free curricula.
    BuildingOpposition([String; 3]), // guard, raider, protected building
    BuildingPressure([String; 3]),   // guard, raider, exposed building
    KillEitherAndSurvive([String; 3]),
    KillAndKeep([String; 3]),
    SetupFinisher([String; 3]),
    Perimeter([String; 2]),
    DenyFreeHit([String; 2]),
}

#[derive(Clone, Copy)]
enum PuzzleOutput<'a> {
    Exam,
    Dataset { format: &'a str, prove: bool },
    Prediction,
}

#[derive(Clone, Copy, Default)]
struct DuelVerdict {
    outcome: i8,
    plies: usize,
}

struct DuelSolution {
    ids: std::collections::HashMap<SelfPlayPosition, usize>,
    verdicts: Vec<DuelVerdict>,
}

impl DuelSolution {
    fn verdict(&self, position: &SelfPlayPosition) -> Result<DuelVerdict, String> {
        self.ids
            .get(position)
            .map(|&i| self.verdicts[i])
            .ok_or_else(|| "Position missing from the solved graph".into())
    }
}

fn puzzle_origin() -> [i32; 2] {
    PUZZLE_ORIGIN
}

static PUZZLE_CATALOG: std::sync::OnceLock<Vec<LabPuzzle>> = std::sync::OnceLock::new();

fn builtin_puzzles() -> Vec<LabPuzzle> {
    serde_json::from_str(include_str!(concat!(
        env!("WARZONE_REPO_ROOT"),
        "/training/tactical-puzzles.json"
    )))
    .expect("invalid embedded puzzle catalogue")
}

fn lab_puzzles() -> &'static [LabPuzzle] {
    PUZZLE_CATALOG.get_or_init(builtin_puzzles)
}

/// Load a local editor draft for this process only, before parsing the scenario.
pub fn load_lab_puzzle_file(path: &std::path::Path) -> Result<(), String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let draft: LabPuzzle = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    draft.validate_layout()?;
    let mut catalog = builtin_puzzles();
    catalog.retain(|p| p.id != draft.id);
    catalog.push(draft);
    PUZZLE_CATALOG
        .set(catalog)
        .map_err(|_| "Puzzle catalogue already loaded".to_string())
}

pub struct LabPuzzleStart {
    pub instruction: String,
    // The renderer consumes this starting state once to animate an automatic opening.
    pub before_opening: Option<crate::production::State>,
}

impl LabScenario {
    fn puzzle(self) -> Option<&'static LabPuzzle> {
        match self {
            Self::Puzzle(id) => Some(&lab_puzzles()[id.0]),
            _ => None,
        }
    }

    /// Opens on the same placed and wounded units as the headless exam.
    pub fn start_puzzle(
        self,
        scene: &crate::Scene,
        state: &mut crate::production::State,
        now: i64,
    ) -> Result<Option<LabPuzzleStart>, String> {
        let Some(p) = self.puzzle() else {
            return Ok(None);
        };
        let config = scene.combat.as_deref().ok_or("Missing combat data")?;
        let battle = &mut state.mission.as_mut().ok_or("Missing puzzle raid")?.battle;
        p.place(config, battle)?;
        *state = state
            .mission_apply(scene, &crate::mission::Command::Start, now)?
            .0;
        if config.lab_manual_defence {
            // The first attacker half-turn precedes manual input. In defence-to-move
            // exercises it is the same opening move used to construct the exam position.
            let opening = if p.side == SelfPlaySide::Defence && p.plies.is_some() {
                let board = &state.mission.as_ref().unwrap().battle;
                board.puzzle_action_command(p.opening_move(config, board)?)
            } else {
                state
                    .mission
                    .as_ref()
                    .unwrap()
                    .battle
                    .puzzle_command(config, SelfPlaySide::Attack)?
                    .ok_or("Missing puzzle controller")?
            };
            let notice = match &opening {
                crate::mission::Command::Move(uid, to) => {
                    let actor = state
                        .mission
                        .as_ref()
                        .unwrap()
                        .battle
                        .units
                        .iter()
                        .find(|u| u.uid == *uid)
                        .ok_or("Missing opening actor")?;
                    let [x, y] = actor.cell();
                    let [ox, oy] = p.origin;
                    format!(
                        "Первый ход атаки: ({}, {}) → ({}, {}).",
                        x - OFFSET - ox,
                        y - OFFSET - oy,
                        to[0] - ox,
                        to[1] - oy
                    )
                }
                crate::mission::Command::Skip => "Атака пропустила первый ход.".into(),
                _ => "Атакующий сделал первый ход.".into(),
            };
            let mut split_scene = scene.clone();
            let split = split_scene.combat.as_mut().unwrap();
            split.lab_manual_defence = false;
            split.lab_split_turns = true;
            let next = state
                .mission_apply_with_entropy(&split_scene, &opening, now, || Ok(13))?
                .0;
            return Ok(Some(LabPuzzleStart {
                before_opening: Some(std::mem::replace(state, next)),
                instruction: format!("{notice} Твой ход за оборону. {}", p.instructions(config)),
            }));
        }
        let (before_opening, instruction) = if p.side == SelfPlaySide::Defence && p.plies.is_some()
        {
            let board = &state.mission.as_ref().unwrap().battle;
            let opening = board.puzzle_action_command(p.opening_move(config, board)?);
            let next = state
                .mission_apply_with_entropy(scene, &opening, now, || Ok(13))?
                .0;
            (
                Some(std::mem::replace(state, next)),
                "ИИ сделал первый ход за гарнизон. Ты управляешь атакой.",
            )
        } else {
            (None, "Твой ход за атаку. F8 передаёт один ход модели.")
        };
        Ok(Some(LabPuzzleStart {
            instruction: format!("{} {instruction}", p.instructions(config)),
            before_opening,
        }))
    }
}

impl Config {
    fn lab_puzzle(&self) -> Option<&'static LabPuzzle> {
        let id = self.lab_self_play.as_ref()?.puzzle?;
        lab_puzzles().iter().find(|p| p.id == id)
    }

    pub(super) fn valid_puzzle_result(&self, board: &Battle, verdict: &str) -> bool {
        let Some(p) = self.lab_puzzle().filter(|p| p.plies.is_some()) else {
            return false;
        };
        if board.mission != crate::online::RAID || board.phase != "battle" {
            return false;
        }
        let attack_won = match verdict {
            "pass" => p.side == SelfPlaySide::Attack,
            "miss" => p.side == SelfPlaySide::Defence,
            "draw" if matches!(p.goal, PuzzleGoal::Duel) => false,
            _ => return false,
        };
        board.result.as_deref() == Some(if attack_won { "win" } else { "lose" })
    }

    pub(crate) fn bounded_puzzle(&self) -> bool {
        self.lab_puzzle().is_some_and(|p| p.plies.is_some())
    }

    pub(super) fn puzzle_stats(&self, slot: usize) -> Option<&PuzzleStats> {
        let p = self.lab_puzzle()?;
        if p.stats.is_empty() {
            return None;
        }
        p.stats
            .iter()
            .find_map(|(key, stats)| (p.index(key).ok() == Some(slot)).then_some(stats))
    }

    pub fn enable_puzzle_defence(&mut self) -> Result<(), String> {
        if !self
            .lab_self_play
            .as_ref()
            .is_some_and(|m| m.puzzle.is_some())
        {
            return Err("Ручная оборона доступна только в задаче с моделью self-play".into());
        }
        self.lab_manual_defence = true;
        Ok(())
    }
}

impl Battle {
    // Only selection uses this projection. Outcomes, collisions and guard actions
    // are always evaluated with the real factions and the defender move generator.
    pub fn puzzle_selection_view(&self, config: &Config) -> Option<Self> {
        if !config.lab_manual_defence {
            return None;
        }
        let mut view = self.clone();
        for u in &mut view.units {
            if u.kind == "unit" {
                std::mem::swap(&mut u.own, &mut u.enemy);
            } else {
                u.own = true;
            }
        }
        Some(view)
    }

    /// One ordinary player command, so the desktop shows the move and the garrison's reply.
    pub fn lab_puzzle_move(&self, c: &Config) -> Result<Option<crate::mission::Command>, String> {
        self.puzzle_command(
            c,
            if c.lab_manual_defence {
                SelfPlaySide::Defence
            } else {
                SelfPlaySide::Attack
            },
        )
    }

    fn puzzle_command(
        &self,
        c: &Config,
        side: SelfPlaySide,
    ) -> Result<Option<crate::mission::Command>, String> {
        let Some(model) = c.lab_self_play.as_ref().filter(|m| m.puzzle.is_some()) else {
            return Ok(None);
        };
        if self.phase != "battle" || self.result.is_some() {
            return Ok(None);
        }
        let mut config = c.clone();
        config.lab_split_turns = true;
        config.lab_rollout = true;

        if let Some(p) = c.lab_puzzle()
            && let Some(action) = p.scripted_move(&config, self, side)?
        {
            return Ok(Some(self.puzzle_action_command(action)));
        }
        let mut played = self.lab_played.clone().unwrap_or_default();
        let (action, visits) = model.select(&config, self, side, &mut played)?;
        eprintln!(
            "ai_lab {} puct={} action={action:?} visits={visits}",
            if side == SelfPlaySide::Attack {
                "attack"
            } else {
                "defence"
            },
            model.simulations
        );
        Ok(Some(self.puzzle_action_command(action)))
    }

    /// Demonstrate one proven first move of a bounded exercise in the
    /// currently controlled army. Use the exact proof used by the headless exam.
    pub fn lab_puzzle_solution(
        &self,
        c: &Config,
    ) -> Result<Option<crate::mission::Command>, String> {
        let Some(id) = c.lab_self_play.as_ref().and_then(|model| model.puzzle) else {
            return Ok(None);
        };
        let side = if c.lab_manual_defence {
            SelfPlaySide::Defence
        } else {
            SelfPlaySide::Attack
        };
        let puzzle = lab_puzzles()
            .iter()
            .find(|p| p.id == id)
            .ok_or("Неизвестная задача")?;
        let plies = puzzle
            .plies
            .ok_or("У свободного рейда нет решения с фиксированным сроком")?;
        if puzzle.side != side {
            return Err("Запусти задачу за сторону, указанную в её условии".into());
        }
        if self.energy != i32::from(side == SelfPlaySide::Defence)
            || self.phase != "battle"
            || self.result.is_some()
        {
            return Err("Решение можно показать с начальной позиции задачи".into());
        }
        let mut config = c.clone();
        config.lab_split_turns = true;
        config.lab_rollout = true;
        let mut objective = puzzle.clone();
        loop {
            let mut cache = PuzzleSolutions::default();
            for edge in self_play_candidates(&config, self, side) {
                if objective
                    .branch(&config, self, side, edge.action, plies - 1, &mut cache)?
                    .0
                {
                    return Ok(Some(self.puzzle_action_command(edge.action)));
                }
            }
            if !matches!(objective.goal, PuzzleGoal::Duel) {
                break;
            }
            objective.goal = PuzzleGoal::AvoidDefeat;
        }
        Err("За отведённое число ходов гарантированного решения нет".into())
    }

    fn puzzle_action_command(&self, action: SelfPlayAction) -> crate::mission::Command {
        use crate::mission::Command;
        let uid = |i: usize| self.units[i].uid.clone();
        match action {
            SelfPlayAction::Hold => Command::Skip,
            SelfPlayAction::Finish => Command::FinishPvp,
            SelfPlayAction::Move { actor, cell } => {
                Command::Move(uid(actor), cell.map(|n| n - OFFSET))
            }
            SelfPlayAction::Shot { actor, target } => Command::Attack(uid(actor), uid(target)),
            SelfPlayAction::Charge {
                actor,
                target,
                cell,
            } => Command::AttackFrom(uid(actor), uid(target), cell.map(|n| n - OFFSET)),
        }
    }

    pub(crate) fn puzzle_round(
        &mut self,
        c: &Config,
        cmd: &crate::mission::Command,
    ) -> Result<bool, String> {
        use crate::mission::Command;
        if self.result.is_some() || self.phase != "battle" {
            return Ok(false);
        }
        let side = if c.lab_manual_defence {
            SelfPlaySide::Defence
        } else {
            SelfPlaySide::Attack
        };
        let puzzle = c.lab_puzzle().filter(|p| p.plies.is_some());
        let mut split = c.clone();
        split.lab_rollout = true;
        split.lab_split_turns = true;
        let local = |cell: [i32; 2]| cell.map(|v| v - OFFSET);
        // For a plain target click, prefer the nearest legal charge landing.
        // The direction arrow sends AttackFrom and preserves the exact cell.
        let edges = self_play_candidates(&split, self, side);
        let action = edges
            .iter()
            .map(|e| e.action)
            .filter(|a| match (cmd, *a) {
                (Command::Skip, SelfPlayAction::Hold) => true,
                (Command::Move(uid, p), SelfPlayAction::Move { actor, cell }) => {
                    self.units[actor].uid == *uid && local(cell) == *p
                }
                (
                    Command::AttackFrom(uid, t, p),
                    SelfPlayAction::Charge {
                        actor,
                        target,
                        cell,
                    },
                ) => {
                    self.units[actor].uid == *uid
                        && self.units[target].uid == *t
                        && local(cell) == *p
                }
                (
                    Command::Attack(uid, t),
                    SelfPlayAction::Charge { actor, target, .. }
                    | SelfPlayAction::Shot { actor, target },
                ) => self.units[actor].uid == *uid && self.units[target].uid == *t,
                (
                    Command::AttackAll(t),
                    SelfPlayAction::Charge { target, .. } | SelfPlayAction::Shot { target, .. },
                ) => self.units[target].uid == *t && (!matches!(a, SelfPlayAction::Charge { actor, cell, .. } if *cell != self.units[*actor].cell()) || side == SelfPlaySide::Defence),
                _ => false,
            })
            .min_by_key(|a| match *a {
                SelfPlayAction::Charge { actor, cell, .. } => cheb(self.units[actor].cell(), cell),
                _ => 0,
            });
        let Some(action) = action else {
            return Ok(false);
        };
        if let Some(p) = puzzle
            && let Some(required) = p.scripted_move(&split, self, side)?
            && action != required
        {
            return Err("В этом упражнении задан заход атаки. Нажми F8 для этого хода.".into());
        }
        let key = self_play_position(self, side);
        self.lab_played
            .get_or_insert_with(Default::default)
            .record(key);
        let mut log = std::env::var_os("WARZONE_AI_RECORD").and_then(|path| {
            let model = c.lab_self_play.as_ref()?;
            Some((
                path,
                json!({
                    "format": if side == SelfPlaySide::Defence { "warzone-puzzle-manual-defence-v1" } else { "warzone-puzzle-manual-attack-v1" }, "side": side, "puzzle": model.puzzle,
                    "policy_path": model.policy_path, "value_path": model.value_path,
                    "simulations": model.simulations, "turn": self.energy,
                    "mission": c.missions.get(&self.mission), "objective": c.lab_objective,
                    "policy_format": model.policy.format, "history": self.lab_played,
                    "position": self, "selected": action
                }),
            ))
        });
        self.puzzle_half(&split, puzzle, side, action)?;
        let mut response = None;
        if self_play_terminal(self).is_none() && !c.lab_split_turns {
            let key = self_play_position(self, side.other());
            self.lab_played
                .get_or_insert_with(Default::default)
                .record(key);
            let model = c.lab_self_play.as_ref().ok_or("Missing puzzle model")?;
            let scripted = if let Some(p) = puzzle {
                p.scripted_move(&split, self, side.other())?
            } else {
                None
            };
            let (reply, visits) = if let Some(action) = scripted {
                (action, 0)
            } else {
                let mut played = self.lab_played.take().unwrap_or_default();
                if let Some(memory) = &mut played.raid
                    && side == SelfPlaySide::Attack
                {
                    memory.garrison.observe(self);
                }
                let selection = model.select(&split, self, side.other(), &mut played);
                self.lab_played = Some(played);
                selection?
            };
            if side == SelfPlaySide::Attack
                && let Some((_, record)) = &mut log
            {
                // Attacking playtests historically record the AI decision at the
                // defensive half-turn. Keep those logs usable for reanalysis.
                record["format"] = json!("warzone-self-play-playtest-v1");
                record["side"] = json!(side.other());
                record["turn"] = json!(self.energy);
                record["position"] = json!(self);
                record["history"] = json!(self.lab_played);
                record["human_action"] = json!(action);
                record["selected"] = json!(reply);
                record["visits"] = json!(visits);
            }
            let mut visuals = std::mem::take(&mut self.visuals);
            self.puzzle_half(&split, puzzle, side.other(), reply)?;
            visuals.append(&mut self.visuals);
            self.visuals = visuals;
            response = Some((reply, visits));
            eprintln!("ai_lab {:?} reply={reply:?} visits={visits}", side.other());
        }
        if let Some((path, mut record)) = log {
            record[if side == SelfPlaySide::Defence {
                "attack_reply"
            } else {
                "defence_reply"
            }] = json!(response.map(|(action, visits)| json!({"action":action, "visits":visits})));
            record["puzzle_result"] = json!(self.puzzle_result);
            if let Err(err) = lab_append_playtest(std::path::Path::new(&path), &record) {
                eprintln!("AI playtest: {err}");
            }
        }
        Ok(true)
    }

    fn puzzle_half(
        &mut self,
        c: &Config,
        puzzle: Option<&LabPuzzle>,
        side: SelfPlaySide,
        action: SelfPlayAction,
    ) -> Result<(), String> {
        // These goals compare the position on either side of an attacking action.
        let before = puzzle
            .filter(|p| {
                side == SelfPlaySide::Attack
                    && matches!(
                        p.goal,
                        PuzzleGoal::DenyFreeHit(_) | PuzzleGoal::BuildingPressure(_)
                    )
            })
            .map(|_| self.clone());
        self_play_apply(c, self, side, action)?;
        let Some(p) = puzzle else { return Ok(()) };
        let elapsed = 2 * self.energy
            - i32::from(side == SelfPlaySide::Attack)
            - i32::from(p.side == SelfPlaySide::Defence);
        if elapsed <= 0 {
            return Ok(());
        }
        let failed = !p.kept_protected_units(self)?
            || p.lost_on_move(c, before.as_ref().unwrap_or(self), self, side)?;
        let terminal = self_play_terminal(self);
        if failed || terminal.is_some() || elapsed >= i32::from(p.plies.unwrap()) {
            let draw = matches!(p.goal, PuzzleGoal::Duel) && terminal.is_none();
            let success = !failed && p.met(c, self)?;
            self.puzzle_result = Some(
                if draw {
                    "draw"
                } else if success {
                    "pass"
                } else {
                    "miss"
                }
                .into(),
            );
            // result is the mission envelope, always from the visitor's perspective.
            self.result = Some(
                if !draw && (success == (p.side == SelfPlaySide::Attack)) {
                    "win"
                } else {
                    "lose"
                }
                .into(),
            );
        }
        Ok(())
    }
}

type PuzzleSolutions =
    std::collections::HashMap<(u8, SelfPlayPosition), (bool, Vec<SelfPlayAction>)>;

// After a guard reply the raider shoots next. Use effective damage and
// remaining HP to decide whether the guard can win a stationary exchange.
fn holds_first_shot(guard: &Unit, raider: &Unit, gap: i32) -> bool {
    let hit = guard.damage_to(raider);
    let reply = raider.damage_to(guard);
    guard.attack_at(gap)
        && hit > 0
        && (reply <= 0 || (raider.hp - 1) / hit < (guard.hp - 1) / reply)
}

impl LabPuzzle {
    fn instructions(&self, config: &Config) -> String {
        if let PuzzleGoal::BuildingOpposition([_, _, target]) = &self.goal
            && let Some(building) = self.index(target).ok().and_then(|i| self.defence.get(i))
            && let Some(def) = config.defs.get(&building.0)
        {
            return format!("Цель обороны — {}. {}", def.alias, self.task);
        }
        self.task.clone()
    }

    fn validate_layout(&self) -> Result<(), String> {
        if self.origin.iter().zip(self.size).any(|(&origin, size)| {
            !(1..=GRID).contains(&size) || !(-OFFSET..=GRID - OFFSET - size).contains(&origin)
        }) {
            return Err(format!("{}: puzzle exceeds the map", self.id));
        }
        let on_board =
            |[x, y]: [i32; 2]| (0..self.size[0]).contains(&x) && (0..self.size[1]).contains(&y);
        if self.attack.is_empty()
            || self.defence.is_empty()
            || self
                .attack
                .iter()
                .chain(&self.defence)
                .any(|u| !on_board([u.1, u.2]))
            || self.rocks.iter().any(|&p| !on_board(p))
        {
            return Err(format!("{}: invalid starting formation", self.id));
        }
        if self.plies.is_some_and(|n| !(1..=7).contains(&n)) {
            return Err(format!("{}: puzzle horizon must be 1 to 7 plies", self.id));
        }
        for (actor, delta) in &self.attack_moves {
            if self.side != SelfPlaySide::Defence
                || self.plies.is_none()
                || self.index(actor)? < self.defence.len()
                || delta.iter().any(|n| n.unsigned_abs() >= GRID as u32)
            {
                return Err(format!("{}: invalid scripted attack", self.id));
            }
        }
        Ok(())
    }

    fn scripted_move(
        &self,
        config: &Config,
        board: &Battle,
        side: SelfPlaySide,
    ) -> Result<Option<SelfPlayAction>, String> {
        if side != SelfPlaySide::Attack {
            return Ok(None);
        }
        let Some((key, delta)) = self.attack_moves.get(board.energy as usize) else {
            return Ok(None);
        };
        let actor = self.index(key)?;
        let [x, y] = board.units[actor].cell();
        let action = SelfPlayAction::Move {
            actor,
            cell: [x + delta[0], y + delta[1]],
        };
        let legal = self_play_candidates(config, board, side)
            .iter()
            .any(|e| e.action == action);
        if !legal && board.energy == 0 {
            return Err(format!("{}: illegal opening move for {key}", self.id));
        }
        Ok(legal.then_some(action))
    }

    fn opening_move(&self, config: &Config, board: &Battle) -> Result<SelfPlayAction, String> {
        Ok(self
            .scripted_move(config, board, SelfPlaySide::Attack)?
            .unwrap_or(SelfPlayAction::Hold))
    }

    fn objective(&self) -> LabObjective {
        if let Some(objective) = self.objective {
            return objective;
        }
        if matches!(
            self.goal,
            PuzzleGoal::BuildingOpposition(_) | PuzzleGoal::BuildingPressure(_)
        ) || self.defence.iter().any(|u| u.0 == 1000)
        {
            LabObjective::Raid
        } else {
            LabObjective::Elimination
        }
    }

    fn arrange(&self, mission: &mut Mission) {
        let [w, h] = self.size;
        mission.fog = [self.origin[0] + OFFSET, self.origin[1] + OFFSET, w, h];
        mission.zones = vec![Zone {
            name: "landing".into(),
            x: self.origin[0],
            y: self.origin[1],
            w,
            h,
            kind: 2,
        }];
        mission.min_descent = self.attack.len();
        mission.obstacles = self
            .rocks
            .iter()
            .enumerate()
            .map(|(i, &[x, y])| SeedEntity {
                uid: format!("puzzle-rock-{i}"),
                id: 8000,
                x: f64::from(self.origin[0] + x),
                y: f64::from(self.origin[1] + y),
                d: "nw".into(),
                fraction: "neutral".into(),
            })
            .collect();
        mission.entities = self
            .defence
            .iter()
            .enumerate()
            .map(|(i, u)| SeedEntity {
                uid: format!("puzzle-d{i}"),
                id: u.0,
                x: f64::from(self.origin[0] + u.1),
                y: f64::from(self.origin[1] + u.2),
                d: "nw".into(),
                fraction: "enemy".into(),
            })
            .collect();
    }

    fn place(&self, config: &Config, board: &mut Battle) -> Result<(), String> {
        for u in &self.attack {
            if !board.place(config, [self.origin[0] + u.1, self.origin[1] + u.2], u.0)? {
                return Err(format!(
                    "{}: invalid starting cell or missing unit {}",
                    self.id, u.0
                ));
            }
        }
        if board.units.len() != self.defence.len() + self.attack.len() {
            return Err(format!("{}: unexpected units", self.id));
        }
        if let PuzzleGoal::BuildingOpposition([guard, raider, target])
        | PuzzleGoal::BuildingPressure([guard, raider, target]) = &self.goal
        {
            let expected_side = if matches!(self.goal, PuzzleGoal::BuildingPressure(_)) {
                SelfPlaySide::Attack
            } else {
                SelfPlaySide::Defence
            };
            let d = self.index(guard)?;
            let a = self.index(raider)?;
            let b = self.index(target)?;
            if self.side != expected_side
                || self.objective() == LabObjective::Elimination
                || d >= self.defence.len()
                || a < self.defence.len()
                || b >= self.defence.len()
                || board.units[d].kind != "unit"
                || board.units[a].kind != "unit"
                || board.units[b].kind != "building"
            {
                return Err(format!(
                    "{}: opposition requires a guard, a raider and a defended building",
                    self.id
                ));
            }
        }
        for (key, stats) in &self.stats {
            let unit = &mut board.units[self.index(key)?];
            let profile = stats.profile((
                unit.hp_max,
                unit.attack,
                unit.distance,
                unit.speed,
                unit.ability,
                unit.heavy,
            ));
            if !(1..=10000).contains(&profile.0)
                || !(0..=10000).contains(&profile.1)
                || !(0..=64).contains(&profile.2)
                || !(0..=64).contains(&profile.3)
            {
                return Err(format!("{}: invalid stats for {key}", self.id));
            }
            (
                unit.hp_max,
                unit.attack,
                unit.distance,
                unit.speed,
                unit.ability,
                unit.heavy,
            ) = profile;
        }
        for (unit, spec) in board
            .units
            .iter_mut()
            .zip(self.defence.iter().chain(&self.attack))
        {
            if unit.id != spec.0 || !(1..=unit.hp_max).contains(&spec.3) {
                return Err(format!("{}: invalid starting HP for {}", self.id, spec.0));
            }
            unit.hp = spec.3;
        }
        Ok(())
    }

    fn index(&self, key: &str) -> Result<usize, String> {
        let bad = || format!("{}: invalid goal unit {key}", self.id);
        let (team, n) = key.split_at_checked(1).ok_or_else(bad)?;
        let n: usize = n.parse().map_err(|_| bad())?;
        match team {
            "a" if n < self.attack.len() => Ok(self.defence.len() + n),
            "d" if n < self.defence.len() => Ok(n),
            _ => Err(bad()),
        }
    }

    fn start_hp(&self, key: &str) -> Result<i32, String> {
        self.index(key)
            .map(|i| self.defence.iter().chain(&self.attack).nth(i).unwrap().3)
    }

    // HP and destruction are monotone in these scenarios, which have no
    // reinforcement or healing triggers.
    fn kept_protected_units(&self, board: &Battle) -> Result<bool, String> {
        let hp = |key: &str| self.index(key).map(|i| board.units[i].hp);
        Ok(match &self.goal {
            PuzzleGoal::KillEitherAndSurvive([_, _, ally])
            | PuzzleGoal::HitAndSurvive([_, ally])
            | PuzzleGoal::Trade([_, ally])
            | PuzzleGoal::DenyFreeHit([ally, _])
            | PuzzleGoal::Survive(ally) => hp(ally)? > 0,
            PuzzleGoal::KillAndKeep([_, a, b])
            | PuzzleGoal::SetupFinisher([_, a, b])
            | PuzzleGoal::Both([a, b]) => hp(a)? > 0 && hp(b)? > 0,
            PuzzleGoal::Untouched(k)
            | PuzzleGoal::HitAndUntouched([_, k])
            | PuzzleGoal::BuildingPressure([_, k, _]) => hp(k)? == self.start_hp(k)?,
            PuzzleGoal::Opposition([guard, _]) => hp(guard)? > 0,
            PuzzleGoal::BuildingOpposition([guard, _, target]) => {
                let building = &board.units[self.index(target)?];
                hp(guard)? > 0 && !building.damaged && building.hp == self.start_hp(target)?
            }
            PuzzleGoal::Perimeter([a, b]) => {
                hp(a)? == self.start_hp(a)? && hp(b)? == self.start_hp(b)?
            }
            PuzzleGoal::Win
            | PuzzleGoal::Duel
            | PuzzleGoal::AvoidDefeat
            | PuzzleGoal::SafeFork(_)
            | PuzzleGoal::EliminateCount(_)
            | PuzzleGoal::Remove(_) => true,
        })
    }

    fn met(&self, config: &Config, board: &Battle) -> Result<bool, String> {
        let result = self_play_terminal(board);
        if result == Some(-self.side.sign()) {
            return Ok(false);
        }
        let hp = |key: &str| self.index(key).map(|i| board.units[i].hp);
        Ok(match &self.goal {
            PuzzleGoal::KillEitherAndSurvive([a, b, _]) => hp(a)? <= 0 || hp(b)? <= 0,
            PuzzleGoal::Remove(k)
            | PuzzleGoal::Trade([k, _])
            | PuzzleGoal::KillAndKeep([k, _, _]) => hp(k)? <= 0,
            // Historical frozen curricula use the one-hit HP threshold as their
            // explicit label. Current finish exercises require the actual kill.
            PuzzleGoal::SetupFinisher([enemy, finisher, _]) => {
                let target = &board.units[self.index(enemy)?];
                target.hp <= board.units[self.index(finisher)?].damage_to(target)
            }
            PuzzleGoal::HitAndSurvive([target, _]) | PuzzleGoal::HitAndUntouched([target, _]) => {
                hp(target)? < self.start_hp(target)?
            }
            PuzzleGoal::BuildingPressure([guard, _, building]) => {
                hp(guard)? < self.start_hp(guard)?
                    || hp(building)? < self.start_hp(building)?
                    || board.units[self.index(building)?].damaged
            }
            PuzzleGoal::EliminateCount(n) => {
                let enemies = if self.side == SelfPlaySide::Defence {
                    &board.units[self.defence.len()..]
                } else {
                    &board.units[..self.defence.len()]
                };
                enemies
                    .iter()
                    .filter(|u| u.kind == "unit" && u.hp <= 0)
                    .count()
                    >= *n
            }
            PuzzleGoal::SafeFork([actor, first, second]) => {
                let actor = self.index(actor)?;
                let targets = [self.index(first)?, self.index(second)?];
                let shots = self_play_action_candidates(config, board, self.side, false);
                targets.iter().all(|t| shots.iter().any(|e| matches!(e.action,
                    SelfPlayAction::Shot {actor: a, target} if a == actor && target == *t)))
                    && !self_play_action_candidates(config, board, self.side.other(), false).iter().any(|e|
                        matches!(e.action, SelfPlayAction::Shot {target,..} | SelfPlayAction::Charge {target,..} if target == actor))
            }
            PuzzleGoal::Win | PuzzleGoal::Duel => result == Some(self.side.sign()),
            _ => true,
        })
    }

    fn branch(
        &self,
        config: &Config,
        board: &Battle,
        side: SelfPlaySide,
        action: SelfPlayAction,
        remaining: u8,
        cache: &mut PuzzleSolutions,
    ) -> Result<(bool, Vec<SelfPlayAction>), String> {
        let mut after = board.clone();
        self_play_apply(config, &mut after, side, action)?;
        if self.lost_on_move(config, board, &after, side)? {
            return Ok((false, vec![]));
        }
        self.solve(config, &after, side.other(), remaining, cache)
    }

    fn building_opposition_breached(
        &self,
        config: &Config,
        after: &Battle,
        [guard, raider, target]: &[String; 3],
    ) -> Result<bool, String> {
        let guard_slot = self.index(guard)?;
        let raider_slot = self.index(raider)?;
        let building_slot = self.index(target)?;
        let defender = &after.units[guard_slot];
        let attacker = &after.units[raider_slot];
        if attacker.hp <= 0 {
            return Ok(false);
        }
        let building = &after.units[building_slot];
        // A raider already able to hit the protected footprint has breached
        // the screen, including on the last graded reply. Charge lanes obey obstacles.
        if attacker.attack_at(attacker.distance_to(building))
            && self_play_action_candidates(config, after, SelfPlaySide::Attack, false)
                .iter().any(|edge| matches!(edge.action,
                    SelfPlayAction::Shot {actor, target} | SelfPlayAction::Charge {actor, target, ..} if actor == raider_slot && target == building_slot))
        {
            return Ok(true);
        }
        let initial =
            |u: &PuzzleTroop| [self.origin[0] + OFFSET + u.1, self.origin[1] + OFFSET + u.2];
        let raider_start = initial(&self.attack[raider_slot - self.defence.len()]);
        let guard_start = initial(&self.defence[guard_slot]);
        let raider_cell = attacker.cell();
        let guard_cell = defender.cell();
        let target_cell = building.cell();
        let depth = usize::from(
            (target_cell[1] - raider_start[1]).abs() > (target_cell[0] - raider_start[0]).abs(),
        );
        let flank = 1 - depth;
        let direction = (target_cell[depth] - raider_start[depth]).signum();
        if (guard_cell[depth] - raider_cell[depth]) * direction <= 0 {
            return Ok(true);
        }
        let gap = defender.distance_to(attacker);
        if attacker.attack_at(gap) {
            return Ok(!holds_first_shot(defender, attacker, gap));
        }
        let mut mirror = guard_start;
        mirror[depth] -= raider_cell[depth] - raider_start[depth];
        mirror[flank] += raider_cell[flank] - raider_start[flank];
        // On an enemy withdrawal the guard can fall back as far as
        // the near face of the actual protected building.
        let near = if direction > 0 {
            target_cell[depth] - building.size()[depth] / 2 - 1
        } else {
            target_cell[depth] - building.size()[depth] / 2 + building.size()[depth]
        };
        if (mirror[depth] - near) * direction > 0 {
            mirror[depth] = near;
        }
        if !attacker.attack_at(cheb(mirror, raider_cell)) {
            return Ok(guard_cell != mirror);
        }
        Ok(guard_cell[flank] != mirror[flank] || attacker.attack_gap(gap) > defender.speed.max(1))
    }

    fn lost_on_move(
        &self,
        config: &Config,
        board: &Battle,
        after: &Battle,
        side: SelfPlaySide,
    ) -> Result<bool, String> {
        if let PuzzleGoal::BuildingPressure([guard, raider, building]) = &self.goal
            && side == SelfPlaySide::Attack
        {
            let guard = self.index(guard)?;
            let raider = self.index(raider)?;
            let building = self.index(building)?;
            let can_hit = |state: &Battle, side, actor, target| {
                self_play_action_candidates(config, state, side, false).iter().any(|e|
                    matches!(e.action, SelfPlayAction::Shot { actor: a, target: t }
                        | SelfPlayAction::Charge { actor: a, target: t, .. } if a == actor && t == target))
            };
            if !can_hit(board, side, raider, building) {
                // Enter a firing cell while both soldiers are out of each other's fire.
                return Ok(!can_hit(after, side, raider, building)
                    || can_hit(after, side, raider, guard)
                    || can_hit(after, side.other(), guard, raider));
            }
            if can_hit(board, side.other(), guard, raider) {
                let defender = &after.units[guard];
                let attacker = &after.units[raider];
                let guard_still_threatens =
                    defender.hp > 0 && can_hit(after, side.other(), guard, raider);
                return Ok(defender.hp >= board.units[guard].hp
                    || (guard_still_threatens
                        && !holds_first_shot(attacker, defender, attacker.distance_to(defender))));
            }
            return Ok(after.units[building].hp >= board.units[building].hp
                && !after.units[building].damaged);
        }
        if let PuzzleGoal::BuildingOpposition(slots) = &self.goal
            && side == SelfPlaySide::Defence
        {
            return self.building_opposition_breached(config, after, slots);
        }
        if let PuzzleGoal::Opposition([guard, raider]) = &self.goal
            && side == SelfPlaySide::Defence
        {
            let defender = &after.units[self.index(guard)?];
            let intruder = &after.units[self.index(raider)?];
            if intruder.hp <= 0 {
                return Ok(false);
            }
            let start = |key: &str| -> Result<[i32; 2], String> {
                let i = self.index(key)?;
                let u = self
                    .defence
                    .iter()
                    .chain(&self.attack)
                    .nth(i)
                    .ok_or("Missing opposition unit")?;
                Ok([u.1, u.2])
            };
            let a = start(raider)?;
            let d = start(guard)?;
            let attacker_starts_above = a[0] + a[1] < d[0] + d[1];
            let [ax, ay] = intruder.cell();
            let [dx, dy] = defender.cell();
            // Screen axes in the isometric view are x-y (lateral) and x+y (depth).
            if (dx + dy - ax - ay) * (if attacker_starts_above { 1 } else { -1 }) <= 0 {
                return Ok(true);
            }
            let gap = defender.distance_to(intruder);
            if intruder.attack_at(gap) {
                return Ok(!holds_first_shot(defender, intruder, gap));
            }
            // Reflect the visitor's displacement about the screen-horizontal
            // midline through the two starting cells. This leaves lateral
            // movement unchanged and reverses the change in depth.
            let [ox, oy] = self.origin.map(|n| n + OFFSET);
            let mirror = [ox + d[0] - (ay - oy - a[1]), oy + d[1] - (ax - ox - a[0])];
            if !intruder.attack_at(cheb(mirror, [ax, ay])) {
                return Ok([dx, dy] != mirror);
            }
            // In contact, stand on the same lane just outside first-shot range
            // when stepping onto the reflected cell would concede the initiative.
            return Ok(dx - dy != ax - ay || intruder.attack_gap(gap) > defender.speed.max(1));
        }
        if let PuzzleGoal::DenyFreeHit([hq, raider]) = &self.goal
            && side == SelfPlaySide::Attack
        {
            let hq = self.index(hq)?;
            let raider = self.index(raider)?;
            if after.units[hq].hp < board.units[hq].hp
                && !self_play_action_candidates(config, after, SelfPlaySide::Defence, false)
                    .iter().any(|e| matches!(e.action, SelfPlayAction::Shot {target,..} | SelfPlayAction::Charge{target,..} if target==raider))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Existential on our turn and universal on the opponent's. A returned line
    // illustrates the result; only the quantified test establishes the guarantee.
    fn solve(
        &self,
        config: &Config,
        board: &Battle,
        side: SelfPlaySide,
        left: u8,
        cache: &mut PuzzleSolutions,
    ) -> Result<(bool, Vec<SelfPlayAction>), String> {
        if !self.kept_protected_units(board)? {
            return Ok((false, vec![]));
        }
        if left == 0 || self_play_terminal(board).is_some() {
            return Ok((self.met(config, board)?, vec![]));
        }
        let key = (left, self_play_position(board, side));
        if let Some(result) = cache.get(&key) {
            return Ok(result.clone());
        }
        let want = side == self.side;
        let mut example = None;
        // On the final ply every quiet move has the same outcome as Hold:
        // these goals read HP and the result, with no movement triggers.
        let scripted = self.scripted_move(config, board, side)?;
        let movement = left > 1
            || scripted.is_some()
            || matches!(
                self.goal,
                PuzzleGoal::SafeFork(_)
                    | PuzzleGoal::Opposition(_)
                    | PuzzleGoal::BuildingOpposition(_)
                    | PuzzleGoal::BuildingPressure(_)
            );
        let mut edges = self_play_action_candidates(config, board, side, movement);
        if let Some(action) = scripted {
            edges.retain(|e| e.action == action);
        }
        if !movement {
            edges.push(SelfPlayEdge::new(SelfPlayAction::Hold, 0.));
        }
        // Try contact moves first. This is ordering only, with no visit budget or pruning of legal alternatives.
        edges.sort_by_key(|e| {
            matches!(e.action, SelfPlayAction::Move { .. } | SelfPlayAction::Hold)
        });
        for e in edges {
            let (ok, mut line) = self.branch(config, board, side, e.action, left - 1, cache)?;
            if ok == want || example.is_none() {
                line.insert(0, e.action);
                if ok == want {
                    let outcome = (ok, line);
                    cache.insert(key, outcome.clone());
                    return Ok(outcome);
                }
                example = Some(line);
            }
        }
        let outcome = (!want, example.ok_or("Empty puzzle action list")?);
        cache.insert(key, outcome.clone());
        Ok(outcome)
    }

    /// Retrograde W/D/L on the reachable graph. The only terminal event in this
    /// two-piece elimination game is a capture. An infinite legal line is a draw.
    fn solve_duel(&self, config: &Config, opening: &Battle) -> Result<DuelSolution, String> {
        use std::collections::{HashMap, VecDeque};
        if self.attack.len() != 1
            || self.defence.len() != 1
            || self.objective() != LabObjective::Elimination
            || !matches!(self.goal, PuzzleGoal::Duel)
            || self.size[0] * self.size[1] > 40
            || opening.units.iter().any(|u| u.kind != "unit" || u.hp <= 0)
        {
            return Err(format!(
                "{}: endgame proof needs a small elimination duel",
                self.id
            ));
        }
        let mut ids = HashMap::from([(self_play_position(opening, self.side), 0usize)]);
        let mut pending = VecDeque::from([(opening.clone(), self.side, 0usize)]);
        let mut parents = vec![Vec::new()];
        let mut unclassified = vec![0usize];
        let mut verdicts = vec![DuelVerdict::default()];
        let mut settled = VecDeque::new();
        while let Some((board, side, id)) = pending.pop_front() {
            if let Some(winner) = self_play_terminal(&board) {
                verdicts[id].outcome = if winner == side.sign() { 1 } else { -1 };
                settled.push_back(id);
                continue;
            }
            for edge in self_play_candidates(config, &board, side) {
                let mut after = board.clone();
                self_play_apply(config, &mut after, side, edge.action)?;
                let next_side = side.other();
                let key = self_play_position(&after, next_side);
                let next = if let Some(&n) = ids.get(&key) {
                    n
                } else {
                    let n = parents.len();
                    if n >= 50000 {
                        return Err("Endgame graph exceeds 50000 positions".into());
                    }
                    ids.insert(key, n);
                    parents.push(Vec::new());
                    unclassified.push(0);
                    verdicts.push(DuelVerdict::default());
                    after.log.clear();
                    after.visuals.clear();
                    pending.push_back((after, next_side, n));
                    n
                };
                parents[next].push(id);
                unclassified[id] += 1;
            }
        }
        while let Some(n) = settled.pop_front() {
            let child = verdicts[n];
            for &parent in &parents[n] {
                if verdicts[parent].outcome != 0 {
                    continue;
                }
                if child.outcome < 0 {
                    verdicts[parent] = DuelVerdict {
                        outcome: 1,
                        plies: child.plies + 1,
                    };
                } else {
                    unclassified[parent] -= 1;
                    if unclassified[parent] > 0 {
                        continue;
                    }
                    verdicts[parent] = DuelVerdict {
                        outcome: -1,
                        plies: child.plies + 1,
                    };
                }
                settled.push_back(parent);
            }
        }
        Ok(DuelSolution { ids, verdicts })
    }

    fn duel_endgame(&self, config: &Config, opening: &Battle) -> Result<Value, String> {
        let proof = self.solve_duel(config, opening)?;
        let verdict = proof.verdicts[0];
        let ideal = match verdict.outcome {
            1 => json!(self.side),
            -1 => json!(self.side.other()),
            _ => json!("draw"),
        };
        Ok(
            json!({"ideal":ideal, "positions":proof.ids.len(), "infinite_play":"draw",
            "forced_plies": (verdict.outcome != 0).then_some(verdict.plies)}),
        )
    }

    fn duel_training(
        &self,
        scene: &crate::Scene,
        policy: &LabSelfPlayPolicy,
        value: &LabSelfPlayValue,
        budget: usize,
        action_labels: bool,
    ) -> Result<Value, String> {
        if budget == 0 || !self.attack_moves.is_empty() {
            return Err("Endgame data needs positive simulations and an unscripted start".into());
        }
        let (config, mut board) = self.opening(scene)?;
        let solved = self.solve_duel(&config, &board)?;
        let mut history = BTreeMap::<SelfPlayPosition, u8>::new();
        let mut side = self.side;
        let mut rows = Vec::new();
        let mut result = None;
        for ply in 0..SELF_PLAY_PLY_LIMIT {
            let position = self_play_position(&board, side);
            let count = history.entry(position.clone()).or_default();
            *count += 1;
            if *count >= 3 {
                result = Some(0.);
                break;
            }
            let first_visit = *count == 1;
            let before = solved.verdict(&position)?;
            let action =
                self_play_model_choice(&config, &board, side, &mut history, policy, value, budget)?
                    .0;
            let record =
                first_visit && (before.outcome == 0 || before.plies + ply <= SELF_PLAY_PLY_LIMIT);
            let mut row = if record && action_labels {
                let mut edges = Vec::new();
                for edge in self_play_candidates(&config, &board, side) {
                    let mut after = board.clone();
                    self_play_apply(&config, &mut after, side, edge.action)?;
                    let verdict = solved.verdict(&self_play_position(&after, side.other()))?;
                    // A finite game can hit its turn limit before the proof.
                    // Skip the position if any branch is subject to that limit.
                    if verdict.outcome != 0 && verdict.plies + ply + 1 > SELF_PLAY_PLY_LIMIT {
                        edges.clear();
                        break;
                    }
                    edges.push((edge.action, -verdict.outcome));
                }
                if edges.iter().any(|(_, outcome)| *outcome != before.outcome) {
                    let position = SelfPlayPolicyPosition::new(&board, side);
                    let context = PolicyInputContext::new(&policy.format, &config, &position);
                    let inputs: Vec<_> = edges
                        .iter()
                        .map(|&(action, _)| {
                            context.with_features(&position, action, |x| x.to_vec())
                        })
                        .collect();
                    let outcomes: Vec<_> = edges.iter().map(|&(_, outcome)| outcome).collect();
                    Some(
                        json!({"side":side, "ply":ply, "inputs":inputs, "outcomes":outcomes,
                        "selected":edges.iter().position(|&(candidate, _)| candidate == action)}),
                    )
                } else {
                    None
                }
            } else {
                record.then(|| {
                    let features = self_play_value_features(&board, side).into_iter()
                        .chain(self_play_contact_features(&board, side)).collect::<Vec<_>>();
                    json!({"side":side, "ply":ply, "features":features,
                        "units":self_play_value_unit_rows(&board, side),
                        "geometry":self_play_geometry_features(&config, &board, side),
                        "exact":before.outcome, "forced_plies":(before.outcome != 0).then_some(before.plies),
                        "action":action})
                })
            };
            self_play_apply(&config, &mut board, side, action)?;
            side = side.other();
            if let Some(ref mut row) = row {
                let after = solved.verdict(&self_play_position(&board, side))?;
                row["action_outcome"] = json!(-after.outcome);
                row["optimal_tempo"] = json!(
                    -after.outcome == before.outcome
                        && (before.outcome == 0 || after.plies + 1 == before.plies)
                );
            }
            rows.extend(row);
            if let Some(winner) = self_play_terminal(&board) {
                result = Some(winner);
                break;
            }
            board.log.clear();
            board.visuals.clear();
        }
        // Keep a maximum of twelve unique positions spread through the actual rollout.
        let count = rows.len().min(12);
        let positions = (0..count)
            .map(|i| &rows[i * (rows.len() - 1) / count.saturating_sub(1).max(1)])
            .collect::<Vec<_>>();
        Ok(
            json!({"id": self.id, "format":"warzone-duel-labels-v1", "family":self.family,
            "size":self.size, "rocks":self.rocks, "teacher_attack_value":result,
            "graph_positions":solved.ids.len(), "positions":positions}),
        )
    }

    fn opening(&self, scene: &crate::Scene) -> Result<(Config, Battle), String> {
        self.validate_layout()?;
        let mut config = scene.combat.as_deref().ok_or("Missing combat")?.clone();
        let mut mission = lab_mission(scene, 0, self.id.clone(), LAB_BOARD)?;
        self.arrange(&mut mission);
        config
            .missions
            .insert(crate::online::RAID.into(), mission.into());
        config.lab_split_turns = true;
        config.lab_rollout = true;
        config.lab_objective = Some(self.objective());
        let roster = self
            .attack
            .iter()
            .enumerate()
            .map(|(i, u)| ArmyUnit {
                uid: format!("puzzle-a{i}"),
                type_id: u.0,
            })
            .collect();
        let mut board = Battle::new(&config, crate::online::RAID, roster)?;
        board.initialize_pvp(&config, || Ok(13))?;
        self.place(&config, &mut board)?;
        board.start(&config)?;
        Ok((config, board))
    }

    // Emit the positions where the pair must choose its second action, after
    // every legal defence reply to a proven first move.
    fn pair_followups(&self, scene: &crate::Scene) -> Result<Vec<Self>, String> {
        if self.side != SelfPlaySide::Attack
            || self.objective() != LabObjective::Elimination
            || !matches!(self.goal, PuzzleGoal::KillAndKeep(_))
            || self.attack.len() != 2
            || self.defence.len() != 1
        {
            return Err("Pair follow-ups require a two-on-one elimination puzzle".into());
        }
        let left = self
            .plies
            .filter(|&n| n > 2)
            .ok_or("Missing follow-up horizon")?
            - 2;
        let (config, board) = self.opening(scene)?;
        let mut cache = PuzzleSolutions::default();
        let mut followups = Vec::new();
        let [ox, oy] = self.origin.map(|p| p + OFFSET);
        for edge in self_play_candidates(&config, &board, self.side) {
            let (solved, _) = self.branch(
                &config,
                &board,
                self.side,
                edge.action,
                left + 1,
                &mut cache,
            )?;
            if !solved {
                continue;
            }
            let mut moved = board.clone();
            self_play_apply(&config, &mut moved, self.side, edge.action)?;
            if self_play_terminal(&moved).is_some() {
                continue;
            }
            for reply in self_play_candidates(&config, &moved, self.side.other()) {
                let mut after = moved.clone();
                self_play_apply(&config, &mut after, self.side.other(), reply.action)?;
                if self_play_terminal(&after).is_some() || !self.kept_protected_units(&after)? {
                    continue;
                }
                let mut puzzle = self.clone();
                puzzle.id = format!("{}/reply-{:03}", self.id, followups.len() + 1);
                puzzle.plies = Some(left);
                for (troop, unit) in puzzle
                    .defence
                    .iter_mut()
                    .chain(&mut puzzle.attack)
                    .zip(&after.units)
                {
                    let [x, y] = unit.cell();
                    *troop = PuzzleTroop(unit.id, x - ox, y - oy, unit.hp);
                }
                followups.push(puzzle);
            }
        }
        Ok(followups)
    }

    fn exam(
        &self,
        scene: &crate::Scene,
        policy: &LabSelfPlayPolicy,
        value: &LabSelfPlayValue,
        simulations: usize,
        output: PuzzleOutput,
    ) -> Result<Value, String> {
        let (config, mut board) = self.opening(scene)?;
        let mut history = BTreeMap::from([(self_play_position(&board, SelfPlaySide::Attack), 1)]);
        if self.side == SelfPlaySide::Defence {
            // A graded defensive exercise starts at a fixed position. In a full
            // raid the visiting army plays the same opening as in the attack view.
            let opening = if self.plies.is_some() {
                self.opening_move(&config, &board)?
            } else {
                self_play_model_choice(
                    &config,
                    &board,
                    SelfPlaySide::Attack,
                    &mut history,
                    policy,
                    value,
                    simulations,
                )?
                .0
            };
            self_play_apply(&config, &mut board, SelfPlaySide::Attack, opening)?;
            history.insert(self_play_position(&board, self.side), 1);
        }
        let edges = self_play_candidates(&config, &board, self.side);
        let probabilities = (simulations == 0 || matches!(output, PuzzleOutput::Dataset { .. }))
            .then(|| policy.probabilities(&config, &board, self.side, &edges));
        let (selected, visits) = if simulations == 0 {
            let index = probabilities
                .as_ref()
                .unwrap()
                .iter()
                .enumerate()
                .max_by(|(i, a), (j, b)| a.total_cmp(b).then(j.cmp(i)))
                .unwrap()
                .0;
            (edges[index].action, 0)
        } else {
            self_play_model_choice(
                &config,
                &board,
                self.side,
                &mut history,
                policy,
                value,
                simulations,
            )?
        };
        let units: Vec<_> = board.units.iter().map(|u| json!({"type":u.id,"cell":u.cell(),"hp":u.hp,"hp_max":u.hp_max,"range":u.distance,"speed":u.speed,"attack":u.attack,"ability":u.ability,"heavy":u.heavy})).collect();
        let mut report = json!({"id": self.id, "task":self.instructions(&config), "side":self.side, "objective": self.objective(), "advanced":self.advanced,"difficulty":self.difficulty,"family":self.family,"series":self.series,"source":self.source,
            "plies":self.plies, "selected": selected,"visits":visits,"units":units,"legal":edges.len()});
        if self.prove_endgame && matches!(output, PuzzleOutput::Exam) {
            report["endgame"] = self.duel_endgame(&config, &board)?;
        }
        if let PuzzleOutput::Dataset { format, .. } = output {
            let position = SelfPlayPolicyPosition::new(&board, self.side);
            let context = PolicyInputContext::new(format, &config, &position);
            report["actions"] = json!(edges.iter().map(|e| e.action).collect::<Vec<_>>());
            report["inputs"] = json!(
                edges
                    .iter()
                    .map(|e| { context.with_features(&position, e.action, |x| x.to_vec()) })
                    .collect::<Vec<_>>()
            );
            report["parent_prior"] = json!(probabilities);
        }
        let Some(plies) = self.plies else {
            report["status"] = json!("practice");
            report["ideal"] = Value::Null;
            return Ok(report);
        };
        if matches!(
            output,
            PuzzleOutput::Prediction | PuzzleOutput::Dataset { prove: false, .. }
        ) {
            return Ok(report);
        }
        let mut correct = Vec::new();
        let mut selected_line = Vec::new();
        let mut solution_line = Vec::new();
        let mut cache = PuzzleSolutions::default();
        for e in &edges {
            let (met, line) =
                self.branch(&config, &board, self.side, e.action, plies - 1, &mut cache)?;
            if met {
                if correct.is_empty() {
                    solution_line.push(e.action);
                    solution_line.extend_from_slice(&line);
                }
                correct.push(e.action);
            }
            if e.action == selected {
                selected_line = line;
            }
        }
        let mut ideal = if correct.is_empty() {
            self.side.other()
        } else {
            self.side
        };
        let mut draw = false;
        if correct.is_empty() && matches!(self.goal, PuzzleGoal::Duel) {
            let mut survival = self.clone();
            survival.goal = PuzzleGoal::AvoidDefeat;
            cache.clear();
            for e in &edges {
                let (ok, line) =
                    survival.branch(&config, &board, self.side, e.action, plies - 1, &mut cache)?;
                if ok {
                    if correct.is_empty() {
                        solution_line = vec![e.action];
                        solution_line.extend_from_slice(&line);
                    }
                    correct.push(e.action);
                }
                if e.action == selected {
                    selected_line = line;
                }
            }
            draw = !correct.is_empty();
            ideal = self.side.other();
        }
        report["ideal"] = if draw { json!("draw") } else { json!(ideal) };
        let status = if correct.is_empty() {
            "no_solution"
        } else if correct.contains(&selected) {
            "pass"
        } else {
            "miss"
        };
        if matches!(output, PuzzleOutput::Exam) && !correct.is_empty() {
            let mut opponent_goal = self.clone();
            if draw {
                opponent_goal.goal = PuzzleGoal::AvoidDefeat;
            }
            let mut side = self.side;
            let mut played = Vec::new();
            for left in (1..=plies).rev() {
                let action = if left == plies {
                    selected
                } else if side == self.side {
                    self_play_model_choice(
                        &config,
                        &board,
                        side,
                        &mut history,
                        policy,
                        value,
                        simulations,
                    )?
                    .0
                } else {
                    // Select a refutation if one exists. When several replies are
                    // minimax-equivalent, the solver's stable order breaks the tie.
                    opponent_goal
                        .solve(&config, &board, side, left, &mut cache)?
                        .1
                        .first()
                        .copied()
                        .ok_or("Missing opponent puzzle reply")?
                };
                played.push(action);
                board.puzzle_half(&config, Some(self), side, action)?;
                if board.puzzle_result.is_some() {
                    break;
                }
                side = side.other();
                let visits = history.entry(self_play_position(&board, side)).or_default();
                *visits = (*visits + 1).min(2);
            }
            report["played_result"] = json!(
                board
                    .puzzle_result
                    .as_deref()
                    .ok_or("Missing puzzle verdict")?
            );
            report["played_line"] = json!(played);
        }
        report["status"] = json!(status);
        report["correct"] = json!(correct);
        report["continuation"] = json!(selected_line);
        report["solution_line"] = json!(solution_line);
        Ok(report)
    }
}

pub fn exam_lab_puzzles(
    scene: &crate::Scene,
    id: &str,
    policy: &LabSelfPlayPolicy,
    value: &LabSelfPlayValue,
    simulations: usize,
) -> Result<Vec<Value>, String> {
    if simulations == 0 {
        return Err("Требуется положительный бюджет поиска".into());
    }
    let results: Vec<_> = lab_puzzles()
        .iter()
        .filter(|p| {
            id == "all" || id == "advanced" && p.advanced || p.difficulty.key() == id || p.id == id
        })
        .map(|p| p.exam(scene, policy, value, simulations, PuzzleOutput::Exam))
        .collect::<Result<_, _>>()?;
    if results.is_empty() {
        return Err(format!(
            "Неизвестная задача {id}. Список доступен через --ai-puzzle list"
        ));
    }
    Ok(results)
}

/// Evaluate tiny authored or generated scenarios without a renderer. A malformed
/// position gets a diagnostic on its own line so a batch can reject it explicitly.
pub fn stream_lab_puzzles(
    scene: &crate::Scene,
    policy: &LabSelfPlayPolicy,
    value: &LabSelfPlayValue,
    simulations: usize,
    input_format: &str,
    input: impl std::io::BufRead,
    mut output: impl std::io::Write,
) -> Result<(), String> {
    let mode = if input_format == "prediction" {
        PuzzleOutput::Prediction
    } else {
        let (format, prove) = input_format
            .strip_prefix("project:")
            .map_or((input_format, true), |f| (f, false));
        PuzzleOutput::Dataset { format, prove }
    };
    for line in input.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let puzzle: LabPuzzle = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        let row =
            if matches!(input_format, "endgame-data" | "endgame-policy") {
                puzzle
                    .duel_training(
                        scene,
                        policy,
                        value,
                        simulations,
                        input_format == "endgame-policy",
                    )
                    .unwrap_or_else(|error| json!({"id":puzzle.id, "error":error}))
            } else if input_format == "pair-followups" {
                match puzzle.pair_followups(scene) {
                    Ok(positions) => {
                        let followups: Vec<_> = positions.iter().map(|p| json!({
                        "id":p.id, "plies":p.plies, "attack":p.attack, "defence":p.defence
                    })).collect();
                        json!({"id":puzzle.id, "followups":followups})
                    }
                    Err(error) => json!({"id":puzzle.id, "error":error}),
                }
            } else {
                match puzzle.exam(scene, policy, value, simulations, mode) {
                    Ok(row) => row,
                    Err(error) => json!({"id":puzzle.id, "error":error}),
                }
            };
        writeln!(output, "{row}").map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn lab_puzzle_definitions(scene: &crate::Scene) -> Result<Value, String> {
    let config = scene.combat.as_ref().ok_or("Missing combat definitions")?;
    serde_json::to_value(&*config.defs).map_err(|e| e.to_string())
}
