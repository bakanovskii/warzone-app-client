const RAID_PLAN_ROUNDS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RaidPlanSearchMode {
    Fixed,
    Adaptive,
    Siege { shortlist: bool },
    SiegeExperiment(RaidSiegeExperiment),
}

impl RaidPlanSearchMode {
    fn extends_siege(self) -> bool {
        matches!(self, Self::Siege { .. } | Self::SiegeExperiment(_))
    }

    fn extends_payout(self) -> bool {
        matches!(
            self,
            Self::SiegeExperiment(RaidSiegeExperiment::Payout | RaidSiegeExperiment::Retarget)
        )
    }

    fn checks_retarget(self) -> bool {
        self == Self::SiegeExperiment(RaidSiegeExperiment::Retarget)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RaidSiegeExperiment {
    Immediate,
    Replan,
    Wide,
    Perimeter,
    Stars,
    Payout,
    Retarget,
    Deep,
    NextStar,
    PayoutRescue,
    TacticalWindow,
    ReplySearch,
    StrategicReplies,
    GoalBranches,
    GuardedGoalBranches,
}

impl RaidSiegeExperiment {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "immediate" => Self::Immediate,
            "replan" => Self::Replan,
            "wide" => Self::Wide,
            "perimeter" => Self::Perimeter,
            "stars" => Self::Stars,
            "payout" => Self::Payout,
            "retarget" => Self::Retarget,
            "deep" => Self::Deep,
            "next-star" => Self::NextStar,
            "payout-rescue" => Self::PayoutRescue,
            "tactical-window" => Self::TacticalWindow,
            "reply-search" => Self::ReplySearch,
            "strategic-replies" => Self::StrategicReplies,
            "goal-branches" => Self::GoalBranches,
            "guarded-goal-branches" => Self::GuardedGoalBranches,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Self::Immediate => "immediate",
            Self::Replan => "replan",
            Self::Wide => "wide",
            Self::Perimeter => "perimeter",
            Self::Stars => "stars",
            Self::Payout => "payout",
            Self::Retarget => "retarget",
            Self::Deep => "deep",
            Self::NextStar => "next-star",
            Self::PayoutRescue => "payout-rescue",
            Self::TacticalWindow => "tactical-window",
            Self::ReplySearch => "reply-search",
            Self::StrategicReplies => "strategic-replies",
            Self::GoalBranches => "goal-branches",
            Self::GuardedGoalBranches => "guarded-goal-branches",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DefenceCourse {
    Tactical,
    Garrison,
    Intercept(usize),
    Cover(usize),
}

#[derive(Clone, Debug, Serialize)]
struct RaidPlanPrediction {
    course: DefenceCourse,
    action: SelfPlayAction,
    considered_replies: Vec<SelfPlayAction>,
    worst_honor: f64,
    #[serde(skip_serializing_if = "is_zero_shots")]
    siege_shots: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    retargeted_payouts: Vec<[usize; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    immediate_siege_honor: Option<f64>,
    #[serde(skip_serializing_if = "is_zero_shots")]
    immediate_siege_shots: usize,
}

fn is_zero_shots(shots: &usize) -> bool {
    *shots == 0
}

struct RaidPlanLine {
    value: f64,
    reply: Option<SelfPlayAction>,
    siege_shots: usize,
    retargeted_payouts: Vec<[usize; 2]>,
}

struct RaidPlanChoice {
    edge: usize,
    shortlist: Option<usize>,
}

struct RaidPlanOptions<'a> {
    mode: RaidPlanSearchMode,
    extra_course: Option<(DefenceCourse, usize)>,
    search_attacker_reply: Option<(&'a LabSelfPlayPolicy, usize)>,
    outcome_ranker: Option<(&'a LabRaidOutcomeModel, LabRaidOutcomeStrategy)>,
    trace: Option<&'a mut Vec<RaidPlanPrediction>>,
}

fn raid_best_edge(
    edges: &[SelfPlayEdge],
    allowed: impl Fn(SelfPlayAction) -> bool,
) -> Option<usize> {
    edges
        .iter()
        .enumerate()
        .filter(|(_, edge)| allowed(edge.action))
        .max_by(|(i, a), (j, b)| a.prior.total_cmp(&b.prior).then(j.cmp(i)))
        .map(|(index, _)| index)
}

fn raid_volley_at(board: &Battle, attackers: &[usize], unit: &Unit, cell: [i32; 2]) -> i32 {
    attackers
        .iter()
        .map(|&index| &board.units[index])
        .filter(|attacker| attacker.direct_fire_at(attacker.distance_from(cell)))
        .map(|attacker| attacker.damage_to(unit))
        .sum()
}

fn raid_cover_target(board: &Battle) -> Option<usize> {
    let attackers = board.own();
    board
        .attackers()
        .0
        .into_iter()
        .filter(|&index| {
            let unit = &board.units[index];
            raid_volley_at(board, &attackers, unit, unit.cell()) >= unit.hp
        })
        .max_by(|&a, &b| lab_value(&board.units[a]).total_cmp(&lab_value(&board.units[b])))
}

fn raid_course_action(
    config: &Config,
    board: &Battle,
    memory: &SelfPlayPlanner,
    edges: &[SelfPlayEdge],
    course: DefenceCourse,
) -> Result<Option<usize>, String> {
    let action_index = |action| edges.iter().position(|edge| edge.action == action);
    if let DefenceCourse::Intercept(target) = course {
        if let Some(attack) = raid_best_edge(edges, |action| {
            matches!(action,
                SelfPlayAction::Shot { target: victim, .. } | SelfPlayAction::Charge { target: victim, .. }
                    if victim == target
            )
        }) {
            return Ok(Some(attack));
        }
        return Ok(
            raid_intercept_for(board, edges, Some(target), Some(target)).map(|pick| pick.edge)
        );
    }
    if let DefenceCourse::Cover(guard) = course {
        let unit = &board.units[guard];
        let attackers = board.own();
        let friends = board.attackers().0;
        if unit.hp <= 0 || raid_volley_at(board, &attackers, unit, unit.cell()) < unit.hp {
            return Ok(None);
        }
        return Ok(edges
            .iter()
            .enumerate()
            .filter_map(|(index, edge)| {
                let SelfPlayAction::Move { actor, cell } = edge.action else {
                    return None;
                };
                if actor != guard {
                    return None;
                }
                let damage = raid_volley_at(board, &attackers, unit, cell);
                if damage >= unit.hp {
                    return None;
                }
                let cover = attackers
                    .iter()
                    .filter(|&&attacker| {
                        let enemy = &board.units[attacker];
                        enemy.attack_gap(enemy.distance_from(cell)) <= enemy.speed
                            && friends.iter().any(|&ally| {
                                ally != guard
                                    && board.units[ally]
                                        .attack_at(board.units[ally].distance_to(enemy))
                                    && board.units[ally].damage_to(enemy) > 0
                            })
                    })
                    .count();
                Some((index, damage, cover, edge.prior))
            })
            .max_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)).then(a.3.total_cmp(&b.3)))
            .map(|(index, _, _, _)| index));
    }
    if course == DefenceCourse::Garrison {
        let mut preview = board.clone();
        let mut planner = memory.clone();
        if let Some(pvp) = &board.pvp {
            planner.known.clone_from(&pvp.attackers);
        }
        let action = planner.play(config, &mut preview, SelfPlaySide::Defence, None)?;
        return Ok(action_index(action));
    }
    Ok(raid_best_edge(edges, |_| true))
}

fn raid_plan_attack_reply(
    config: &Config,
    game: &mut RaidGame,
    attack_buildings: bool,
) -> Result<SelfPlayAction, String> {
    let board = &game.board;
    if !attack_buildings {
        // Shots and charges retain the same order and raw scores when quiet
        // moves are omitted. Only build those moves for the fallback below.
        let attacks = self_play_action_candidates(config, board, SelfPlaySide::Attack, false);
        if let Some(fight) = raid_best_edge(&attacks, |action| {
            matches!(action,
                SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                    if board.units[target].kind == "unit")
        }) {
            return Ok(attacks[fight].action);
        }
    }
    let edges = self_play_candidates(config, board, SelfPlaySide::Attack);
    let baseline = raid_best_edge(&edges, |_| true).ok_or("Missing attack action")?;
    let reply = game.memory.attack.choose(config, board, &edges, baseline)?;
    Ok(edges[reply].action)
}

fn raid_plan_line(
    config: &Config,
    value: &LabSelfPlayValue,
    game: &RaidGame,
    course: DefenceCourse,
    first: SelfPlayAction,
    attack_buildings: bool,
    mode: RaidPlanSearchMode,
    forced_reply: Option<SelfPlayAction>,
) -> Result<RaidPlanLine, String> {
    let mut branch = game.clone();
    branch.apply(config, first)?;
    let mut exit = f64::NEG_INFINITY;
    let mut first_reply = None;
    let mut payout_shots = 0;
    let mut retargeted_payouts = Vec::new();
    for round in 0..RAID_PLAN_ROUNDS {
        if let Some(terminal) = self_play_search_terminal(config, &branch.board) {
            return Ok(RaidPlanLine {
                value: exit.max(terminal),
                reply: first_reply,
                siege_shots: payout_shots,
                retargeted_payouts,
            });
        }
        let board = &branch.board;
        let visits = branch
            .history
            .entry(self_play_position(board, branch.side))
            .or_default();
        *visits = visits.saturating_add(1);
        if *visits >= 3 {
            break;
        }
        if let Some(payout) = raid_available_payout(config, board, SelfPlaySide::Attack) {
            exit = exit.max(raid_search_payout(config, board, payout));
        }
        let action = if round == 0
            && let Some(reply) = forced_reply
        {
            reply
        } else {
            raid_plan_attack_reply(config, &mut branch, attack_buildings)?
        };
        if round == 0 {
            first_reply = Some(action);
        }
        if mode.extends_payout() && action == SelfPlayAction::Finish {
            let payout = raid_next_star_payout(config, &branch, mode.checks_retarget())?;
            exit = exit.max(payout.honor);
            payout_shots = payout.shots;
            retargeted_payouts = payout.retargeted;
        }
        branch.apply(config, action)?;
        if let Some(terminal) = self_play_search_terminal(config, &branch.board) {
            return Ok(RaidPlanLine {
                value: exit.max(terminal),
                reply: first_reply,
                siege_shots: payout_shots,
                retargeted_payouts,
            });
        }
        if round + 1 == RAID_PLAN_ROUNDS
            && !branch
                .board
                .pvp_score()
                .is_some_and(|score| score.stars == 3)
        {
            break;
        }
        let board = &branch.board;
        let edges = self_play_candidates(config, board, SelfPlaySide::Defence);
        let next = if board.own().len() == 1
            && let Some(kill) = pvp_last_raider_kill(config, board)?
        {
            kill
        } else {
            let next = if let Some(next) =
                raid_course_action(config, board, &branch.memory.garrison, &edges, course)?
            {
                next
            } else {
                raid_course_action(
                    config,
                    board,
                    &branch.memory.garrison,
                    &edges,
                    DefenceCourse::Garrison,
                )?
                .or_else(|| raid_best_edge(&edges, |_| true))
                .ok_or("Missing defensive continuation")?
            };
            edges[next].action
        };
        branch.apply(config, next)?;
    }
    if let Some(terminal) = self_play_search_terminal(config, &branch.board) {
        return Ok(RaidPlanLine {
            value: exit.max(terminal),
            reply: first_reply,
            siege_shots: payout_shots,
            retargeted_payouts,
        });
    }
    let (siege_honor, siege_shots) =
        if mode.extends_payout() && lab_headquarters(&branch.board).is_none() {
            let payout = raid_next_star_payout(config, &branch, mode.checks_retarget())?;
            retargeted_payouts.extend(payout.retargeted);
            (payout.honor, payout.shots)
        } else if mode.extends_siege() {
            raid_siege_payout(config, &branch)?
        } else {
            (f64::NEG_INFINITY, 0)
        };
    Ok(RaidPlanLine {
        value: exit.max(siege_honor).max(self_play_estimate(
            config,
            &branch.board,
            branch.side,
            Some(value),
        )),
        reply: first_reply,
        siege_shots: siege_shots + payout_shots,
        retargeted_payouts,
    })
}

const RAID_CONTACT_TRACE_FIELDS: usize = 2 * 2 * 7;

fn raid_contact_trace(
    config: &Config,
    start: &RaidGame,
    after: &Battle,
    features: &mut Vec<f32>,
) -> Result<(), String> {
    let raiders = start.board.own();
    let guards = start.board.attackers().0;
    let headquarters = lab_headquarters(&start.board).and_then(|hq| start.board.index(&hq.uid));
    for attack_buildings in [true, false] {
        let mut branch = RaidGame {
            board: after.clone(),
            ..start.clone()
        };
        branch.advance();
        for round in 0..2 {
            if self_play_terminal(&branch.board).is_none() {
                let action = raid_plan_attack_reply(config, &mut branch, attack_buildings)?;
                branch.apply(config, action)?;
            }
            let losses = |units: &[usize]| {
                units.iter().fold((0., 0.), |(dead, damage), &i| {
                    let hp = branch.board.units[i].hp.max(0);
                    (
                        dead + f32::from(hp == 0),
                        damage + (start.board.units[i].hp - hp) as f32,
                    )
                })
            };
            let (guards_lost, guard_damage) = losses(&guards);
            let (raiders_lost, raider_damage) = losses(&raiders);
            let headquarters_damage = headquarters.map_or(0, |i| {
                start.board.units[i].hp - branch.board.units[i].hp.max(0)
            });
            features.extend([
                guards_lost / 4.,
                guard_damage / 16.,
                raiders_lost / 4.,
                raider_damage / 16.,
                headquarters_damage as f32 / 16.,
                branch
                    .board
                    .pvp_score()
                    .map_or(0., |score| score.stars as f32 / 3.),
                self_play_terminal(&branch.board).unwrap_or(0.) as f32,
            ]);
            if round == 0 && self_play_terminal(&branch.board).is_none() {
                let board = &branch.board;
                let edges = self_play_candidates(config, board, SelfPlaySide::Defence);
                let reply = raid_course_action(
                    config,
                    board,
                    &branch.memory.garrison,
                    &edges,
                    DefenceCourse::Garrison,
                )?
                .or_else(|| raid_best_edge(&edges, |_| true))
                .ok_or("Missing contact trace defence")?;
                branch.apply(config, edges[reply].action)?;
            }
        }
    }
    Ok(())
}

fn raid_keeps_defence_plan(
    config: &Config,
    value: &LabSelfPlayValue,
    game: &RaidGame,
    course: DefenceCourse,
    current: SelfPlayAction,
    proposed: SelfPlayAction,
    mode: RaidPlanSearchMode,
) -> Result<bool, String> {
    for attack_buildings in [true, false] {
        let protected = raid_plan_line(
            config,
            value,
            game,
            course,
            current,
            attack_buildings,
            mode,
            None,
        )?;
        let alternative = raid_plan_line(
            config,
            value,
            game,
            course,
            proposed,
            attack_buildings,
            mode,
            None,
        )?;
        if alternative.value > protected.value {
            return Ok(false);
        }
    }
    Ok(true)
}

fn raid_immediate_guard_loss(
    config: &Config,
    board: &Battle,
    action: SelfPlayAction,
) -> Result<(bool, f64), String> {
    let mut after = board.clone();
    self_play_apply(config, &mut after, SelfPlaySide::Defence, action)?;
    let reply = self_play_attack_reply(config, &after, false)?;
    Ok(raid_guard_loss(board, &after, &reply))
}

fn raid_guard_loss(board: &Battle, after: &Battle, reply: &SelfPlayImmediateReply) -> (bool, f64) {
    if reply.lost_guards.is_empty() {
        return (reply.attacker_wins, 0.);
    }
    let lost = reply
        .lost_guards
        .iter()
        .map(|&index| lab_value(&board.units[index]))
        .sum::<f64>();
    let traded = board
        .own()
        .iter()
        .map(|&index| lab_value(&board.units[index]) - lab_value(&after.units[index]))
        .sum::<f64>();
    (reply.attacker_wins, (lost - traded).max(0.))
}

fn raid_building_shot(config: &Config, board: &Battle, building: usize) -> Option<SelfPlayAction> {
    let target = &board.units[building];
    if target.hp <= 0 || target.damaged {
        return None;
    }
    let own = board.own();
    let direct = own.iter().any(|&actor| {
        let unit = &board.units[actor];
        unit.attack_at(unit.distance_to(target)) && unit.damage_to(target) > 0
    });
    if !direct
        && !(board.vehicle_skills
            && own.iter().any(|&i| {
                board.units[i].id == TANK
                    && raid_piercing_primaries(board, i, target).next().is_some()
            }))
    {
        return None;
    }
    let edges = self_play_action_candidates(config, board, SelfPlaySide::Attack, false);
    let primary = raid_best_edge(&edges, |action| {
        matches!(action,
            SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                if target == building
        )
    });
    if let Some(index) = primary {
        return Some(edges[index].action);
    }
    // A screened building can take damage outside direct range. Prefer a
    // participating tank so the siege reply can identify the actual threat.
    raid_best_edge(&edges, |action| {
        matches!(action, SelfPlayAction::Shot { actor, target }
            if board.penetration(actor, target).is_some_and(|(victim, _)| victim == building))
    })
    .map(|index| edges[index].action)
}

fn raid_siege_payout(config: &Config, game: &RaidGame) -> Result<(f64, usize), String> {
    Ok(
        raid_immediate_siege(config, game)?.map_or((f64::NEG_INFINITY, 0), |result| {
            (result.honor, result.shots)
        }),
    )
}

fn raid_immediate_siege(
    config: &Config,
    game: &RaidGame,
) -> Result<Option<RaidSiegeLabel>, String> {
    let Some(headquarters) = game
        .board
        .units
        .iter()
        .position(|u| u.id == 1000 && u.hp > 0 && !u.damaged)
    else {
        return Ok(None);
    };
    let Some(shot) = raid_building_shot(config, &game.board, headquarters) else {
        return Ok(None);
    };
    raid_siege_rollout(config, game, headquarters, shot).map(Some)
}

// On the attacker's turn, find stars they can secure with their next legal
// attack, even after the best possible reply against their last raider.
fn raid_immediate_payable_stars(config: &Config, board: &Battle) -> Result<u32, String> {
    raid_immediate_payable_stars_for(config, board, |_| true)
}

fn raid_immediate_payable_stars_for(
    config: &Config,
    board: &Battle,
    target_allowed: impl Fn(&Unit) -> bool,
) -> Result<u32, String> {
    if let Some(payout) = raid_official_payout(config, board) {
        return Ok(payout.stars);
    }
    let score = board.pvp_score().ok_or("Missing raid score")?;
    let threshold = board
        .pvp
        .as_ref()
        .and_then(|pvp| pvp.destruction_percent)
        .unwrap_or(30);
    let own = board.own();
    let tanks: Vec<_> = own
        .iter()
        .copied()
        .filter(|&i| board.vehicle_skills && board.units[i].id == TANK)
        .collect();
    let counts = |u: &Unit| crate::pvp::eligible(u) && target_allowed(u);
    // A shot through a squad can claim the HQ. Two buildings destroyed in
    // one volley can also cross the threshold together. Use this estimate
    // only for pruning. The legal action below decides the actual payout.
    let targets: BTreeMap<_, _> = board
        .units
        .iter()
        .enumerate()
        .filter_map(|(i, target)| {
            if target.hp <= 0 || target.damaged || !target.player_target() {
                return None;
            }
            let mut next = score;
            for (victim, damage) in raid_piercing_losses(board, &tanks, i) {
                let secondary = &board.units[victim];
                if damage >= secondary.hp && counts(secondary) {
                    next.record_destroyed(secondary, threshold);
                }
            }
            if counts(target) {
                let mut both = next;
                both.record_destroyed(target, threshold);
                if both.stars > next.stars
                    && own
                        .iter()
                        .map(|&i| &board.units[i])
                        .filter(|attacker| attacker.volley_gap(attacker.distance_to(target)) == 0)
                        .map(|attacker| attacker.damage_to(target))
                        .sum::<i32>()
                        >= target.hp
                {
                    next = both;
                }
            }
            (next.stars > score.stars).then_some((i, next.stars))
        })
        .collect();
    let mut payable =
        raid_available_payout(config, board, SelfPlaySide::Attack).map_or(0, |payout| payout.stars);
    if targets.is_empty() {
        return Ok(payable);
    }
    for edge in self_play_action_candidates(config, board, SelfPlaySide::Attack, false) {
        let (SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }) =
            edge.action
        else {
            continue;
        };
        if targets
            .get(&target)
            .is_none_or(|&potential| potential <= payable)
        {
            continue;
        }
        let mut after = board.clone();
        self_play_apply(config, &mut after, SelfPlaySide::Attack, edge.action)?;
        if let Some(settled) = raid_official_payout(config, &after) {
            payable = payable.max(settled.stars);
        } else {
            let stars = after.pvp_score().ok_or("Missing score after attack")?.stars;
            payable = payable.max(stars);
        }
        if payable == 3 {
            break;
        }
    }
    Ok(payable)
}

fn raid_payable_after_reply(
    config: &Config,
    game: &RaidGame,
    action: SelfPlayAction,
) -> Result<u32, String> {
    let mut board = game.board.clone();
    self_play_apply(config, &mut board, game.side, action)?;
    raid_immediate_payable_stars(config, &board)
}

fn raid_nearby_execution(original: SelfPlayAction, alternative: SelfPlayAction) -> bool {
    match (original, alternative) {
        (
            SelfPlayAction::Move { actor, cell },
            SelfPlayAction::Move {
                actor: other,
                cell: destination,
            },
        ) => actor == other && cheb(cell, destination) == 1,
        (
            SelfPlayAction::Charge {
                actor,
                target,
                cell,
            },
            SelfPlayAction::Charge {
                actor: other,
                target: victim,
                cell: destination,
            },
        ) => actor == other && target == victim && cheb(cell, destination) == 1,
        _ => false,
    }
}

struct RaidPayoutExtension {
    honor: f64,
    shots: usize,
    retargeted: Vec<[usize; 2]>,
}

fn raid_payout_building(unit: &Unit) -> bool {
    unit.hp > 0 && !unit.damaged && unit.player_target() && crate::pvp::eligible(unit)
}

fn raid_one_building_from_star(board: &Battle) -> Option<u32> {
    let score = board
        .pvp_score()
        .filter(|score| score.headquarters && score.stars < 3)?;
    let threshold = board.pvp.as_ref()?.destruction_percent.unwrap_or(30);
    let building = board.units.iter().find(|unit| raid_payout_building(unit))?;
    let mut next = score;
    next.record_destroyed(building, threshold);
    (next.stars > score.stars).then_some(score.stars)
}

fn raid_next_star_payout(
    config: &Config,
    game: &RaidGame,
    retarget: bool,
) -> Result<RaidPayoutExtension, String> {
    let mut best = RaidPayoutExtension {
        honor: f64::NEG_INFINITY,
        shots: 0,
        retargeted: Vec::new(),
    };
    let board = &game.board;
    let Some(stars) = raid_one_building_from_star(board) else {
        return Ok(best);
    };
    let edges = self_play_action_candidates(config, board, SelfPlaySide::Attack, false);
    let mut targets = Vec::new();
    for _ in 0..2 {
        let target_of = |action| match action {
            SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                if raid_payout_building(&board.units[target]) =>
            {
                Some(target)
            }
            _ => None,
        };
        let Some(index) = raid_best_edge(&edges, |action| {
            target_of(action).is_some_and(|target| !targets.contains(&target))
        }) else {
            break;
        };
        let shot = edges[index].action;
        let target = target_of(shot).unwrap();
        targets.push(target);
        let line = raid_siege_line(config, game, target, shot, retarget)?;
        best.shots += line.shots;
        if line.payable_stars > stars {
            best.honor = best.honor.max(line.honor);
            if let Some(alternate) = line.retargeted {
                best.retargeted.push([target, alternate]);
            }
        }
    }
    Ok(best)
}

#[derive(Serialize)]
struct RaidSiegeLabel {
    #[serde(skip)]
    honor: f64,
    shots: usize,
    headquarters_lost: bool,
    payable_stars: u32,
    #[serde(skip)]
    retargeted: Option<usize>,
}

fn raid_siege_rollout(
    config: &Config,
    game: &RaidGame,
    building: usize,
    shot: SelfPlayAction,
) -> Result<RaidSiegeLabel, String> {
    raid_siege_line(config, game, building, shot, false)
}

fn raid_siege_reply(config: &Config, game: &mut RaidGame, attacker: usize) -> Result<(), String> {
    let board = &game.board;
    if board.pvp_score().is_some_and(|score| score.stars == 3) {
        // Resolve the final volley even though the three-star payout is fixed.
        let reply = pvp_last_raider_kill(config, board)?.unwrap_or(SelfPlayAction::Hold);
        return game.apply(config, reply);
    }
    let edges = self_play_candidates(config, board, SelfPlaySide::Defence);
    let memory = &game.memory.garrison;
    let intercept = raid_course_action(
        config,
        board,
        memory,
        &edges,
        DefenceCourse::Intercept(attacker),
    )?;
    let index = match intercept {
        Some(index) => Some(index),
        None => raid_course_action(config, board, memory, &edges, DefenceCourse::Garrison)?,
    };
    game.apply(
        config,
        index.map_or(SelfPlayAction::Hold, |index| edges[index].action),
    )
}

fn raid_retarget_siege(
    config: &Config,
    mut game: RaidGame,
    previous: usize,
) -> Result<Option<RaidSiegeLabel>, String> {
    const APPROACH_MOVES: usize = 2;
    let mut target = None;
    let mut route = game.memory.attack.clone();
    for moves in 0..=APPROACH_MOVES {
        let board = &game.board;
        if self_play_terminal(board).is_some() {
            return Ok(None);
        }
        let score = board
            .pvp_score()
            .ok_or("Missing raid score while changing target")?;
        let allowed = |index| index != previous && target.is_none_or(|current| index == current);
        let edges = self_play_action_candidates(
            config,
            board,
            SelfPlaySide::Attack,
            moves < APPROACH_MOVES,
        );
        let direct = raid_best_edge(&edges, |action| {
            matches!(action, SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                if allowed(target) && crate::pvp::eligible(&board.units[target]))
        });
        if let Some(index) = direct {
            let action = edges[index].action;
            let (SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }) =
                action
            else {
                unreachable!("The selected action attacks a building");
            };
            let mut line = raid_siege_rollout(config, &game, target, action)?;
            line.retargeted = Some(target);
            return Ok(Some(line));
        }
        if moves == APPROACH_MOVES {
            break;
        }
        route.observe(board);
        let Some(proposal) = route
            .proposals_toward(config, board, &edges, board.own(), score, allowed)
            .into_iter()
            .next()
        else {
            break;
        };
        let SelfPlayAction::Move { actor, .. } = proposal.action else {
            unreachable!("Direct attacks were considered before approach moves");
        };
        target = Some(proposal.target);
        game.apply(config, proposal.action)?;
        raid_siege_reply(config, &mut game, actor)?;
    }
    Ok(None)
}

fn raid_siege_line(
    config: &Config,
    game: &RaidGame,
    building: usize,
    mut shot: SelfPlayAction,
    retarget: bool,
) -> Result<RaidSiegeLabel, String> {
    let mut branch = game.clone();
    let mut shots = 0;
    let mut payout = f64::NEG_INFINITY;
    let mut stars = 0;
    let starting_stars = game.board.pvp_score().map_or(0, |score| score.stars);
    let mut switch_point = None;
    loop {
        if let Some(terminal) = self_play_search_terminal(config, &branch.board) {
            payout = payout.max(terminal);
            if let Some(official) = raid_official_payout(config, &branch.board) {
                stars = stars.max(official.stars);
            }
            break;
        }
        if branch.side == SelfPlaySide::Defence {
            let shooter = match shot {
                SelfPlayAction::Shot { actor, .. } | SelfPlayAction::Charge { actor, .. } => actor,
                _ => return Err("Expected an attack on the besieged building".into()),
            };
            raid_siege_reply(config, &mut branch, shooter)?;
        }
        if let Some(terminal) = self_play_search_terminal(config, &branch.board) {
            payout = payout.max(terminal);
            if let Some(official) = raid_official_payout(config, &branch.board) {
                stars = stars.max(official.stars);
            }
            break;
        }
        if let Some(exit) = raid_available_payout(config, &branch.board, SelfPlaySide::Attack) {
            payout = payout.max(raid_search_payout(config, &branch.board, exit));
            stars = stars.max(exit.stars);
        }
        if retarget
            && switch_point.is_none()
            && (shots > 0 || game.side == SelfPlaySide::Defence)
            && stars <= starting_stars
        {
            switch_point = Some(branch.clone());
        }
        let Some(next) = raid_building_shot(config, &branch.board, building) else {
            break;
        };
        shot = next;
        let before = branch.board.units[building].hp;
        branch.apply(config, shot)?;
        let target = &branch.board.units[building];
        if target.hp >= before && !target.damaged {
            break;
        }
        shots += 1;
    }
    let target = &branch.board.units[building];
    let mut result = RaidSiegeLabel {
        honor: payout,
        shots,
        headquarters_lost: target.id == 1000 && (target.hp <= 0 || target.damaged),
        payable_stars: stars,
        retargeted: None,
    };
    if retarget
        && stars <= starting_stars
        && let Some(earlier) = switch_point
    {
        let at_interruption =
            branch.side == SelfPlaySide::Attack && self_play_terminal(&branch.board).is_none();
        let alternative = if at_interruption {
            raid_retarget_siege(config, branch, building)?
        } else {
            raid_retarget_siege(config, earlier, building)?
        };
        if let Some(line) = alternative {
            result.shots += line.shots;
            if line.payable_stars > starting_stars {
                result.payable_stars = line.payable_stars;
                result.honor = result.honor.max(line.honor);
                result.retargeted = line.retargeted;
            }
        }
    }
    Ok(result)
}

const RAID_SIEGE_SHOOTERS: usize = 2;
const RAID_SIEGE_GUARDS: usize = 3;
const RAID_SIEGE_GUARD_FIELDS: usize = 8;
const RAID_SIEGE_SHOOTER_FIELDS: usize = 14 + RAID_SIEGE_GUARDS * RAID_SIEGE_GUARD_FIELDS;
const RAID_SIEGE_FIELDS: usize = 8 + RAID_SIEGE_SHOOTERS * RAID_SIEGE_SHOOTER_FIELDS;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidSiegeHead {
    hidden: Vec<RaidSiegeNeuron>,
    output_bias: [f64; 2],
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidSiegeNeuron {
    weights: Vec<f64>,
    bias: f64,
    output: [f64; 2],
}

impl RaidSiegeHead {
    fn valid(&self) -> bool {
        let valid = |weight: &f64| weight.is_finite() && weight.abs() <= 1_000.;
        (1..=128).contains(&self.hidden.len())
            && self.output_bias.iter().all(valid)
            && self.hidden.iter().all(|neuron| {
                neuron.weights.len() == RAID_SIEGE_FIELDS
                    && neuron
                        .weights
                        .iter()
                        .chain(&neuron.output)
                        .chain([&neuron.bias])
                        .all(valid)
            })
    }

    fn risk(&self, inputs: &[f32]) -> f64 {
        let mut logits = self.output_bias;
        for neuron in &self.hidden {
            let activation = neuron
                .weights
                .iter()
                .zip(inputs)
                .fold(neuron.bias, |sum, (weight, x)| sum + weight * f64::from(*x))
                .max(0.);
            for (logit, weight) in logits.iter_mut().zip(neuron.output) {
                *logit += activation * weight;
            }
        }
        (1. + (-logits[1]).exp()).recip()
    }
}

fn raid_siege_inputs(
    config: &Config,
    board: &Battle,
    side: SelfPlaySide,
    headquarters: usize,
    primary: usize,
) -> Vec<f32> {
    let hq = &board.units[headquarters];
    let raiders = board.own();
    let (mut defenders, guns) = board.attackers();
    defenders.extend(guns);
    let mut shooters: Vec<_> = raiders
        .iter()
        .copied()
        .filter(|&index| {
            let unit = &board.units[index];
            unit.attack_at(unit.distance_to(hq)) && unit.damage_to(hq) > 0
        })
        .collect();
    shooters.sort_unstable_by_key(|&index| {
        (index != primary, -board.units[index].damage_to(hq), index)
    });
    let stars = board.pvp_score().map_or(0, |score| score.stars.min(3));
    let stationary_volley: i32 = shooters
        .iter()
        .map(|&index| &board.units[index])
        .filter(|unit| unit.direct_fire_at(unit.distance_to(hq)))
        .map(|unit| unit.damage_to(hq))
        .sum();
    let mut features = Vec::with_capacity(RAID_SIEGE_FIELDS);
    features.extend([
        hq.hp as f32 / 64.,
        hq.hp as f32 / hq.hp_max.max(1) as f32,
        stars as f32 / 3.,
        f32::from(side == SelfPlaySide::Attack),
        raiders.len() as f32 / 16.,
        defenders.len() as f32 / 24.,
        shooters.len() as f32 / 8.,
        stationary_volley as f32 / 32.,
    ]);
    let map = board.collisions(config);
    for &index in shooters.iter().take(RAID_SIEGE_SHOOTERS) {
        let raider = &board.units[index];
        let origin = raider.cell();
        let nearby = WAVE
            .iter()
            .map(|&(dx, dy)| [origin[0] + dx, origin[1] + dy]);
        let free = nearby
            .filter(|&[x, y]| inside(x, y) && Battle::free(&map, [x, y]))
            .count();
        let direct = raid_volley_at(board, &defenders, raider, origin);
        let damage = raider.damage_to(hq);
        features.extend([
            1.,
            f32::from(index == primary),
            raider.hp as f32 / 16.,
            raider.hp as f32 / raider.hp_max.max(1) as f32,
            damage as f32 / 8.,
            raider.distance as f32 / 8.,
            raider.speed as f32 / 8.,
            f32::from(raider.can_move_and_attack()),
            f32::from(raider.heavy),
            raider.distance_to(hq) as f32 / 12.,
            free as f32 / 8.,
            direct as f32 / 16.,
            direct as f32 / raider.hp.max(1) as f32,
            ((hq.hp + damage - 1) / damage).min(24) as f32 / 24.,
        ]);
        let mut guards: Vec<_> = defenders
            .iter()
            .copied()
            .filter(|&guard| board.units[guard].damage_to(raider) > 0)
            .collect();
        guards.sort_unstable_by_key(|&guard| {
            let unit = &board.units[guard];
            let gap = unit.attack_gap(unit.distance_to(raider));
            (
                (gap + unit.speed.max(1) - 1) / unit.speed.max(1),
                gap,
                -unit.damage_to(raider),
                guard,
            )
        });
        for &guard in guards.iter().take(RAID_SIEGE_GUARDS) {
            let unit = &board.units[guard];
            let gap = unit.attack_gap(unit.distance_to(raider));
            let approach = if gap == 0 {
                0
            } else if unit.speed <= 0 {
                16
            } else {
                sustained_fire_approach(
                    &map,
                    unit.cell(),
                    origin,
                    unit.min_distance()..=unit.range(),
                    15,
                )
                .unwrap_or(16)
            };
            features.extend([
                1.,
                gap.min(16) as f32 / 16.,
                approach as f32 / 16.,
                unit.speed as f32 / 8.,
                unit.range() as f32 / 10.,
                unit.damage_to(raider) as f32 / 8.,
                unit.hp as f32 / 24.,
                f32::from(unit.heavy),
            ]);
        }
        features.resize(
            features.len()
                + (RAID_SIEGE_GUARDS - guards.len().min(RAID_SIEGE_GUARDS))
                    * RAID_SIEGE_GUARD_FIELDS,
            0.,
        );
    }
    features.resize(RAID_SIEGE_FIELDS, 0.);
    features
}

fn raid_siege_training_rows(config: &Config, game: &RaidGame) -> Result<Vec<Value>, String> {
    let Some(headquarters) = game
        .board
        .units
        .iter()
        .position(|u| u.id == 1000 && u.hp > 0 && !u.damaged)
    else {
        return Ok(Vec::new());
    };
    let Some(shot) = raid_building_shot(config, &game.board, headquarters) else {
        return Ok(Vec::new());
    };
    let actor = |action| match action {
        SelfPlayAction::Shot { actor, .. } | SelfPlayAction::Charge { actor, .. } => actor,
        _ => unreachable!("headquarters helper returns a shot or charge"),
    };
    let mut rows = Vec::new();
    let sample = |state: &RaidGame, firing_action| -> Result<Value, String> {
        let input = raid_siege_inputs(
            config,
            &state.board,
            state.side,
            headquarters,
            actor(firing_action),
        );
        let label = raid_siege_rollout(config, state, headquarters, firing_action)?;
        Ok(json!({"input": input, "label": label}))
    };
    rows.push(sample(game, shot)?);
    let edges = self_play_candidates(config, &game.board, SelfPlaySide::Defence);
    let mut replies = Vec::new();
    for course in [
        DefenceCourse::Intercept(actor(shot)),
        DefenceCourse::Garrison,
        DefenceCourse::Tactical,
    ] {
        let Some(index) =
            raid_course_action(config, &game.board, &game.memory.garrison, &edges, course)?
        else {
            continue;
        };
        let action = edges[index].action;
        if replies.contains(&action) {
            continue;
        }
        replies.push(action);
        let mut after = game.clone();
        after.apply(config, action)?;
        if self_play_terminal(&after.board).is_none()
            && let Some(firing_action) = raid_building_shot(config, &after.board, headquarters)
        {
            rows.push(sample(&after, firing_action)?);
        }
    }
    Ok(rows)
}

fn raid_defence_courses(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    baseline: usize,
    retained: Option<DefenceCourse>,
) -> Result<Vec<(DefenceCourse, usize)>, String> {
    let intercept = raid_intercept(&game.board, edges, None).and_then(|option| option.target);
    let cover = raid_cover_target(&game.board);
    let mut courses = vec![(DefenceCourse::Tactical, baseline)];
    for course in [
        retained,
        intercept.map(DefenceCourse::Intercept),
        cover.map(DefenceCourse::Cover),
        Some(DefenceCourse::Garrison),
    ]
    .into_iter()
    .flatten()
    {
        if courses.iter().any(|&(known, _)| known == course) {
            continue;
        }
        if let Some(index) =
            raid_course_action(config, &game.board, &game.memory.garrison, edges, course)?
        {
            courses.push((course, index));
        }
    }
    Ok(courses)
}

fn raid_repair_seeds(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    retained: Option<DefenceCourse>,
    limit: usize,
) -> Result<Vec<usize>, String> {
    let limit = limit.min(edges.len());
    if limit == 0 {
        return Ok(Vec::new());
    }
    let groups = self_play_root_representatives(&game.board, game.side, edges, limit);
    let mut order: Vec<_> = (0..edges.len()).collect();
    order.sort_by(|&a, &b| edges[b].prior.total_cmp(&edges[a].prior));
    let courses = raid_defence_courses(config, game, edges, order[0], retained)?;
    let mut seeds = Vec::with_capacity(limit);
    for index in groups
        .iter()
        .take(3)
        .copied()
        .chain(courses.into_iter().map(|(_, i)| i))
        .chain(groups.iter().copied())
        .chain(order)
    {
        if !seeds.contains(&index) {
            seeds.push(index);
        }
        if seeds.len() == limit {
            break;
        }
    }
    Ok(seeds)
}

fn raid_plan_policy_courses(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    baseline: usize,
    retained: Option<DefenceCourse>,
) -> Result<Vec<(DefenceCourse, usize)>, String> {
    let mut offered = BTreeSet::new();
    let mut courses = raid_defence_courses(config, game, edges, baseline, retained)?;
    courses.retain(|&(_, index)| offered.insert(index));
    for shots in [true, false] {
        let next = edges
            .iter()
            .enumerate()
            .filter(|(index, _)| !offered.contains(index))
            .filter(|(_, edge)| {
                if shots {
                    matches!(
                        edge.action,
                        SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                    )
                } else {
                    matches!(edge.action, SelfPlayAction::Move { .. })
                }
            })
            .max_by(|(i, a), (j, b)| a.compare(b).then_with(|| j.cmp(i)));
        if let Some((index, _)) = next {
            courses.push((DefenceCourse::Tactical, index));
            offered.insert(index);
        }
    }
    Ok(courses)
}

fn raid_plan_policy_features(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    baseline: usize,
    retained: Option<DefenceCourse>,
    courses: Vec<(DefenceCourse, usize)>,
) -> Result<Vec<(DefenceCourse, usize, Vec<f32>)>, String> {
    let position = SelfPlayPolicyPosition::new(&game.board, game.side);
    let context = PolicyInputContext::new("warzone-self-play-policy-v3", config, &position);
    let visits = edges.iter().map(|edge| edge.visits).sum::<usize>().max(1) as f32;
    courses
        .into_iter()
        .map(|(course, index)| {
            let edge = &edges[index];
            let mut features = context.with_features(&position, edge.action, <[f32]>::to_vec);
            let (progress, _) = raid_plan_features(
                config,
                &game.board,
                game.side,
                RaidOption::new(index, RaidIntent::Search),
                edge,
                &game.memory,
            )?;
            features.extend(progress);
            features.extend([
                f32::from(course == DefenceCourse::Tactical),
                f32::from(course == DefenceCourse::Garrison),
                f32::from(matches!(course, DefenceCourse::Intercept(_))),
                f32::from(matches!(course, DefenceCourse::Cover(_))),
                f32::from(Some(course) == retained),
                f32::from(index == baseline),
                edge.visits as f32 / visits,
            ]);
            Ok((course, index, features))
        })
        .collect()
}

fn raid_plan_policy_inputs(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    baseline: usize,
    retained: Option<DefenceCourse>,
    wide_hq: bool,
) -> Result<Vec<(DefenceCourse, usize, Vec<f32>)>, String> {
    let mut courses = raid_plan_policy_courses(config, game, edges, baseline, retained)?;
    if wide_hq
        && let Some(hq) = lab_headquarters(&game.board)
        && let Some(cover) = raid_perimeter_move(config, &game.board, hq, edges, &courses, true)
    {
        courses.push(cover);
    }
    raid_plan_policy_features(config, game, edges, baseline, retained, courses)
}

struct RaidHqOffer {
    anchor: (DefenceCourse, usize),
    proposal: (DefenceCourse, usize),
    inputs: Vec<f32>,
}

struct RaidOverrideOffers {
    anchor: (DefenceCourse, usize),
    alternatives: Vec<((DefenceCourse, usize), Vec<f32>)>,
}

fn raid_hq_offer(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    baseline: usize,
    retained: Option<DefenceCourse>,
    model: &LabRaidOutcomeModel,
) -> Result<Option<RaidHqOffer>, String> {
    Ok(raid_override_offers(
        config,
        game,
        edges,
        baseline,
        retained,
        model,
        RaidOverrideScope::Perimeter,
    )?
    .and_then(|mut offers| {
        offers
            .alternatives
            .pop()
            .map(|(proposal, inputs)| RaidHqOffer {
                anchor: offers.anchor,
                proposal,
                inputs,
            })
    }))
}

fn raid_near_first_percentage_star(board: &Battle, remaining: usize) -> bool {
    let Some(mut score) = board.pvp_score().filter(|score| score.stars == 0) else {
        return false;
    };
    let threshold = board
        .pvp
        .as_ref()
        .and_then(|pvp| pvp.destruction_percent)
        .unwrap_or(30);
    for building in board
        .units
        .iter()
        .filter(|building| building.id != 1000 && raid_payout_building(building))
        .take(remaining)
    {
        score.record_destroyed(building, threshold);
    }
    score.stars > 0
}

fn raid_first_percentage_counters(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    selected: usize,
    offered: &[(DefenceCourse, usize, Vec<f32>)],
) -> Result<Vec<(DefenceCourse, usize)>, String> {
    let mut after = game.board.clone();
    self_play_apply(config, &mut after, game.side, edges[selected].action)?;
    if raid_immediate_payable_stars_for(config, &after, |target| target.id != 1000)? == 0 {
        return Ok(Vec::new());
    }

    let mut ranked: Vec<_> = (0..edges.len()).collect();
    ranked.sort_by(|&a, &b| edges[b].prior.total_cmp(&edges[a].prior).then(a.cmp(&b)));
    let courses = offered.iter().map(|&(course, index, _)| (course, index));
    let actions = ranked
        .into_iter()
        .map(|index| (DefenceCourse::Tactical, index));
    let mut seen = BTreeSet::from([selected]);
    let mut counters = Vec::new();
    for (course, index) in courses
        .chain(actions)
        .filter(|(_, index)| seen.insert(*index))
    {
        if raid_payable_after_reply(config, game, edges[index].action)? == 0 {
            counters.push((course, index));
            if counters.len() == 5 {
                break;
            }
        }
    }
    Ok(counters)
}

fn raid_percentage_pressure_counters(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    selected: usize,
) -> Result<Vec<(DefenceCourse, usize)>, String> {
    let threats = |action| {
        let mut next = game.board.clone();
        self_play_apply(config, &mut next, game.side, action)?;
        raid_unanswered_building_attacks(config, &next, RaidBuildingGuardScope::All)
    };
    let current = threats(edges[selected].action)?;
    let mut pressure = BTreeMap::<usize, usize>::new();
    for (actor, target) in current {
        if game.board.units[target].id != 1000 {
            *pressure.entry(actor).or_default() += 1;
        }
    }
    let mut ranked: Vec<_> = pressure.into_iter().collect();
    ranked.sort_by(|(a, count), (b, other)| other.cmp(count).then(a.cmp(b)));
    let mut counters = Vec::new();
    for (actor, _) in ranked.into_iter().take(3) {
        let course = DefenceCourse::Intercept(actor);
        if let Some(index) =
            raid_course_action(config, &game.board, &game.memory.garrison, edges, course)?
            && index != selected
            && !counters.iter().any(|&(_, existing)| existing == index)
            && !threats(edges[index].action)?
                .iter()
                .any(|&(shooter, target)| shooter == actor && game.board.units[target].id != 1000)
        {
            counters.push((course, index));
        }
    }
    Ok(counters)
}

fn raid_override_offers(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    baseline: usize,
    retained: Option<DefenceCourse>,
    model: &LabRaidOutcomeModel,
    scope: RaidOverrideScope,
) -> Result<Option<RaidOverrideOffers>, String> {
    let headquarters = lab_headquarters(&game.board);
    let unavailable = match scope {
        RaidOverrideScope::Tactical => game.plies < 5,
        RaidOverrideScope::EarlyPressure => game.plies >= RAID_EARLY_PRESSURE_LIMIT,
        RaidOverrideScope::ApproachProbe => game.plies < 5 || headquarters.is_none(),
        RaidOverrideScope::FirstPercentageStar => !raid_near_first_percentage_star(&game.board, 1),
        RaidOverrideScope::PercentagePressure => !raid_near_first_percentage_star(&game.board, 2),
        RaidOverrideScope::ArchivedPlans | RaidOverrideScope::ArchivedCoverage => false,
        RaidOverrideScope::PrecontactPlans | RaidOverrideScope::PrecontactRouteContext => {
            game.plies >= 10
        }
        _ => headquarters.is_none(),
    };
    if unavailable {
        return Ok(None);
    }
    if edges.len() <= 1 || pvp_last_raider_kill(config, &game.board)?.is_some() {
        return Ok(None);
    }
    if let (RaidOverrideScope::Perimeter, Some(hq)) = (scope, headquarters)
        && !game.board.own().iter().any(|&i| {
            let unit = &game.board.units[i];
            unit.damage_to(hq) > 0 && unit.attack_gap(unit.distance_to(hq)) <= unit.speed
        })
    {
        return Ok(None);
    }
    let (options, original_count, proposal) = if scope == RaidOverrideScope::CompactRollouts {
        let options = raid_plan_policy_inputs(
            config,
            game,
            edges,
            baseline,
            retained,
            model.has_hq_shortlist(),
        )?;
        let count = options.len();
        (options, count, None)
    } else {
        let mut courses = raid_plan_policy_courses(config, game, edges, baseline, retained)?;
        let count = courses.len();
        let proposal = if let (RaidOverrideScope::Perimeter, Some(hq)) = (scope, headquarters) {
            let Some(proposal) =
                raid_perimeter_move(config, &game.board, hq, edges, &courses, true)
            else {
                return Ok(None);
            };
            courses.push(proposal);
            Some(proposal)
        } else {
            None
        };
        let options = raid_plan_policy_features(config, game, edges, baseline, retained, courses)?;
        (options, count, proposal)
    };
    let (_, (course, index, original)) = options[..original_count]
        .iter()
        .map(|option| (model.logits(option.2.iter())[0], option))
        .reduce(|first, second| if second.0 > first.0 { second } else { first })
        .ok_or("Missing original compact plan")?;
    let (course, index) = (*course, *index);
    let anchor = (course, index);
    let opening_routes = (scope.precontact() || scope == RaidOverrideScope::EarlyPressure)
        .then(|| raid_opening_routes(config, game));
    let tactical = if let Some(routes) = &opening_routes {
        let plans = if scope == RaidOverrideScope::EarlyPressure {
            raid_early_pressure_options(config, game, edges, index, routes)?
        } else {
            raid_opening_plan_options_for(game, edges, index, routes)
        };
        if plans.is_empty() {
            return Ok(None);
        }
        let proposals = plans
            .into_iter()
            .map(|edge| (DefenceCourse::Tactical, edge))
            .collect();
        Some(raid_plan_policy_features(
            config, game, edges, baseline, retained, proposals,
        )?)
    } else if matches!(
        scope,
        RaidOverrideScope::FirstPercentageStar | RaidOverrideScope::PercentagePressure
    ) {
        let counters = if scope == RaidOverrideScope::FirstPercentageStar {
            raid_first_percentage_counters(config, game, edges, index, &options)?
        } else {
            raid_percentage_pressure_counters(config, game, edges, index)?
        };
        if counters.is_empty() {
            return Ok(None);
        }
        Some(raid_plan_policy_features(
            config, game, edges, baseline, retained, counters,
        )?)
    } else if matches!(
        scope,
        RaidOverrideScope::ArchivedPlans | RaidOverrideScope::ArchivedCoverage
    ) {
        let mut seen = BTreeSet::from([index]);
        let mut proposals: Vec<_> = raid_defence_courses(config, game, edges, baseline, retained)?
            .into_iter()
            .filter(|&(_, alternative)| seen.insert(alternative))
            .collect();
        proposals.extend(raid_objective_rescue_moves(&game.board, edges, &seen, 12));
        Some(raid_plan_policy_features(
            config, game, edges, baseline, retained, proposals,
        )?)
    } else if matches!(
        scope,
        RaidOverrideScope::Tactical | RaidOverrideScope::ApproachProbe
    ) {
        let courses = if scope == RaidOverrideScope::ApproachProbe {
            let hq = headquarters.ok_or("Missing headquarters for an approach probe")?;
            let Some(perimeter) =
                raid_perimeter_move(config, &game.board, hq, edges, &[anchor], false)
            else {
                return Ok(None);
            };
            // Compare a move covering legal approaches with intercepting or holding the garrison.
            let mut candidates = vec![perimeter];
            let mut seen = BTreeSet::from([index, perimeter.1]);
            candidates.extend(
                raid_defence_courses(config, game, edges, baseline, retained)?
                    .into_iter()
                    .filter(|(course, edge)| {
                        matches!(
                            course,
                            DefenceCourse::Intercept(_) | DefenceCourse::Garrison
                        ) && seen.insert(*edge)
                    }),
            );
            candidates
        } else {
            let alternatives =
                raid_wide_teacher_options(config, game, edges, [index, baseline], retained)?;
            if alternatives.is_empty() {
                return Ok(None);
            }
            alternatives
                .into_iter()
                .map(|edge| {
                    let course = options
                        .iter()
                        .find(|option| option.1 == edge)
                        .map_or(DefenceCourse::Tactical, |option| option.0);
                    (course, edge)
                })
                .collect()
        };
        Some(raid_plan_policy_features(
            config, game, edges, baseline, retained, courses,
        )?)
    } else {
        None
    };
    let route_context = opening_routes.as_deref().filter(|_| {
        matches!(
            scope,
            RaidOverrideScope::PrecontactRouteContext | RaidOverrideScope::EarlyPressure
        )
    });
    let append_coverage = |inputs: &mut Vec<f32>, index: usize| -> Result<(), String> {
        if scope == RaidOverrideScope::ArchivedCoverage {
            let mut after = game.board.clone();
            self_play_apply(config, &mut after, game.side, edges[index].action)?;
            // The archive can have a destroyed HQ while other buildings still pay stars.
            let headquarters = after.units.iter().position(|u| u.id == 1000 && !u.own);
            inputs.extend(self_play_building_approaches(config, &after, headquarters));
            let threats =
                raid_unanswered_building_attacks(config, &after, RaidBuildingGuardScope::All)?;
            let attackers = threats
                .iter()
                .map(|(actor, _)| actor)
                .collect::<BTreeSet<_>>();
            let targets = threats
                .iter()
                .map(|(_, target)| target)
                .collect::<BTreeSet<_>>();
            inputs.extend([
                threats.len().min(32) as f32 / 32.,
                attackers.len().min(12) as f32 / 12.,
                targets.len().min(16) as f32 / 16.,
                raid_immediate_payable_stars(config, &after)? as f32 / 3.,
            ]);
        }
        Ok(())
    };
    let mut original = original.clone();
    append_coverage(&mut original, index)?;
    if let Some(routes) = route_context {
        original.extend(raid_opening_route_inputs(
            config,
            game,
            edges[index].action,
            routes,
        )?);
    }
    let alternatives = tactical
        .as_ref()
        .unwrap_or(&options)
        .iter()
        .filter(|(candidate_course, candidate_index, _)| {
            *candidate_index != index
                && proposal.is_none_or(|only| only == (*candidate_course, *candidate_index))
        })
        .map(|(course, index, input)| {
            let mut pair = original.clone();
            pair.extend(input);
            append_coverage(&mut pair, *index)?;
            if let Some(routes) = route_context {
                pair.extend(raid_opening_route_inputs(
                    config,
                    game,
                    edges[*index].action,
                    routes,
                )?);
            }
            Ok(((*course, *index), pair))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Some(RaidOverrideOffers {
        anchor,
        alternatives,
    }))
}

#[derive(Clone, Debug, Serialize, PartialEq)]
struct RaidPlanOffer {
    action: SelfPlayAction,
    #[serde(skip)]
    course: DefenceCourse,
    source_index: usize,
    visits: usize,
    prior: f64,
    inputs: Vec<f32>,
    logit: f64,
}

// Keep the compact menu and its stock choice intact. A diagnostic fork can
// also try the strongest visited alternatives, even within the same intent.
fn raid_plan_contender_indices(edges: &[SelfPlayEdge], menu: &[RaidPlanOffer]) -> Vec<usize> {
    if menu.is_empty() {
        return Vec::new();
    }
    let mut ranked: Vec<_> = edges
        .iter()
        .enumerate()
        .filter(|(i, e)| {
            e.visits > 0
                && matches!(
                    e.action,
                    SelfPlayAction::Shot { .. }
                        | SelfPlayAction::Charge { .. }
                        | SelfPlayAction::Move { .. }
                )
                && !menu.iter().any(|o| o.source_index == *i)
        })
        .collect();
    ranked.sort_by(|(i, a), (j, b)| b.compare(a).then(i.cmp(j)));
    ranked.into_iter().take(2).map(|(i, _)| i).collect()
}

// Every diagnostic offer is encoded with the unmodified native search.
// The deeper tree may nominate an index, never supply its visits or logits.
fn raid_plan_tactical_offers(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    baseline: usize,
    retained: Option<DefenceCourse>,
    model: &LabRaidOutcomeModel,
    indices: impl IntoIterator<Item = usize>,
) -> Result<Vec<RaidPlanOffer>, String> {
    let courses = indices
        .into_iter()
        .map(|i| (DefenceCourse::Tactical, i))
        .collect();
    let rows = raid_plan_policy_features(config, game, edges, baseline, retained, courses)?;
    Ok(rows
        .into_iter()
        .map(|(course, i, inputs)| RaidPlanOffer {
            action: edges[i].action,
            course,
            source_index: i,
            visits: edges[i].visits,
            prior: edges[i].prior,
            logit: model.logits(inputs.iter())[0],
            inputs,
        })
        .collect())
}

fn raid_plan_policy_choice(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    baseline: usize,
    retained: &mut Option<DefenceCourse>,
    model: &LabRaidOutcomeModel,
) -> Result<usize, String> {
    raid_plan_policy_observed(config, game, edges, baseline, retained, model, None)
}

fn raid_plan_policy_observed(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    baseline: usize,
    retained: &mut Option<DefenceCourse>,
    model: &LabRaidOutcomeModel,
    mut trace: Option<&mut Vec<RaidPlanOffer>>,
) -> Result<usize, String> {
    if edges.len() == 1 {
        return Ok(baseline);
    }
    if let Some(kill) = pvp_last_raider_kill(config, &game.board)?
        && let Some(index) = edges.iter().position(|edge| edge.action == kill)
    {
        return Ok(index);
    }
    let mut choice = baseline;
    let mut best = f64::NEG_INFINITY;
    for (course, index, features) in raid_plan_policy_inputs(
        config,
        game,
        edges,
        baseline,
        *retained,
        model.has_hq_shortlist(),
    )? {
        let score = model.logits(features.iter())[0];
        if let Some(offers) = trace.as_deref_mut() {
            offers.push(RaidPlanOffer {
                action: edges[index].action,
                course,
                source_index: index,
                visits: edges[index].visits,
                prior: edges[index].prior,
                inputs: features,
                logit: score,
            });
        }
        if score > best {
            best = score;
            choice = index;
            *retained = Some(course);
        }
    }
    Ok(choice)
}

fn raid_siege_shortlist(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    courses: &[(DefenceCourse, usize)],
    head: &RaidSiegeHead,
) -> Result<Option<(DefenceCourse, usize)>, String> {
    const EXTRA_REPLIES: usize = 8;
    let Some(headquarters) = game
        .board
        .units
        .iter()
        .position(|u| u.id == 1000 && u.hp > 0 && !u.damaged)
    else {
        return Ok(None);
    };
    let actor = |action| match action {
        SelfPlayAction::Shot { actor, .. } | SelfPlayAction::Charge { actor, .. } => actor,
        _ => unreachable!("headquarters helper returns a shot or charge"),
    };
    let Some(shot) = raid_building_shot(config, &game.board, headquarters) else {
        return Ok(None);
    };
    let mut replies: Vec<_> = (0..edges.len())
        .filter(|&index| {
            !matches!(
                edges[index].action,
                SelfPlayAction::Hold | SelfPlayAction::Finish
            ) && !courses.iter().any(|&(_, known)| known == index)
        })
        .collect();
    replies.sort_by(|&a, &b| {
        edges[b]
            .visits
            .cmp(&edges[a].visits)
            .then(edges[b].prior.total_cmp(&edges[a].prior))
    });
    let mut best = None;
    let mut min_risk = f64::INFINITY;
    for index in replies.into_iter().take(EXTRA_REPLIES) {
        let mut branch = game.clone();
        branch.apply(config, edges[index].action)?;
        let risk = if let Some(reply) = raid_building_shot(config, &branch.board, headquarters) {
            head.risk(&raid_siege_inputs(
                config,
                &branch.board,
                branch.side,
                headquarters,
                actor(reply),
            ))
        } else {
            0.
        };
        if risk < min_risk {
            best = Some((DefenceCourse::Intercept(actor(shot)), index));
            min_risk = risk;
        }
        if risk == 0. {
            break;
        }
    }
    Ok(best)
}

fn raid_perimeter_move(
    config: &Config,
    board: &Battle,
    headquarters: &Unit,
    edges: &[SelfPlayEdge],
    courses: &[(DefenceCourse, usize)],
    include_current: bool,
) -> Option<(DefenceCourse, usize)> {
    let raiders = board.own();
    let approach_possible = raiders.iter().any(|&actor| {
        let unit = &board.units[actor];
        let gap = unit.attack_gap(unit.distance_to(headquarters));
        unit.damage_to(headquarters) > 0 && (1..=unit.speed).contains(&gap)
    });
    let mut approaches = Vec::new();
    if approach_possible {
        approaches.extend(
            self_play_candidates(config, board, SelfPlaySide::Attack)
                .into_iter()
                .filter_map(|edge| {
                    let SelfPlayAction::Move { actor, cell } = edge.action else {
                        return None;
                    };
                    let unit = &board.units[actor];
                    let damage = unit.damage_to(headquarters);
                    (damage > 0
                        && !unit.attack_at(unit.distance_to(headquarters))
                        && unit.attack_at(headquarters.distance_from(cell)))
                    .then_some((actor, cell, damage, edge.prior))
                }),
        );
    }
    if include_current
        && let Some(hq) = board.index(&headquarters.uid)
        && let Some(shot) = raid_building_shot(config, board, hq)
    {
        let (actor, cell) = match shot {
            SelfPlayAction::Shot { actor, .. } => (actor, board.units[actor].cell()),
            SelfPlayAction::Charge { actor, cell, .. } => (actor, cell),
            _ => unreachable!("headquarters shot helper returns a shot or charge"),
        };
        let unit = &board.units[actor];
        approaches.push((actor, cell, unit.damage_to(headquarters), 1.));
    }
    if approaches.is_empty() {
        return None;
    }
    // Test several approaches, with at most two cells per raider.
    approaches.sort_by(|a, b| b.2.cmp(&a.2).then(b.3.total_cmp(&a.3)));
    let mut per_raider = BTreeMap::new();
    approaches.retain(|(actor, _, _, _)| {
        let count = per_raider.entry(*actor).or_insert(0);
        *count += 1;
        *count <= 2
    });
    approaches.truncate(8);
    edges
        .iter()
        .enumerate()
        .filter_map(|(index, edge)| {
            let SelfPlayAction::Move { actor, cell } = edge.action else {
                return None;
            };
            if courses.iter().any(|&(_, known)| known == index) {
                return None;
            }
            let guard = &board.units[actor];
            let incoming = raid_volley_at(board, &raiders, guard, cell);
            if incoming >= guard.hp {
                return None;
            }
            let mut target = None;
            let mut cover = 0.;
            let mut strongest = 0.;
            for &(raider, stop, damage, _) in &approaches {
                if !guard.attack_at(cheb(cell, stop)) || guard.attack_at(cheb(guard.cell(), stop)) {
                    continue;
                }
                let enemy = &board.units[raider];
                let hit = guard.damage_to(enemy).min(enemy.hp);
                let threat = f64::from(damage * hit) / f64::from(enemy.hp);
                cover += threat;
                if threat > strongest {
                    strongest = threat;
                    target = Some(raider);
                }
            }
            target.map(|raider| {
                (
                    DefenceCourse::Intercept(raider),
                    index,
                    cover / (1. + f64::from(incoming)),
                )
            })
        })
        .max_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(course, index, _)| (course, index))
}

fn raid_uncompensated_guard_loss(
    config: &Config,
    board: &Battle,
    current: SelfPlayAction,
    proposed: SelfPlayAction,
    guard: usize,
) -> Result<bool, String> {
    let exposure = |action| -> Result<_, String> {
        let mut after = board.clone();
        self_play_apply(config, &mut after, SelfPlaySide::Defence, action)?;
        let mut lethal = BTreeMap::<usize, Vec<SelfPlayImmediateReply>>::new();
        let reply = self_play_attack_reply_observed(config, &after, false, |reply| {
            if reply.lost_guards.contains(&guard)
                && let Some(
                    SelfPlayAction::Shot { actor, .. } | SelfPlayAction::Charge { actor, .. },
                ) = reply.action
            {
                lethal.entry(actor).or_default().push(reply.clone());
            }
        })?;
        Ok((after, reply, lethal))
    };
    let (after, reply, lethal) = exposure(proposed)?;
    if reply.lost_guards.is_empty() {
        return Ok(false);
    }
    let (before, previous_reply, previous_lethal) = exposure(current)?;
    let loss = raid_guard_loss(board, &after, &reply);
    let original_loss = raid_guard_loss(board, &before, &previous_reply);
    if loss > original_loss {
        return Ok(reply.attacker_wins
            || !raid_recovers_lost_material(config, board, &after, &reply, loss.1)?);
    }
    if loss == original_loss && lethal.len() > previous_lethal.len() {
        // The same theoretical casualty becomes harder to avoid when another raider can land it.
        for (actor, replies) in lethal {
            if previous_lethal.contains_key(&actor) {
                continue;
            }
            for reply in replies {
                let lost = raid_guard_loss(board, &after, &reply).1;
                if !raid_recovers_lost_material(config, board, &after, &reply, lost)? {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn raid_recovers_lost_material(
    config: &Config,
    before: &Battle,
    after: &Battle,
    response: &SelfPlayImmediateReply,
    lost: f64,
) -> Result<bool, String> {
    let Some(attack @ (SelfPlayAction::Shot { actor, .. } | SelfPlayAction::Charge { actor, .. })) =
        response.action
    else {
        return Ok(false);
    };
    let mut counter = after.clone();
    self_play_apply(config, &mut counter, SelfPlaySide::Attack, attack)?;
    if self_play_terminal(&counter).is_some() {
        return Ok(false);
    }
    let raiders = before.own();
    for reply in self_play_action_candidates(config, &counter, SelfPlaySide::Defence, false) {
        if matches!(reply.action, SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
            if target == actor)
        {
            let mut exchange = counter.clone();
            self_play_apply(config, &mut exchange, SelfPlaySide::Defence, reply.action)?;
            let gains = raiders
                .iter()
                .map(|&i| lab_value(&before.units[i]) - lab_value(&exchange.units[i]))
                .sum::<f64>();
            if gains >= lost {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn raid_tactical_candidates(
    config: &Config,
    board: &Battle,
    edges: &[SelfPlayEdge],
    selected: usize,
) -> Result<Vec<(f64, usize)>, String> {
    let raiders = board.own();
    let guards = board.attackers().0;
    let play = |action| -> Result<Battle, String> {
        let mut after = board.clone();
        self_play_apply(config, &mut after, SelfPlaySide::Defence, action)?;
        Ok(after)
    };
    let gained = |after: &Battle| -> f64 {
        raiders
            .iter()
            .map(|&i| lab_value(&board.units[i]) - lab_value(&after.units[i]))
            .sum()
    };
    let after = play(edges[selected].action)?;
    if !guards.iter().any(|&i| {
        let target = &after.units[i];
        target.hp > 0
            && raiders
                .iter()
                .map(|&j| &after.units[j])
                .filter(|unit| unit.hp > 0 && unit.attack_at(unit.distance_to(target)))
                .map(|unit| unit.damage_to(target))
                .sum::<i32>()
                >= target.hp
    }) {
        return Ok(Vec::new());
    }
    let response = self_play_attack_reply(config, &after, false)?;
    let [victim] = response.lost_guards.as_slice() else {
        return Ok(Vec::new());
    };
    let lost = lab_value(&board.units[*victim]);
    let earned = gained(&after);
    if earned >= lost {
        return Ok(Vec::new());
    }
    let Some(SelfPlayAction::Shot { actor, .. } | SelfPlayAction::Charge { actor, .. }) =
        response.action
    else {
        return Ok(Vec::new());
    };
    let threatened = &after.units[*victim];
    // Losing the guard can be worth a stronger raider walking into a legal volley.
    if !response.attacker_wins
        && raid_recovers_lost_material(config, board, &after, &response, lost)?
    {
        return Ok(Vec::new());
    }

    let mut shots = BTreeMap::<usize, usize>::new();
    let mut retreats = Vec::new();
    for (i, edge) in edges.iter().enumerate().filter(|(i, _)| *i != selected) {
        match edge.action {
            SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                if target == actor
                    || (after.units[target].hp > 0
                        && after.units[target]
                            .attack_at(after.units[target].distance_to(threatened))) =>
            {
                let entry = shots.entry(target).or_insert(i);
                if edge.prior > edges[*entry].prior {
                    *entry = i;
                }
            }
            SelfPlayAction::Move { actor, cell } if actor == *victim => {
                let exposed = raiders
                    .iter()
                    .map(|&j| &board.units[j])
                    .filter(|u| u.direct_fire_at(u.distance_from(cell)))
                    .map(|u| u.damage_to(threatened))
                    .sum::<i32>();
                retreats.push((i, exposed));
            }
            _ => {}
        }
    }
    let mut shots: Vec<_> = shots.into_iter().collect();
    shots.sort_by(|&(a, i), &(b, j)| {
        (b == actor)
            .cmp(&(a == actor))
            .then(edges[j].prior.total_cmp(&edges[i].prior))
    });
    retreats.sort_by(|&(i, a), &(j, b)| a.cmp(&b).then(edges[j].prior.total_cmp(&edges[i].prior)));
    let candidates = shots
        .into_iter()
        .take(4)
        .map(|(_, i)| i)
        .chain(retreats.into_iter().take(2).map(|(i, _)| i));
    let mut safe = Vec::new();
    for i in candidates {
        let alternative = play(edges[i].action)?;
        let gain = gained(&alternative);
        if gain < earned {
            continue;
        }
        let reply = self_play_attack_reply(config, &alternative, false)?;
        if !reply.attacker_wins
            && reply.lost_guards.is_empty()
            && reply.headquarters_damage <= response.headquarters_damage
        {
            safe.push((gain, i));
        }
    }
    Ok(safe)
}

fn raid_tactical_alternatives(
    config: &Config,
    board: &Battle,
    edges: &[SelfPlayEdge],
    selected: usize,
) -> Result<[Option<(f64, usize)>; 2], String> {
    let mut best = [None, None];
    for (gain, index) in raid_tactical_candidates(config, board, edges, selected)? {
        let kind = usize::from(matches!(edges[index].action, SelfPlayAction::Move { .. }));
        if best[kind].is_none_or(|(most, _)| gain > most) {
            best[kind] = Some((gain, index));
        }
    }
    Ok(best)
}

fn raid_wide_teacher_options(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    [selected, baseline]: [usize; 2],
    course: Option<DefenceCourse>,
) -> Result<Vec<usize>, String> {
    let mut tactics = raid_tactical_candidates(config, &game.board, edges, selected)?;
    let payout = raid_late_payout_option(config, game, edges, [selected, baseline], course, &[])?;
    if tactics.is_empty() && payout.is_none() {
        return Ok(Vec::new());
    }
    tactics.sort_by(|(a, _), (b, _)| b.total_cmp(a));
    let courses = raid_defence_courses(config, game, edges, baseline, course)?;
    let mut seen = BTreeSet::from([selected]);
    // Reserve room for position changes as well as counterfire. The full rollout decides.
    let retreat = tactics
        .iter()
        .find(|(_, index)| matches!(edges[*index].action, SelfPlayAction::Move { .. }));
    let shot = tactics.iter().find(|(_, index)| {
        matches!(
            edges[*index].action,
            SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
        )
    });
    Ok(payout
        .into_iter()
        .chain(retreat.map(|(_, index)| *index))
        .chain(shot.map(|(_, index)| *index))
        .chain(
            courses
                .into_iter()
                .filter(|(course, _)| {
                    matches!(
                        course,
                        DefenceCourse::Intercept(_) | DefenceCourse::Garrison
                    )
                })
                .map(|(_, index)| index),
        )
        .chain(tactics.into_iter().map(|(_, index)| index))
        .chain(std::iter::once(baseline))
        .filter(|&index| seen.insert(index))
        .take(5)
        .collect())
}

fn raid_opening_plan_options(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    selected: usize,
) -> Vec<usize> {
    let routes = raid_opening_routes(config, game);
    raid_opening_plan_options_for(game, edges, selected, &routes)
}

const RAID_EARLY_PRESSURE_LIMIT: usize = 5;
const RAID_OPENING_ROUTE_COUNT: usize = 3;
const RAID_OPENING_ROUTE_WIDTH: usize = 10;
const RAID_OPENING_ROUTE_FIELDS: usize = RAID_OPENING_ROUTE_COUNT * RAID_OPENING_ROUTE_WIDTH;

struct RaidOpeningRoute {
    actor: usize,
    target: usize,
    cell: [i32; 2],
    turns: usize,
}

fn raid_opening_routes(config: &Config, game: &RaidGame) -> Vec<RaidOpeningRoute> {
    if game.board.pvp_score().is_none_or(|score| score.stars != 0) {
        return Vec::new();
    }
    raid_opening_routes_toward(config, game, |_| true)
}

fn raid_opening_routes_toward(
    config: &Config,
    game: &RaidGame,
    target: impl Fn(usize) -> bool,
) -> Vec<RaidOpeningRoute> {
    let board = &game.board;
    // The opening model only sees zero stars, but a scheduled defence can
    // screen approaches to the next payout threshold later in the raid.
    let Some(score) = board.pvp_score() else {
        return Vec::new();
    };
    let attack_edges = self_play_candidates(config, board, SelfPlaySide::Attack);
    let mut objectives = BTreeSet::new();
    game.memory
        .attack
        .proposals_toward(config, board, &attack_edges, board.own(), score, target)
        .into_iter()
        .filter_map(|proposal| {
            let SelfPlayAction::Move { actor, cell } = proposal.action else {
                return None;
            };
            (objectives.insert(proposal.target)).then_some(RaidOpeningRoute {
                actor,
                cell,
                target: proposal.target,
                turns: proposal.turns,
            })
        })
        .take(RAID_OPENING_ROUTE_COUNT)
        .collect()
}

fn raid_payout_approach_routes(config: &Config, game: &RaidGame) -> Vec<RaidOpeningRoute> {
    let mut routes = raid_opening_routes_toward(config, game, |target| {
        raid_payout_building(&game.board.units[target])
    });
    routes.retain(|route| route.turns <= 8);
    routes
}

fn raid_opening_plan_options_for(
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    selected: usize,
    routes: &[RaidOpeningRoute],
) -> Vec<usize> {
    let board = &game.board;
    let raiders = board.own();
    let cover_gain = |guard: &Unit, cell: [i32; 2], raider: &Unit, waypoint: [i32; 2]| {
        let gap = |from| guard.attack_gap(cheb(from, waypoint));
        let current = gap(guard.cell());
        let arrival = gap(cell);
        let blocks_route = cell == waypoint;
        if guard.damage_to(raider) <= 0 || !blocks_route && arrival >= current {
            return 0.;
        }
        let hit = f64::from(guard.damage_to(raider).min(raider.hp)) / f64::from(raider.hp);
        let exposure = raid_volley_at(board, &raiders, guard, cell);
        if exposure >= guard.hp {
            return 0.;
        }
        let gain = 1. / (1. + f64::from(arrival)) - 1. / (1. + f64::from(current));
        (f64::from(blocks_route) + hit * gain) / (1. + f64::from(exposure))
    };
    let mut used = BTreeSet::from([selected]);
    let mut options = Vec::new();
    for route in routes {
        let enemy = &board.units[route.actor];
        let best = edges
            .iter()
            .enumerate()
            .filter_map(|(index, edge)| {
                let SelfPlayAction::Move { actor, cell } = edge.action else {
                    return None;
                };
                let gain = cover_gain(&board.units[actor], cell, enemy, route.cell);
                (gain > 0. && !used.contains(&index)).then_some((index, gain, edge.prior))
            })
            .max_by(|a, b| {
                a.1.total_cmp(&b.1)
                    .then(a.2.total_cmp(&b.2))
                    .then(b.0.cmp(&a.0))
            });
        if let Some((index, _, _)) = best {
            used.insert(index);
            options.push(index);
        }
    }
    options
}

fn raid_opening_route_inputs(
    config: &Config,
    game: &RaidGame,
    action: SelfPlayAction,
    routes: &[RaidOpeningRoute],
) -> Result<Vec<f32>, String> {
    let mut after = game.board.clone();
    self_play_apply(config, &mut after, game.side, action)?;
    let map = after.collisions(config);
    let (mut defenders, guns) = after.attackers();
    defenders.extend(guns);
    let mut fields = Vec::with_capacity(RAID_OPENING_ROUTE_FIELDS);
    for route in routes {
        let actor = &after.units[route.actor];
        let target = &after.units[route.target];
        let health = actor.hp.max(0) as f32;
        let has_route = actor.own
            && health > 0.
            && Battle::free(&map, route.cell)
            && trace(
                &map,
                actor.cell(),
                route.cell,
                actor.speed,
                after.movement_heavy(actor),
            )
            .is_some_and(|path| path.len() > 1 && path.len() - 1 <= actor.speed as usize);
        let risk = |cell| {
            raid_volley_at(&after, &defenders, actor, cell).min(actor.hp.max(0)) as f32
                / health.max(1.)
        };
        let threats = defenders
            .iter()
            .filter(|&&index| {
                let defender = &after.units[index];
                defender.attack_at(defender.distance_from(route.cell))
                    && defender.damage_to(actor) > 0
            })
            .count();
        let distance = actor.attack_gap(target.distance_from(route.cell));
        fields.extend([
            1.,
            f32::from(target.id == 1000),
            route.turns.min(16) as f32 / 16.,
            f32::from(has_route),
            health / actor.hp_max.max(1) as f32,
            risk(actor.cell()),
            risk(route.cell),
            threats.min(8) as f32 / 8.,
            distance.min(32) as f32 / 32.,
            target.hp.max(0) as f32 / target.hp_max.max(1) as f32,
        ]);
    }
    fields.resize(RAID_OPENING_ROUTE_FIELDS, 0.);
    Ok(fields)
}

fn raid_early_pressure_options(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    anchor: usize,
    routes: &[RaidOpeningRoute],
) -> Result<Vec<usize>, String> {
    let nominees = raid_opening_plan_options_for(game, edges, anchor, routes);
    if nominees.is_empty() {
        return Ok(nominees);
    }
    let before = raid_opening_route_inputs(config, game, edges[anchor].action, routes)?;
    let mut options = Vec::new();
    for index in nominees {
        let after = raid_opening_route_inputs(config, game, edges[index].action, routes)?;
        let improves = before
            .chunks_exact(RAID_OPENING_ROUTE_WIDTH)
            .zip(after.chunks_exact(RAID_OPENING_ROUTE_WIDTH))
            .any(|(before, after)| {
                // Only intervene if the stock reply leaves the route open and
                // the alternative blocks it or increases fire on its entry cell.
                before[3] > 0. && (after[3] == 0. || after[6] > before[6])
            });
        if improves {
            options.push(index);
        }
    }
    Ok(options)
}

fn raid_tactical_window(
    config: &Config,
    board: &Battle,
    edges: &[SelfPlayEdge],
    selected: usize,
) -> Result<Option<usize>, String> {
    Ok(raid_tactical_alternatives(config, board, edges, selected)?
        .into_iter()
        .flatten()
        .reduce(|first, second| if second.0 > first.0 { second } else { first })
        .map(|(_, index)| index))
}

fn raid_late_teacher_options(
    config: &Config,
    board: &Battle,
    edges: &[SelfPlayEdge],
    selected: usize,
) -> Result<Vec<usize>, String> {
    let mut options = raid_tactical_alternatives(config, board, edges, selected)?
        .into_iter()
        .flatten()
        .map(|(_, index)| index)
        .collect::<Vec<_>>();
    if let Some(headquarters) = lab_headquarters(board)
        && board.own().iter().any(|&i| {
            let raider = &board.units[i];
            let gap = raider.attack_gap(raider.distance_to(headquarters));
            raider.damage_to(headquarters) > 0 && (1..=raider.speed).contains(&gap)
        })
    {
        let known: Vec<_> = std::iter::once(selected)
            .chain(options.iter().copied())
            .map(|index| (DefenceCourse::Tactical, index))
            .collect();
        if let Some((_, index)) =
            raid_perimeter_move(config, board, headquarters, edges, &known, false)
        {
            options.push(index);
        }
    }
    Ok(options)
}

fn raid_late_payout_option(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    [selected, baseline]: [usize; 2],
    course: Option<DefenceCourse>,
    known: &[usize],
) -> Result<Option<usize>, String> {
    let Some(stars) = raid_one_building_from_star(&game.board) else {
        return Ok(None);
    };
    if raid_payable_after_reply(config, game, edges[selected].action)? <= stars {
        return Ok(None);
    }
    let courses = raid_defence_courses(config, game, edges, baseline, course)?;
    let mut seen = BTreeSet::from([selected]);
    seen.extend(known);
    let options = courses
        .into_iter()
        .map(|(_, index)| index)
        .chain(raid_continuation_options(edges, selected, baseline));
    for index in options.filter(|index| seen.insert(*index)) {
        if raid_payable_after_reply(config, game, edges[index].action)? <= stars {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn raid_building_attackers(config: &Config, board: &Battle) -> BTreeMap<usize, f64> {
    let mut threats = BTreeMap::<usize, f64>::new();
    for edge in self_play_action_candidates(config, board, SelfPlaySide::Attack, false) {
        let (SelfPlayAction::Shot { actor, target } | SelfPlayAction::Charge { actor, target, .. }) =
            edge.action
        else {
            continue;
        };
        let building = &board.units[target];
        if raid_payout_building(building) && board.units[actor].damage_to(building) > 0 {
            threats
                .entry(actor)
                .and_modify(|score| *score = score.max(edge.prior))
                .or_insert(edge.prior);
        }
    }
    threats
}

#[derive(Clone, Copy, Debug)]
enum RaidBuildingGuardScope {
    All,
    Objectives,
}

fn raid_unanswered_building_attacks(
    config: &Config,
    board: &Battle,
    scope: RaidBuildingGuardScope,
) -> Result<BTreeSet<(usize, usize)>, String> {
    let mut threats = BTreeSet::new();
    let score = match scope {
        RaidBuildingGuardScope::All => None,
        RaidBuildingGuardScope::Objectives => board.pvp_score(),
    };
    let threshold = board
        .pvp
        .as_ref()
        .and_then(|pvp| pvp.destruction_percent)
        .unwrap_or(30);
    for edge in self_play_action_candidates(config, board, SelfPlaySide::Attack, false) {
        let (SelfPlayAction::Shot { actor, target } | SelfPlayAction::Charge { actor, target, .. }) =
            edge.action
        else {
            continue;
        };
        let building = &board.units[target];
        if !raid_payout_building(building) || threats.contains(&(actor, target)) {
            continue;
        }
        if let Some(score) = score
            && building.id != 1000
        {
            let mut next = score;
            next.record_destroyed(building, threshold);
            if next.stars <= score.stars {
                continue;
            }
        }
        let mut after = board.clone();
        self_play_apply(config, &mut after, SelfPlaySide::Attack, edge.action)?;
        if after.units[target].hp >= board.units[target].hp || after.units[actor].hp <= 0 {
            continue;
        }
        let mut answered = false;
        let raider = &after.units[actor];
        let (guards, guns) = after.attackers();
        let damage_bound: i32 = guards
            .into_iter()
            .chain(guns)
            .map(|index| &after.units[index])
            .filter(|unit| unit.volley_gap(unit.distance_to(raider)) == 0)
            .map(|unit| unit.damage_to(raider))
            .sum();
        if self_play_terminal(&after).is_none() && damage_bound >= raider.hp {
            for reply in self_play_action_candidates(config, &after, SelfPlaySide::Defence, false) {
                if matches!(reply.action, SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                    if target == actor)
                {
                    let mut defended = after.clone();
                    self_play_apply(config, &mut defended, SelfPlaySide::Defence, reply.action)?;
                    if defended.units[actor].hp <= 0 {
                        answered = true;
                        break;
                    }
                }
            }
        }
        if !answered {
            threats.insert((actor, target));
        }
    }
    Ok(threats)
}

fn raid_opens_unanswered_building_attack(
    config: &Config,
    board: &Battle,
    current: SelfPlayAction,
    proposed: SelfPlayAction,
    scope: RaidBuildingGuardScope,
) -> Result<bool, String> {
    let threats = |action| {
        let mut next = board.clone();
        self_play_apply(config, &mut next, SelfPlaySide::Defence, action)?;
        raid_unanswered_building_attacks(config, &next, scope)
    };
    let after = threats(proposed)?;
    if after.is_empty() {
        return Ok(false);
    }
    let before = threats(current)?;
    Ok(after.len() > before.len() && before.is_subset(&after))
}

fn raid_building_pressure_option(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    selected: usize,
    known: &[usize],
) -> Result<Option<usize>, String> {
    if !game
        .board
        .pvp_score()
        .is_some_and(|score| score.headquarters && score.stars < 3)
    {
        return Ok(None);
    }
    let mut after = game.clone();
    after.apply(config, edges[selected].action)?;
    if self_play_terminal(&after.board).is_some() {
        return Ok(None);
    }
    let mut threats: Vec<_> = raid_building_attackers(config, &after.board)
        .into_iter()
        .collect();
    threats.sort_by(|(a, ap), (b, bp)| bp.total_cmp(ap).then(a.cmp(b)));
    for (actor, _) in threats.into_iter().take(2) {
        if let Some(index) = raid_course_action(
            config,
            &game.board,
            &game.memory.garrison,
            edges,
            DefenceCourse::Intercept(actor),
        )? && index != selected
            && !known.contains(&index)
        {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn raid_loses_building_counterfire(
    config: &Config,
    game: &RaidGame,
    current: SelfPlayAction,
    proposed: SelfPlayAction,
) -> Result<bool, String> {
    let play = |action| {
        let mut next = game.clone();
        next.apply(config, action)?;
        Ok::<_, String>(next.board)
    };
    let proposed = play(proposed)?;
    if self_play_terminal(&proposed).is_some() {
        return Ok(false);
    }
    let threats = raid_building_attackers(config, &proposed);
    if threats.is_empty() {
        return Ok(false);
    }
    let current = play(current)?;
    let counterfire =
        |board: &Battle| self_play_action_candidates(config, board, SelfPlaySide::Defence, false);
    let original_counters = counterfire(&current);
    let proposed_counters = counterfire(&proposed);
    let lethal = |board: &Battle, edges: &[SelfPlayEdge], shooter: usize| {
        if board.units[shooter].hp <= 0 {
            return Ok(true);
        }
        for edge in edges.iter().filter(|edge| matches!(
            edge.action, SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                if target == shooter
        )) {
            let mut reply = board.clone();
            self_play_apply(config, &mut reply, SelfPlaySide::Defence, edge.action)?;
            if reply.units[shooter].hp <= 0 {
                return Ok(true);
            }
        }
        Ok::<_, String>(false)
    };
    for shooter in threats.into_keys() {
        if lethal(&current, &original_counters, shooter)?
            && !lethal(&proposed, &proposed_counters, shooter)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn raid_search_attacker_reply(
    config: &Config,
    value: &LabSelfPlayValue,
    policy: &LabSelfPlayPolicy,
    game: &RaidGame,
    defence: SelfPlayAction,
    simulations: usize,
) -> Result<Option<SelfPlayAction>, String> {
    let mut branch = game.clone();
    branch.apply(config, defence)?;
    if self_play_search_terminal(config, &branch.board).is_some() {
        return Ok(None);
    }
    let (mut root, _) = self_play_root(
        config,
        &branch.board,
        SelfPlaySide::Attack,
        SelfPlayNode::default(),
        Some(policy),
        false,
        &mut SelfPlayRng(0),
    );
    let reply = raid_search_root(
        config,
        &branch.board,
        SelfPlaySide::Attack,
        &mut root,
        &mut branch.history,
        value,
        simulations,
    )?;
    Ok(Some(root.edges[reply].action))
}

fn raid_plan_choice(
    config: &Config,
    value: &LabSelfPlayValue,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    baseline: usize,
    retained: &mut Option<DefenceCourse>,
    options: RaidPlanOptions<'_>,
) -> Result<RaidPlanChoice, String> {
    let RaidPlanOptions {
        mode,
        extra_course,
        search_attacker_reply,
        outcome_ranker,
        mut trace,
    } = options;
    let outcome_ranker = outcome_ranker.map(|(model, strategy)| {
        let payouts =
            raid_search_terms(config, &game.board).unwrap_or(RAID_STAR_UTILITY.map(i128::from));
        let scale = payouts
            .iter()
            .map(|n| n.unsigned_abs())
            .max()
            .unwrap_or(1)
            .max(1) as f64;
        (model, strategy, payouts.map(|n| n as f64 / scale))
    });
    if edges.len() == 1 {
        return Ok(RaidPlanChoice {
            edge: baseline,
            shortlist: None,
        });
    }
    if let Some(kill) = pvp_last_raider_kill(config, &game.board)?
        && let Some(index) = edges.iter().position(|edge| edge.action == kill)
    {
        return Ok(RaidPlanChoice {
            edge: index,
            shortlist: None,
        });
    }
    if mode == RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::GuardedGoalBranches) {
        let standard = RaidPlanSearchMode::Siege { shortlist: false };
        let mut original_course = *retained;
        let original = raid_plan_choice(
            config,
            value,
            game,
            edges,
            baseline,
            &mut original_course,
            RaidPlanOptions {
                mode: standard,
                extra_course,
                search_attacker_reply,
                outcome_ranker: None,
                trace: None,
            },
        )?;
        let mut proposed_course = *retained;
        let proposed = raid_plan_choice(
            config,
            value,
            game,
            edges,
            baseline,
            &mut proposed_course,
            RaidPlanOptions {
                mode: RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::GoalBranches),
                extra_course,
                search_attacker_reply,
                outcome_ranker: None,
                trace,
            },
        )?;
        if original.edge != proposed.edge || original_course != proposed_course {
            for buildings in [true, false] {
                let estimate = |edge: usize, course: Option<DefenceCourse>| {
                    raid_plan_line(
                        config,
                        value,
                        game,
                        course.unwrap_or(DefenceCourse::Tactical),
                        edges[edge].action,
                        buildings,
                        standard,
                        None,
                    )
                    .map(|line| line.value)
                };
                if estimate(proposed.edge, proposed_course)?
                    > estimate(original.edge, original_course)?
                {
                    *retained = original_course;
                    return Ok(original);
                }
            }
        }
        *retained = proposed_course;
        return Ok(proposed);
    }
    let mut courses = raid_defence_courses(config, game, edges, baseline, *retained)?;
    if let Some((course, index)) = extra_course
        && !courses.iter().any(|&(_, offered)| offered == index)
    {
        courses.push((course, index));
    }
    let siege = mode.extends_siege();
    let (near_headquarters, approaching) = if matches!(mode, RaidPlanSearchMode::SiegeExperiment(_))
        && let Some(hq) = lab_headquarters(&game.board)
    {
        let raiders = game.board.own();
        (
            raiders.iter().any(|&i| {
                let unit = &game.board.units[i];
                unit.damage_to(hq) > 0 && unit.attack_at(unit.distance_to(hq))
            }),
            raiders.iter().any(|&i| {
                let unit = &game.board.units[i];
                let gap = unit.attack_gap(unit.distance_to(hq));
                unit.damage_to(hq) > 0 && (1..=unit.speed).contains(&gap)
            }),
        )
    } else {
        (false, false)
    };
    if mode == RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::Wide)
        && (near_headquarters || approaching)
    {
        let mut alternatives: Vec<_> = (0..edges.len())
            .filter(|&i| edges[i].visits > 0 && !courses.iter().any(|&(_, known)| known == i))
            .collect();
        alternatives.sort_by(|&a, &b| {
            edges[b]
                .visits
                .cmp(&edges[a].visits)
                .then(edges[b].prior.total_cmp(&edges[a].prior))
        });
        courses.extend(
            alternatives
                .into_iter()
                .take(3)
                .map(|i| (DefenceCourse::Tactical, i)),
        );
    }
    if mode == RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::Perimeter)
        && approaching
        && let Some(headquarters) = lab_headquarters(&game.board)
        && let Some(choice) =
            raid_perimeter_move(config, &game.board, headquarters, edges, &courses, false)
    {
        courses.push(choice);
    }
    let track_payout = matches!(
        mode,
        RaidPlanSearchMode::SiegeExperiment(
            RaidSiegeExperiment::NextStar | RaidSiegeExperiment::PayoutRescue,
        )
    );
    let mut payouts = BTreeMap::new();
    if track_payout {
        for &(_, index) in &courses {
            if let std::collections::btree_map::Entry::Vacant(slot) = payouts.entry(index) {
                slot.insert(raid_payable_after_reply(config, game, edges[index].action)?);
            }
        }
    }
    let mut shortlist =
        if mode == RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::PayoutRescue) {
            let current = game.board.pvp_score().ok_or("Missing raid score")?.stars;
            if payouts.values().all(|&stars| stars > current) {
                // A committed line that loses a payable star needs an escape
                // route outside its usual shortlist, including unvisited moves.
                let mut candidates: Vec<_> = (0..edges.len())
                    .filter(|i| !payouts.contains_key(i))
                    .collect();
                let is_counter = |index: usize| {
                    matches!(
                        edges[index].action,
                        SelfPlayAction::Shot { .. } | SelfPlayAction::Charge { .. }
                    )
                };
                candidates.sort_by(|&a, &b| {
                    is_counter(b)
                        .cmp(&is_counter(a))
                        .then(edges[b].prior.total_cmp(&edges[a].prior))
                });
                let mut proposed = None;
                let mut cap = payouts
                    .values()
                    .copied()
                    .min()
                    .ok_or("Missing defence course")?;
                for index in candidates.into_iter().take(24) {
                    let stars = raid_payable_after_reply(config, game, edges[index].action)?;
                    if stars < cap {
                        cap = stars;
                        proposed = Some(index);
                    }
                    if cap <= current {
                        break;
                    }
                }
                if let Some(index) = proposed {
                    payouts.insert(index, cap);
                    courses.push((DefenceCourse::Tactical, index));
                }
                proposed
            } else {
                None
            }
        } else if let Some((ranker, LabRaidOutcomeStrategy::Propose, payouts)) = outcome_ranker {
            let mut extras: Vec<_> = (0..edges.len())
                .filter(|&i| edges[i].visits > 0 && !courses.iter().any(|&(_, known)| known == i))
                .collect();
            extras.sort_by(|&a, &b| {
                edges[b]
                    .visits
                    .cmp(&edges[a].visits)
                    .then(edges[b].prior.total_cmp(&edges[a].prior))
            });
            let mut proposal = None;
            let mut risk = f64::INFINITY;
            for index in extras.into_iter().take(6) {
                let payout = ranker.expected_payout(
                    &raid_outcome_features(config, game, &edges[index], ranker.features())?,
                    payouts,
                );
                if payout < risk {
                    proposal = Some(index);
                    risk = payout;
                }
            }
            if let Some(index) = proposal {
                courses.push((DefenceCourse::Tactical, index));
            }
            proposal
        } else if let RaidPlanSearchMode::Siege { shortlist: true } = mode
            && let Some(head) = &value.pvp_siege_head
            && let Some(reply) = raid_siege_shortlist(config, game, edges, &courses, head)?
        {
            courses.push(reply);
            Some(reply.1)
        } else {
            None
        };
    let mut choice = baseline;
    let mut best = (u32::MAX, f64::INFINITY, f64::INFINITY);
    let mut forecasts = Vec::new();
    for (course, index) in courses {
        let action = edges[index].action;
        let mut replies = Vec::new();
        let mut siege_shots = 0;
        let mut retargeted_payouts = Vec::new();
        let immediate = near_headquarters
            && matches!(
                mode,
                RaidPlanSearchMode::SiegeExperiment(
                    RaidSiegeExperiment::Immediate | RaidSiegeExperiment::Stars
                )
            );
        let (early_honor, early_stars) = if immediate {
            let mut branch = game.clone();
            branch.apply(config, action)?;
            let payout = raid_official_payout(config, &branch.board)
                .or_else(|| raid_available_payout(config, &branch.board, SelfPlaySide::Attack));
            let (mut honor, mut stars) = payout.map_or((f64::NEG_INFINITY, 0), |payout| {
                (
                    raid_search_payout(config, &branch.board, payout),
                    payout.stars,
                )
            });
            if let Some(line) = raid_immediate_siege(config, &branch)? {
                honor = honor.max(line.honor);
                stars = stars.max(line.payable_stars);
            }
            (honor, stars)
        } else {
            (f64::NEG_INFINITY, 0)
        };
        let stars = if track_payout {
            payouts[&index]
        } else if mode == RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::Stars) {
            early_stars
        } else {
            0
        };
        let strategic_replies =
            mode == RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::StrategicReplies);
        let goal_branches =
            mode == RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::GoalBranches);
        let replan = strategic_replies
            || goal_branches
            || mode == RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::ReplySearch)
            || (near_headquarters || approaching)
                && mode == RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::Replan);
        let (mut cost, secondary) = if mode == RaidPlanSearchMode::Adaptive || replan {
            let mut branch = game.clone();
            branch.apply(config, action)?;
            let cost = RaidCounterSearch {
                config,
                value,
                siege: replan,
                strategic_replies,
                goal_branches,
            }
            .attack(
                &branch,
                course,
                2,
                best.1,
                trace.is_some().then_some(&mut replies),
            )?;
            (cost, 0.)
        } else {
            let buildings = raid_plan_line(config, value, game, course, action, true, mode, None)?;
            siege_shots += buildings.siege_shots;
            retargeted_payouts.extend(buildings.retargeted_payouts);
            replies.extend(buildings.reply);
            if stars == best.0 && buildings.value > best.1 {
                (buildings.value, f64::INFINITY)
            } else {
                let army = raid_plan_line(config, value, game, course, action, false, mode, None)?;
                siege_shots += army.siege_shots;
                retargeted_payouts.extend(army.retargeted_payouts);
                replies.extend(army.reply);
                (
                    buildings.value.max(army.value),
                    buildings.value + army.value,
                )
            }
        };
        if let Some((policy, simulations)) = search_attacker_reply
            && let Some(reply) =
                raid_search_attacker_reply(config, value, policy, game, action, simulations)?
            && !replies.contains(&reply)
        {
            let line =
                raid_plan_line(config, value, game, course, action, true, mode, Some(reply))?;
            siege_shots += line.siege_shots;
            retargeted_payouts.extend(line.retargeted_payouts);
            replies.push(reply);
            cost = cost.max(line.value);
        }
        let score = (stars, cost.max(early_honor), secondary);
        if outcome_ranker.is_some_and(|(_, strategy, _)| strategy == LabRaidOutcomeStrategy::Rerank)
        {
            forecasts.push((course, index, score.1));
        }
        if let Some(trace) = trace.as_deref_mut() {
            let (immediate_siege_honor, immediate_siege_shots) = if siege {
                let mut after = game.clone();
                after.apply(config, action)?;
                let (honor, shots) = raid_siege_payout(config, &after)?;
                (honor.is_finite().then_some(honor), shots)
            } else {
                (None, 0)
            };
            trace.push(RaidPlanPrediction {
                course,
                action,
                considered_replies: replies,
                worst_honor: score.1,
                siege_shots,
                retargeted_payouts,
                immediate_siege_honor,
                immediate_siege_shots,
            });
        }
        if score < best {
            best = score;
            choice = index;
            *retained = Some(course);
        }
    }
    if let Some((ranker, LabRaidOutcomeStrategy::Rerank, payouts)) = outcome_ranker {
        let baseline = choice;
        let secured = raid_payable_after_reply(config, game, edges[baseline].action)?;
        let original = raid_outcome_features(config, game, &edges[baseline], ranker.features())?;
        let current = if ranker.comparative() {
            0.
        } else {
            ranker.expected_payout(&original, payouts)
        };
        let mut gain_required = if ranker.comparative() { 0.62 } else { 0.16 };
        for (course, index, cost) in forecasts {
            if index != baseline
                && cost <= best.1 + 0.12
                && raid_payable_after_reply(config, game, edges[index].action)? <= secured
            {
                let inputs = raid_outcome_features(config, game, &edges[index], ranker.features())?;
                let gain = if ranker.comparative() {
                    ranker.preference(&inputs, &original)
                } else {
                    current - ranker.expected_payout(&inputs, payouts)
                };
                if gain > gain_required {
                    gain_required = gain;
                    choice = index;
                    *retained = Some(course);
                }
            }
        }
    }
    if mode == RaidPlanSearchMode::SiegeExperiment(RaidSiegeExperiment::TacticalWindow)
        && let Some(course) = *retained
        && let Some(index) = raid_tactical_window(config, &game.board, edges, choice)?
    {
        let current = edges[choice].action;
        let proposed = edges[index].action;
        let payable = raid_payable_after_reply(config, game, current)?;
        let predicted = raid_payable_after_reply(config, game, proposed)?;
        let mut compatible = predicted <= payable;
        for targets_buildings in [true, false] {
            if !compatible {
                break;
            }
            let base = raid_plan_line(
                config,
                value,
                game,
                course,
                current,
                targets_buildings,
                mode,
                None,
            )?;
            let next = raid_plan_line(
                config,
                value,
                game,
                course,
                proposed,
                targets_buildings,
                mode,
                None,
            )?;
            compatible = next.value <= base.value;
        }
        shortlist = Some(index);
        if compatible {
            choice = index;
        }
    }
    if let Some((ranker, strategy, payouts)) = outcome_ranker
        && matches!(
            strategy,
            LabRaidOutcomeStrategy::RefinePosition | LabRaidOutcomeStrategy::VerifyProposal
        )
        && let Some(course) = *retained
    {
        let action = edges[choice].action;
        let verify = strategy == LabRaidOutcomeStrategy::VerifyProposal;
        let mut alternatives: Vec<_> = edges
            .iter()
            .enumerate()
            .filter(|(index, edge)| {
                if verify {
                    *index != choice && edge.visits > 0
                } else {
                    raid_nearby_execution(action, edge.action)
                }
            })
            .collect();
        if verify {
            alternatives.sort_by(|(_, a), (_, b)| {
                b.visits.cmp(&a.visits).then(b.prior.total_cmp(&a.prior))
            });
            // Ask about distinct targets and movers rather than spending every
            // proposal on different cells for the same unit.
            let mut distinct = BTreeSet::new();
            alternatives.retain(|(_, edge)| {
                distinct.insert(raid_deep_action_kind(&game.board, edge.action))
            });
        }
        if !alternatives.is_empty() {
            let original = raid_outcome_features(config, game, &edges[choice], ranker.features())?;
            let comparative = ranker.comparative();
            let expected = if comparative {
                0.
            } else {
                ranker.expected_payout(&original, payouts)
            };
            let mut gain_required = if comparative { 0.62 } else { 0. };
            for (index, edge) in alternatives.into_iter().take(8) {
                let input = raid_outcome_features(config, game, edge, ranker.features())?;
                let gain = if comparative {
                    ranker.preference(&input, &original)
                } else {
                    expected - ranker.expected_payout(&input, payouts)
                };
                if gain > gain_required {
                    gain_required = gain;
                    shortlist = Some(index);
                }
            }
            if let Some(index) = shortlist {
                let alternative = edges[index].action;
                let earlier = raid_payable_after_reply(config, game, action)?;
                let payable = raid_payable_after_reply(config, game, alternative)?;
                let mut admissible = payable <= earlier;
                let mut improves = payable < earlier;
                for attack_buildings in [true, false] {
                    if !admissible {
                        break;
                    }
                    let original = raid_plan_line(
                        config,
                        value,
                        game,
                        course,
                        action,
                        attack_buildings,
                        mode,
                        None,
                    )?;
                    let tested = raid_plan_line(
                        config,
                        value,
                        game,
                        course,
                        alternative,
                        attack_buildings,
                        mode,
                        None,
                    )?;
                    admissible = tested.value <= original.value;
                    improves |= tested.value < original.value;
                }
                if admissible && (!verify || improves) {
                    choice = index;
                }
            }
        }
    }
    Ok(RaidPlanChoice {
        edge: choice,
        shortlist,
    })
}

fn raid_strategic_reply_candidates(
    config: &Config,
    game: &RaidGame,
    edges: &[SelfPlayEdge],
    greedy: usize,
) -> Result<Vec<(usize, Option<usize>)>, String> {
    let board = &game.board;
    let Some(score) = board.pvp_score() else {
        return Ok(Vec::new());
    };
    let mut plan = game.memory.attack.clone();
    plan.observe(board);
    let proposals =
        plan.proposals_targeting(config, board, edges, board.own(), score, |_, unit| {
            crate::pvp::eligible(unit) || unit.kind == "unit" && unit.attack > 0
        });
    let reference =
        raid_project_objective_action(config, board, SelfPlaySide::Attack, edges[greedy].action)?;
    let acceptable_cost = (raid_reply_cost(config, board, &reference) + 0.125).min(0.875);
    let mut seen = [false; 3];
    let mut choices = Vec::new();
    for proposal in proposals {
        let goal = match &board.units[proposal.target] {
            unit if unit.id == 1000 => 0,
            unit if unit.kind == "unit" => 1,
            _ => 2,
        };
        if seen[goal] {
            continue;
        }
        let branch =
            raid_project_objective_action(config, board, SelfPlaySide::Attack, proposal.action)?;
        if raid_reply_cost(config, board, &branch) > acceptable_cost {
            continue;
        }
        let index = edges
            .iter()
            .position(|edge| edge.action == proposal.action)
            .ok_or("Strategic counterattack must come from the legal root actions")?;
        seen[goal] = true;
        choices.push((index, Some(proposal.target)));
        if choices.len() == seen.len() {
            break;
        }
    }
    Ok(choices)
}

struct RaidCounterSearch<'a> {
    config: &'a Config,
    value: &'a LabSelfPlayValue,
    siege: bool,
    strategic_replies: bool,
    goal_branches: bool,
}

impl RaidCounterSearch<'_> {
    fn attack(
        &self,
        game: &RaidGame,
        course: DefenceCourse,
        rounds: usize,
        ceiling: f64,
        mut trace: Option<&mut Vec<SelfPlayAction>>,
    ) -> Result<f64, String> {
        let board = &game.board;
        if let Some(value) = self_play_search_terminal(self.config, board) {
            return Ok(value);
        }
        if game
            .history
            .get(&self_play_position(board, game.side))
            .copied()
            .unwrap_or(0)
            >= 2
        {
            return Ok(self_play_estimate(
                self.config,
                board,
                game.side,
                Some(self.value),
            ));
        }
        let mut worst = raid_available_payout(self.config, board, SelfPlaySide::Attack)
            .map_or(f64::NEG_INFINITY, |payout| {
                raid_search_payout(self.config, board, payout)
            });
        if worst >= ceiling {
            return Ok(worst);
        }
        let edges = self_play_candidates(self.config, board, SelfPlaySide::Attack);
        let greedy = raid_best_edge(&edges, |action| action != SelfPlayAction::Finish)
            .ok_or("Missing attack action")?;
        if self.goal_branches {
            let mut replies = BTreeMap::<usize, Vec<_>>::new();
            for strategy in RaidAttackStrategy::ALL {
                let mut memory = game.memory.attack.clone();
                let option =
                    strategy.choose(self.config, board, &edges, greedy, &mut memory, false)?;
                memory.target = option.target;
                replies
                    .entry(option.edge)
                    .or_default()
                    .push((Some(strategy), memory));
            }
            replies
                .entry(greedy)
                .or_default()
                .push((None, game.memory.attack.clone()));
            for (index, plans) in replies {
                let action = edges[index].action;
                if let Some(trace) = trace.as_deref_mut() {
                    trace.push(action);
                }
                let mut after = game.clone();
                after.apply(self.config, action)?;
                let score =
                    if let Some(terminal) = self_play_search_terminal(self.config, &after.board) {
                        terminal
                    } else {
                        self.defend_goals(&after, course, worst, &plans)?
                    };
                worst = worst.max(score);
                if worst >= ceiling {
                    break;
                }
            }
            return Ok(worst);
        }
        let fight = raid_best_edge(&edges, |action| {
            matches!(action,
                SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                    if board.units[target].kind == "unit"
            )
        });
        let headquarters = self
            .siege
            .then(|| {
                raid_best_edge(&edges, |action| {
                    matches!(action,
                    SelfPlayAction::Shot { target, .. } | SelfPlayAction::Charge { target, .. }
                        if board.units[target].id == 1000)
                })
            })
            .flatten();
        let mut route = game.memory.attack.clone();
        let attack_buildings = route.choose(self.config, board, &edges, greedy)?;
        let mut candidates: Vec<_> = [headquarters, Some(attack_buildings), fight, Some(greedy)]
            .into_iter()
            .flatten()
            .map(|index| (index, None))
            .collect();
        if self.strategic_replies && rounds > 1 {
            candidates.extend(raid_strategic_reply_candidates(
                self.config,
                game,
                &edges,
                greedy,
            )?);
        }
        let mut tried = Vec::new();
        for (index, target) in candidates {
            let action = edges[index].action;
            if tried.contains(&action) {
                continue;
            }
            tried.push(action);
            if let Some(trace) = trace.as_deref_mut() {
                trace.push(action);
            }
            let mut after = game.clone();
            if let Some(target) = target {
                after.memory.attack = route.clone();
                after.memory.attack.target = Some(target);
            } else if index == attack_buildings {
                after.memory.attack = route.clone();
            }
            after.apply(self.config, action)?;
            let score = self.reply_value(&after, course, rounds, worst)?;
            worst = worst.max(score);
            if worst >= ceiling {
                break;
            }
        }
        Ok(worst)
    }

    fn reply_value(
        &self,
        after: &RaidGame,
        course: DefenceCourse,
        rounds: usize,
        floor: f64,
    ) -> Result<f64, String> {
        if let Some(value) = self_play_search_terminal(self.config, &after.board) {
            return Ok(value);
        }
        if rounds > 1 {
            return self.defend(after, course, rounds - 1, floor);
        }
        let estimate = self_play_estimate(self.config, &after.board, after.side, Some(self.value));
        if self.siege {
            return Ok(estimate.max(raid_siege_payout(self.config, after)?.0));
        }
        Ok(estimate)
    }

    fn defend(
        &self,
        game: &RaidGame,
        course: DefenceCourse,
        rounds: usize,
        floor: f64,
    ) -> Result<f64, String> {
        let board = &game.board;
        if let Some(kill) = pvp_last_raider_kill(self.config, board)? {
            let mut after = game.clone();
            after.apply(self.config, kill)?;
            return self_play_search_terminal(self.config, &after.board)
                .ok_or("Missing final payout".into());
        }
        let edges = self_play_candidates(self.config, board, SelfPlaySide::Defence);
        let baseline = raid_best_edge(&edges, |_| true).ok_or("Missing defence action")?;
        let options = raid_defence_courses(self.config, game, &edges, baseline, Some(course))?;
        let mut best = f64::INFINITY;
        let mut tried = Vec::new();
        for (next, index) in options {
            let action = edges[index].action;
            if tried.contains(&action) {
                continue;
            }
            tried.push(action);
            let mut after = game.clone();
            after.apply(self.config, action)?;
            let cost = self.attack(&after, next, rounds, best, None)?;
            best = best.min(cost);
            if best <= floor {
                break;
            }
        }
        Ok(best)
    }

    fn defend_goals(
        &self,
        game: &RaidGame,
        course: DefenceCourse,
        floor: f64,
        plans: &[(Option<RaidAttackStrategy>, RaidAttackPlan)],
    ) -> Result<f64, String> {
        let board = &game.board;
        if let Some(kill) = pvp_last_raider_kill(self.config, board)? {
            let mut after = game.clone();
            after.apply(self.config, kill)?;
            return self.reply_value(&after, course, 1, floor);
        }
        let edges = self_play_candidates(self.config, board, SelfPlaySide::Defence);
        let baseline = raid_best_edge(&edges, |_| true).ok_or("Missing defence action")?;
        let options = raid_defence_courses(self.config, game, &edges, baseline, Some(course))?;
        let mut best = f64::INFINITY;
        let mut tried = BTreeSet::new();
        for (next, index) in options {
            if !tried.insert(index) {
                continue;
            }
            let mut after = game.clone();
            after.apply(self.config, edges[index].action)?;
            if let Some(terminal) = self_play_search_terminal(self.config, &after.board) {
                best = best.min(terminal);
            } else {
                // The defender only observes the opponent's command.
                // Identical commands must use the same defensive response.
                let board = &after.board;
                let edges = self_play_candidates(self.config, board, SelfPlaySide::Attack);
                let greedy = raid_best_edge(&edges, |action| action != SelfPlayAction::Finish)
                    .ok_or("Missing continuation attack")?;
                let mut worst = raid_available_payout(self.config, board, SelfPlaySide::Attack)
                    .map_or(f64::NEG_INFINITY, |payout| {
                        raid_search_payout(self.config, board, payout)
                    });
                let mut tried_replies = BTreeSet::new();
                for (strategy, memory) in plans {
                    if worst >= best {
                        break;
                    }
                    let mut line = after.clone();
                    line.memory.attack = memory.clone();
                    let reply = if let Some(strategy) = strategy {
                        strategy
                            .choose(
                                self.config,
                                board,
                                &edges,
                                greedy,
                                &mut line.memory.attack,
                                false,
                            )?
                            .edge
                    } else {
                        greedy
                    };
                    if tried_replies.insert(reply) {
                        line.apply(self.config, edges[reply].action)?;
                        worst = worst.max(self.reply_value(&line, next, 1, floor)?);
                    }
                }
                best = best.min(worst);
            }
            if best <= floor {
                break;
            }
        }
        Ok(best)
    }
}
