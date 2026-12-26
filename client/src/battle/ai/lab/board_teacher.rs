use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as ProcessCommand, Stdio};

#[derive(Clone, Debug, Serialize)]
struct BoardTeacherInput {
    shape: [i32; 2],
    terrain: String,
    units: Vec<[f32; 17]>,
    globals: [f32; 9],
    actions: Vec<[i32; 5]>,
}

fn board_teacher_input(
    config: &Config,
    battle: &Battle,
    side: SelfPlaySide,
    actions: impl IntoIterator<Item = SelfPlayAction>,
) -> BoardTeacherInput {
    let [fx, fy, fw, fh] = config.missions[&battle.mission].fog;
    let (left, top) = (fx.clamp(0, GRID), fy.clamp(0, GRID));
    let (width, height) = (
        (fx + fw).clamp(left, GRID) - left,
        (fy + fh).clamp(top, GRID) - top,
    );
    let map = battle.collisions(config);
    let mut terrain = String::with_capacity((width * height) as usize);
    for y in top..top + height {
        for x in left..left + width {
            terrain.push(match map[idx(x, y)] {
                CollisionCell::Free => '0',
                CollisionCell::LightUnit(_) => '1',
                CollisionCell::Blocked(_) => '2',
            });
        }
    }
    let (raiders, defenders) = self_play_sides(battle, SelfPlaySide::Attack);
    let units = battle
        .units
        .iter()
        .enumerate()
        .map(|(i, u)| {
            let [x, y] = u.cell();
            let [w, h] = u.size();
            [
                (x - left) as f32,
                (y - top) as f32,
                w as f32 / 4.,
                h as f32 / 4.,
                u.hp.max(0) as f32 / 32.,
                u.hp_max as f32 / 32.,
                u.attack as f32 / 16.,
                u.distance as f32 / 8.,
                u.speed as f32 / 8.,
                u.ability as f32 / 16.,
                f32::from(u.heavy),
                f32::from(u.can_move_and_attack()),
                f32::from(raiders.contains(&i)),
                f32::from(defenders.contains(&i)),
                f32::from(crate::pvp::eligible(u)),
                f32::from(u.id == 1000),
                f32::from(u.hp > 0 && !u.pending),
            ]
        })
        .collect();
    let score = battle.pvp_score();
    let payouts = battle
        .pvp_honor_terms(config)
        .unwrap_or([-100, 33, 67, 100]);
    let scale = payouts
        .iter()
        .map(|p| p.unsigned_abs())
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    let globals = [
        f32::from(side == SelfPlaySide::Attack),
        battle.energy as f32 / 80.,
        score.map_or(0., |s| s.stars as f32 / 3.),
        score.map_or(0., |s| s.destroyed as f32 / s.total.max(1) as f32),
        battle
            .pvp
            .as_ref()
            .and_then(|p| p.destruction_percent)
            .unwrap_or(30) as f32
            / 100.,
        payouts[0] as f32 / scale,
        payouts[1] as f32 / scale,
        payouts[2] as f32 / scale,
        payouts[3] as f32 / scale,
    ];
    let actions = actions
        .into_iter()
        .map(|action| {
            let (kind, actor, target, cell) = match action {
                SelfPlayAction::Hold => return [0, 0, 0, -1, -1],
                SelfPlayAction::Finish => return [1, 0, 0, -1, -1],
                SelfPlayAction::Move { actor, cell } => (2, actor + 1, 0, cell),
                SelfPlayAction::Shot { actor, target } => {
                    (3, actor + 1, target + 1, battle.units[target].cell())
                }
                SelfPlayAction::Charge {
                    actor,
                    target,
                    cell,
                } => (4, actor + 1, target + 1, cell),
            };
            [
                kind,
                actor as i32,
                target as i32,
                cell[0] - left,
                cell[1] - top,
            ]
        })
        .collect();
    BoardTeacherInput {
        shape: [height, width],
        terrain,
        units,
        globals,
        actions,
    }
}

include!("board_phase.rs");

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BoardTeacherProtocol {
    Legacy,
    Phase,
    // This worker only estimates settled positions on the attacker's turn.
    AttackValue,
}

struct BoardTeacherWorker {
    protocol: BoardTeacherProtocol,
    process: Option<Child>,
    input: Box<dyn Write + Send>,
    output: std::io::BufReader<Box<dyn Read + Send>>,
}

impl std::fmt::Debug for BoardTeacherWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoardTeacherWorker").finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct BoardTeacherOutput {
    stars: [f64; 4],
    priors: Vec<f64>,
    #[serde(default)]
    honor: Option<f64>,
}

impl BoardTeacherWorker {
    fn start(path: &Path) -> Result<Self, String> {
        #[cfg(unix)]
        if let Some(socket) = std::env::var_os("WARZONE_TEACHER_SOCKET") {
            let stream = std::os::unix::net::UnixStream::connect(socket)
                .map_err(|e| format!("Could not connect to board teacher: {e}"))?;
            let mut worker = Self {
                protocol: BoardTeacherProtocol::Legacy,
                process: None,
                input: Box::new(stream.try_clone().map_err(|e| e.to_string())?),
                output: std::io::BufReader::new(Box::new(stream)),
            };
            worker.send(&path.canonicalize().map_err(|e| e.to_string())?)?;
            worker.ready()?;
            return Ok(worker);
        }
        let python = std::env::var_os("WARZONE_TEACHER_PYTHON").unwrap_or_else(|| "python3".into());
        let script = std::env::var_os("WARZONE_TEACHER_SCRIPT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("WARZONE_REPO_ROOT")).join("tools/ai/train_board_teacher.py")
            });
        let mut process = ProcessCommand::new(python)
            .args(["-u", "-B"])
            .arg(script)
            .arg("worker")
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not start board teacher: {e}"))?;
        let input = Box::new(process.stdin.take().unwrap());
        let output = std::io::BufReader::new(
            Box::new(process.stdout.take().unwrap()) as Box<dyn Read + Send>
        );
        let mut worker = Self {
            protocol: BoardTeacherProtocol::Legacy,
            process: Some(process),
            input,
            output,
        };
        worker.ready()?;
        Ok(worker)
    }

    fn ready(&mut self) -> Result<(), String> {
        let mut ready = String::new();
        if self
            .output
            .read_line(&mut ready)
            .map_err(|e| e.to_string())?
            == 0
        {
            return Err("Board teacher failed to load weights".into());
        }
        self.protocol = match ready.trim() {
            "ready" => BoardTeacherProtocol::Legacy,
            status if status.strip_prefix("ready ") == Some(PHASE_TEACHER_SCHEMA) => {
                BoardTeacherProtocol::Phase
            }
            status
                if status
                    .strip_prefix("ready ")
                    .and_then(|s| s.strip_suffix(" attack-value"))
                    == Some(PHASE_TEACHER_SCHEMA) =>
            {
                BoardTeacherProtocol::AttackValue
            }
            _ => return Err("Unexpected board teacher protocol".into()),
        };
        Ok(())
    }

    fn send(&mut self, input: &impl Serialize) -> Result<(), String> {
        serde_json::to_writer(&mut self.input, input).map_err(|e| e.to_string())?;
        self.input
            .write_all(b"\n")
            .and_then(|_| self.input.flush())
            .map_err(|e| e.to_string())
    }

    fn predict(
        &mut self,
        config: &Config,
        battle: &Battle,
        side: SelfPlaySide,
        input: &BoardTeacherInput,
    ) -> Result<BoardTeacherOutput, String> {
        if self.protocol != BoardTeacherProtocol::Legacy {
            self.send(&phase_teacher_input(config, battle, side, input)?)?;
        } else {
            self.send(input)?;
        }
        let mut line = String::new();
        if self
            .output
            .read_line(&mut line)
            .map_err(|e| e.to_string())?
            == 0
        {
            return Err("Board teacher stopped during inference".into());
        }
        let output: BoardTeacherOutput = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        let value_only = self.protocol == BoardTeacherProtocol::AttackValue;
        let expected = if value_only { 0 } else { input.actions.len() };
        if output.priors.len() != expected
            || (value_only && output.honor.is_some())
            || output
                .honor
                .is_some_and(|honor| !(0.0..=1.0).contains(&honor))
            || output
                .priors
                .iter()
                .chain(&output.stars)
                .any(|p| !(0.0..=1.0).contains(p))
            || (output.stars.iter().sum::<f64>() - 1.).abs() > 1e-5
            || (!output.priors.is_empty() && (output.priors.iter().sum::<f64>() - 1.).abs() > 1e-5)
        {
            return Err("Invalid board teacher probabilities".into());
        }
        Ok(output)
    }
}

impl Drop for BoardTeacherWorker {
    fn drop(&mut self) {
        if let Some(process) = &mut self.process {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

fn self_play_board_teacher(
    config: &Config,
    battle: &Battle,
    side: SelfPlaySide,
    edges: &mut [SelfPlayEdge],
    value: Option<&LabSelfPlayValue>,
) -> Result<Option<f64>, String> {
    let policy = value.is_some_and(|model| !model.board_teacher_value_only);
    board_teacher_evaluate(config, battle, side, edges, value, policy)
}

fn board_teacher_evaluate(
    config: &Config,
    battle: &Battle,
    side: SelfPlaySide,
    edges: &mut [SelfPlayEdge],
    value: Option<&LabSelfPlayValue>,
    policy: bool,
) -> Result<Option<f64>, String> {
    let Some((model, worker)) =
        value.and_then(|m| m.teacher_worker.as_ref().map(|worker| (m, worker)))
    else {
        return Ok(None);
    };
    let mut worker = worker.lock().map_err(|_| "Board teacher lock poisoned")?;
    let protocol = worker.protocol;
    if protocol == BoardTeacherProtocol::AttackValue {
        if policy {
            return Err("Attack value worker requires board_teacher_value_only".into());
        }
        if side != SelfPlaySide::Attack {
            return Ok(None);
        }
    }

    // Phase networks pool legal orders into their state embedding. A leaf
    // may have no materialized edges at the depth limit or on its first visit.
    // Reconstruct that menu locally without expanding or mutating the tree.
    let generated;
    let menu = if protocol != BoardTeacherProtocol::Legacy && edges.is_empty() {
        generated = self_play_candidates(config, battle, side);
        &generated[..]
    } else if policy || protocol != BoardTeacherProtocol::Legacy {
        &edges[..]
    } else {
        &[]
    };
    let input = board_teacher_input(config, battle, side, menu.iter().map(|e| e.action));
    let prediction = worker.predict(config, battle, side, &input)?;
    drop(worker);
    if protocol == BoardTeacherProtocol::AttackValue {
        let terms = raid_search_terms(config, battle).ok_or("Attack value needs PvP terms")?;
        let estimate = self_play_expected_honor(prediction.stars, terms);
        return Ok(Some(raid_leaf_value(config, battle, side, estimate)));
    }

    let policy_edges = if policy { edges } else { &mut [] };
    if model.board_teacher_policy_residual {
        let mut sum = 0.;
        for (edge, adjustment) in policy_edges.iter_mut().zip(prediction.priors) {
            edge.prior *= adjustment;
            sum += edge.prior;
        }
        if sum <= 0. {
            return Err("Board teacher prior correction removed all legal moves".into());
        }
        for edge in policy_edges {
            edge.prior /= sum;
        }
    } else {
        for (edge, prior) in policy_edges.iter_mut().zip(prediction.priors) {
            edge.prior = LabSelfPlayPolicy::mix_prior(edge.prior, prior);
        }
    }
    let payouts = battle
        .pvp_honor_terms(config)
        .ok_or("Board teacher needs PvP honor terms")?;
    if let Some(honor) = prediction.honor {
        let estimate = 2. * honor - 1.;
        let estimate = raid_available_payout(config, battle, side).map_or(estimate, |payout| {
            estimate.max(raid_search_payout(config, battle, payout))
        });
        return Ok(Some(estimate));
    }
    Ok(Some(self_play_expected_honor(
        prediction.stars,
        payouts.map(i128::from),
    )))
}
