use std::{path::Path, path::PathBuf};
use warzone_app_client::{
    Scene,
    battle::{
        Checkpoint, LabExports, LabObjective, LabRaidAttackGate, LabRaidAttackMode,
        LabRaidControllerMode, LabRaidDefenceLabels, LabRaidDefender, LabRaidOutcomeModel, LabRaidOutcomeStrategy, LabRaidTeacherJob, RaidPlanSearchMode, RaidSiegeExperiment, LabReanalysis, LabSelfPlay, LabSelfPlayPolicy, LabSelfPlayValue,
        LabSuite, benchmark_lab, compare_raid_depths, evaluate_raid_attack_plans,
        evaluate_raid_controller, evaluate_raid_starts, export_raid_defence_labels, inspect_lab_position,
        inspect_self_play_positions, reanalyze_self_play, run_lab_self_play,
    },
};

enum TournamentDefender {
    Rules,
    Search,
    Budgeted(usize, Option<LabRaidOutcomeModel>),
    Plan(RaidPlanSearchMode),
    OutcomeModel(LabRaidOutcomeModel, LabRaidOutcomeStrategy),
    EndgameTeacher,
    ContactTeacher,
    MatchedTeacher,
    MatchedTactics,
    MatchedPool(Box<LabSelfPlayValue>, Box<LabSelfPlayPolicy>),
    AnchoredTactics(Box<LabSelfPlayValue>, Box<LabSelfPlayPolicy>),
    Weights(Box<LabSelfPlayValue>, Box<LabSelfPlayPolicy>),
}

fn load_raid_tournament(path: &Path) -> Result<Vec<(String, TournamentDefender)>, String> {
    #[derive(serde::Deserialize)]
    struct Entrant {
        name: String,
        #[serde(flatten)]
        controller: Controller,
    }

    #[derive(serde::Deserialize)]
    #[serde(tag = "controller", rename_all = "snake_case")]
    enum Controller {
        Rules,
        Search,
        Budgeted { simulations: usize, model: Option<PathBuf> },
        Siege,
        Experiment { variant: String },
        OutcomeModel { model: PathBuf, #[serde(default)] rerank: bool },
        OutcomePosition { model: PathBuf },
        VerifiedProposal { model: PathBuf },
        OutcomeContact { model: PathBuf },
        GuardedContact { model: PathBuf },
        GuardedExchange { model: PathBuf },
        TacticalOutcome { model: PathBuf },
        GuardedTacticalOutcome { model: PathBuf },
        SelectiveTacticalOutcome { model: PathBuf },
        PressureTacticalOutcome { model: PathBuf },
        EndgameTeacher,
        ContactTeacher,
        MatchedTeacher,
        MatchedTactics,
        MatchedPool { value: PathBuf, policy: PathBuf },
        AnchoredTactics { value: PathBuf, policy: PathBuf },
        Weights { value: PathBuf, policy: PathBuf },
    }

    let data = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let lineup: Vec<Entrant> =
        serde_json::from_slice(&data).map_err(|error| format!("{}: {error}", path.display()))?;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    lineup
        .into_iter()
        .map(|entrant| {
            let defender = match entrant.controller {
                Controller::Rules => TournamentDefender::Rules,
                Controller::Search => TournamentDefender::Search,
                Controller::Budgeted { simulations, model } => TournamentDefender::Budgeted(
                    simulations, model.map(|path| LabRaidOutcomeModel::load(&dir.join(path))).transpose()?,
                ),
                Controller::Siege => TournamentDefender::Plan(RaidPlanSearchMode::Siege { shortlist: false }),
                Controller::Experiment { variant } => TournamentDefender::Plan(RaidPlanSearchMode::SiegeExperiment(
                    RaidSiegeExperiment::parse(&variant).ok_or_else(|| format!("Unknown siege experiment {variant:?}"))?,
                )),
                Controller::OutcomeModel { model, rerank } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    if rerank { LabRaidOutcomeStrategy::Rerank } else { LabRaidOutcomeStrategy::Propose },
                ),
                Controller::OutcomePosition { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::RefinePosition,
                ),
                Controller::VerifiedProposal { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::VerifyProposal,
                ),
                Controller::OutcomeContact { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::ContactPolicy,
                ),
                Controller::GuardedContact { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::GuardedContactPolicy,
                ),
                Controller::GuardedExchange { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::GuardedExchangePolicy,
                ),
                Controller::TacticalOutcome { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::TacticalPolicy,
                ),
                Controller::GuardedTacticalOutcome { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::GuardedTacticalPolicy,
                ),
                Controller::SelectiveTacticalOutcome { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::SelectiveTacticalPolicy,
                ),
                Controller::PressureTacticalOutcome { model } => TournamentDefender::OutcomeModel(
                    LabRaidOutcomeModel::load(&dir.join(model))?,
                    LabRaidOutcomeStrategy::PressureTacticalPolicy,
                ),
                Controller::EndgameTeacher => TournamentDefender::EndgameTeacher,
                Controller::ContactTeacher => TournamentDefender::ContactTeacher,
                Controller::MatchedTeacher => TournamentDefender::MatchedTeacher,
                Controller::MatchedTactics => TournamentDefender::MatchedTactics,
                Controller::MatchedPool { value, policy } => TournamentDefender::MatchedPool(
                    Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                    Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                ),
                Controller::AnchoredTactics { value, policy } => TournamentDefender::AnchoredTactics(
                    Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                    Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                ),
                Controller::Weights { value, policy } => TournamentDefender::Weights(
                    Box::new(LabSelfPlayValue::load(&dir.join(value))?),
                    Box::new(LabSelfPlayPolicy::load(&dir.join(policy))?),
                ),
            };
            Ok((entrant.name, defender))
        })
        .collect()
}

fn main() -> Result<(), String> {
    const USAGE: &str = "Usage: ai_arena PACK BATTLES [baseline|CHECKPOINT.json] [REPLAY_DIR] [--suite legacy|train|curriculum|validation|pressure|blind|stress] [--objective headquarters|raid|elimination] [--branches COUNT] [--results FILE] [--dataset FILE [--sample-outcomes]]\n       ai_arena --position PACK PLAYTEST.jsonl TURN [CHECKPOINT.json] [--rollout TURNS [--recorded-reply]]\n       ai_arena --self-play-position PACK VALUE.json POLICY.json < playtest-positions.jsonl\n       ai_arena --self-play PACK BATTLES OUTPUT_DIR [--objective raid|headquarters|elimination] [--start-at NUMBER] [--random-deployment] [--compact [--policy-openings]] [--simulations COUNT] [--adaptive-simulations CAP] [--tactical-root] [--defence-hybrid] [--policy-replies] [--verify-replies] [--solve-terminal] [--gumbel-actions COUNT [--gumbel-interior] [--gumbel-noise SCALE]] [--value-model FILE|--candidate-checkpoint FILE] [--policy-model FILE] [--opponent-rules|--opponent-checkpoint FILE|--opponent-value-model FILE] [--opponent-simulations COUNT] [--opponent-policy-model FILE] [--suite curriculum|expanded|matchups|varied|validation|blind|mixed|arena|arena_mixed|dense|garrison|full_garrison] [--seed NUMBER]";
    let mut args = std::env::args().skip(1);
    let pack = args.next().ok_or(USAGE)?;
    if pack == "--puzzle-definitions" {
        let path = args.next().ok_or("Missing asset pack")?;
        let scene = Scene::load(Path::new(&path))?;
        println!(
            "{}",
            warzone_app_client::battle::lab_puzzle_definitions(&scene)?
        );
        return Ok(());
    }
    if pack == "--puzzle-data" {
        const HELP: &str = "ai_arena --puzzle-data PACK POLICY.json VALUE.json SIMULATIONS INPUT_FORMAT < positions.jsonl";
        let scene = Scene::load(Path::new(&args.next().ok_or(HELP)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(HELP)?))?;
        let simulations = args.next().ok_or(HELP)?.parse().map_err(|_| HELP)?;
        let format = args.next().ok_or(HELP)?;
        let operation = matches!(
            format.as_str(),
            "prediction" | "pair-followups" | "endgame-data" | "endgame-policy"
        );
        if (!operation
            && !matches!(
                format.strip_prefix("project:").unwrap_or(&format),
                "warzone-self-play-policy-v2"
                    | "warzone-self-play-policy-v3"
                    | "warzone-self-play-policy-v6"
                    | "warzone-self-play-policy-v7"
                    | "warzone-self-play-policy-v8"
            ))
            || args.next().is_some()
        {
            return Err(HELP.into());
        }
        return warzone_app_client::battle::stream_lab_puzzles(
            &scene,
            &policy,
            &value,
            simulations,
            &format,
            std::io::stdin().lock(),
            std::io::BufWriter::new(std::io::stdout().lock()),
        );
    }
    if pack == "--reanalyze" {
        const REANALYZE: &str = "Usage: ai_arena --reanalyze PACK SEED SIMULATIONS VALUE.json POLICY.json [--opening-replies|--value-mobility|--value-mobility-check|--value-geometry|--value-relations|--reply-value|--reply-value-screen|--value-forks [ROLLOUT_SIMULATIONS]|--policy-branches SHALLOW_SIMULATIONS ROLLOUT_SIMULATIONS|--pvp-value|--board-teacher|--board-teacher-solved|--board-teacher-baseline|--board-teacher-policy|--pvp-branches ROLLOUT_SIMULATIONS|--pvp-depth-forks DEEP_SIMULATIONS ROLLOUT_SIMULATIONS CONFIRM_SIMULATIONS|--pvp-attack-forks DEEP_SIMULATIONS ROLLOUT_SIMULATIONS DEFENDER.json] < games.jsonl";
        let pack = args.next().ok_or(REANALYZE)?;
        let seed = args
            .next()
            .ok_or(REANALYZE)?
            .parse()
            .map_err(|_| "Invalid seed")?;
        let simulations = args
            .next()
            .ok_or(REANALYZE)?
            .parse()
            .map_err(|_| "Invalid simulation budget")?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(REANALYZE)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(REANALYZE)?))?;
        let mut alternate_defender = None;
        let mode = match args.next().as_deref() {
            None => LabReanalysis::Visits,
            Some("--value-mobility") => LabReanalysis::ValueMobility {
                check_finish: false,
            },
            Some("--value-mobility-check") => LabReanalysis::ValueMobility { check_finish: true },
            Some("--opening-replies") => LabReanalysis::OpeningReplies,
            Some("--policy-inputs") => LabReanalysis::PolicyInputs { coverage: false },
            Some("--coverage-inputs") => LabReanalysis::PolicyInputs { coverage: true },
            Some("--spatial-policy") => LabReanalysis::SpatialPolicy { proof_plies: 5 },
            Some("--finish-time-samples") => LabReanalysis::FinishTimeSamples,
            Some("--reply-value") => LabReanalysis::ReplyValue { screen: false },
            Some("--reply-value-screen") => LabReanalysis::ReplyValue { screen: true },
            Some("--value-contact") => LabReanalysis::ValueContact,
            Some("--value-entities") => LabReanalysis::ValueEntities,
            Some("--value-geometry") => LabReanalysis::ValueGeometry,
            Some("--value-relations") => LabReanalysis::ValueRelations,
            Some("--pvp-value") => LabReanalysis::PvpValue,
            Some("--pvp-finish-proofs") => LabReanalysis::PvpFinishProofs,
            Some("--pvp-settlement-policy") => LabReanalysis::PvpSettlementPolicy,
            Some("--pvp-sustained-fire") => LabReanalysis::PvpSustainedFire,
            Some("--pvp-withdrawal-forks") => LabReanalysis::PvpWithdrawalForks {
                rollout: args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?,
            },
            Some("--pvp-replay-decisions") => LabReanalysis::PvpReplayDecisions,
            Some("--raid-plan-replay") => LabReanalysis::RaidPlanReplay {
                rollout: args.next().ok_or(REANALYZE)?.parse().map_err(|_| REANALYZE)?,
                horizon: args.next().ok_or(REANALYZE)?.parse().map_err(|_| REANALYZE)?,
            },
            Some("--board-teacher") => LabReanalysis::BoardTeacher {
                solved: false,
                baseline: false,
            },
            Some("--board-teacher-solved") => LabReanalysis::BoardTeacher {
                solved: true,
                baseline: false,
            },
            Some("--board-teacher-baseline") => LabReanalysis::BoardTeacher {
                solved: false,
                baseline: true,
            },
            Some("--board-teacher-policy") => LabReanalysis::BoardTeacherPolicy,
            Some("--pvp-branches") => LabReanalysis::PvpBranches {
                rollout_simulations: args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?,
            },
            Some("--pvp-depth-forks") => {
                let mut budget = || {
                    args.next()
                        .ok_or(REANALYZE)?
                        .parse::<usize>()
                        .map_err(|_| REANALYZE)
                };
                LabReanalysis::PvpDepthForks {
                    deep_simulations: budget()?,
                    rollout_simulations: budget()?,
                    confirm_simulations: budget()?,
                }
            }
            Some(flag @ ("--pvp-attack-forks" | "--pvp-attack-tactical-forks")) => {
                let deep_simulations = args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?;
                let rollout_simulations = args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?;
                let defender = args.next().ok_or(REANALYZE)?;
                alternate_defender = Some(LabSelfPlayValue::load(Path::new(&defender))?);
                LabReanalysis::PvpAttackForks {
                    deep_simulations,
                    rollout_simulations,
                    tactical: flag == "--pvp-attack-tactical-forks",
                }
            }
            Some("--value-forks") => LabReanalysis::ValueForks {
                rollout_simulations: args.next().map_or(Ok(simulations), |n| {
                    n.parse::<usize>().map_err(|_| REANALYZE)
                })?,
            },
            Some("--policy-branches") => LabReanalysis::PolicyBranches {
                shallow_simulations: args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?,
                rollout_simulations: args
                    .next()
                    .ok_or(REANALYZE)?
                    .parse()
                    .map_err(|_| REANALYZE)?,
            },
            _ => return Err(REANALYZE.into()),
        };
        if args.next().is_some() {
            return Err(REANALYZE.into());
        }
        let scene = Scene::load(Path::new(&pack))?;
        return reanalyze_self_play(
            &scene,
            std::io::stdin().lock(),
            std::io::BufWriter::new(std::io::stdout().lock()),
            seed,
            simulations,
            (&value, &policy, alternate_defender.as_ref()),
            mode,
        );
    }
    if pack == "--self-play-position" {
        let pack = args.next().ok_or(USAGE)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(USAGE)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(USAGE)?))?;
        if args.next().is_some() {
            return Err(USAGE.into());
        }
        return inspect_self_play_positions(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            &value,
            &policy,
        );
    }
    if pack == "--raid-depths" {
        const RAID_DEPTHS: &str = "Usage: ai_arena --raid-depths PACK ATTACK_SIMULATIONS VALUE.json POLICY.json DEFENCE_SIMULATIONS... < starts.jsonl";
        let pack = args.next().ok_or(RAID_DEPTHS)?;
        let attack_budget = args
            .next()
            .ok_or(RAID_DEPTHS)?
            .parse()
            .map_err(|_| RAID_DEPTHS)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_DEPTHS)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_DEPTHS)?))?;
        let budgets = args
            .map(|arg| arg.parse().map_err(|_| RAID_DEPTHS))
            .collect::<Result<Vec<_>, _>>()?;
        return compare_raid_depths(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            attack_budget,
            &budgets,
        );
    }
    if matches!(pack.as_str(), "--raid-pattern-teacher" | "--raid-pattern-match" | "--raid-pattern-defender"
        | "--raid-pattern-audit"
        | "--raid-defence-tournament"
        | "--raid-defence-stress"
        | "--raid-opening-probe"
        | "--raid-on-policy-teacher"
        | "--raid-plan-policy-rollout"
        | "--raid-cross-check-teacher"
        | "--raid-outcome-features"
        | "--raid-relational-features"
        | "--raid-contact-features"
        | "--raid-plan-search" | "--raid-plan-search-with-control"
        | "--raid-adaptive-plans" | "--raid-adaptive-plans-with-control" | "--raid-plan-trace"
        | "--raid-siege-plans" | "--raid-siege-plans-with-control" | "--raid-siege-trace"
        | "--raid-siege-model" | "--raid-siege-model-with-control" | "--raid-siege-model-trace"
        | "--raid-siege-experiment" | "--raid-siege-experiment-with-control" | "--raid-siege-experiment-trace") {
        const USAGE: &str = "Usage: ai_arena --raid-pattern-teacher PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY DEPTH < variants.jsonl\n       ai_arena --raid-pattern-match|--raid-pattern-defender PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY CANDIDATE_VALUE CANDIDATE_POLICY < starts.jsonl\n       ai_arena --raid-defence-tournament PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY ENTRANTS.json < starts.jsonl\n       ai_arena --raid-defence-stress PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY ENTRANTS.json ATTACK_VALUE ATTACK_POLICY < starts.jsonl\n       ai_arena --raid-on-policy-teacher|--raid-cross-check-teacher|--raid-outcome-features|--raid-relational-features|--raid-contact-features PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl\n       ai_arena --raid-plan-search|--raid-plan-search-with-control PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl\n       ai_arena --raid-adaptive-plans|--raid-adaptive-plans-with-control|--raid-plan-trace PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl\n       ai_arena --raid-siege-plans|--raid-siege-plans-with-control|--raid-siege-trace PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl";
        let command = pack;
        let pack = args.next().ok_or(USAGE)?;
        let budget = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
        let limit = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(USAGE)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(USAGE)?))?;
        let opponent = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(USAGE)?))?;
        let candidate;
        let lineup;
        let entrants;
        let stress_models;
        let student;
        let mode = if command == "--raid-pattern-teacher" {
            let depth = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
            LabRaidControllerMode::PatternTeacher { opponent: &opponent, depth }
        } else if command == "--raid-plan-policy-rollout" {
            let path = args.next().ok_or("Usage: ai_arena --raid-plan-policy-rollout PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY STUDENT < starts.jsonl")?;
            student = LabRaidOutcomeModel::load(Path::new(&path))?;
            LabRaidControllerMode::PlanDistillation { opponent: &opponent, student: &student }
        } else if matches!(command.as_str(),
            "--raid-on-policy-teacher" | "--raid-cross-check-teacher" | "--raid-outcome-features"
                | "--raid-relational-features" | "--raid-contact-features"
        ) {
            LabRaidControllerMode::OnPolicyTeacher {
                opponent: &opponent,
                job: match command.as_str() {
                    "--raid-cross-check-teacher" => LabRaidTeacherJob::CrossCheck,
                    "--raid-outcome-features" => LabRaidTeacherJob::GroundedFeatures,
                    "--raid-relational-features" => LabRaidTeacherJob::RelationalFeatures,
                    "--raid-contact-features" => LabRaidTeacherJob::ContactFeatures,
                    _ => LabRaidTeacherJob::Outcomes,
                },
            }
        } else if matches!(command.as_str(), "--raid-defence-tournament" | "--raid-defence-stress" | "--raid-opening-probe") {
            lineup = load_raid_tournament(Path::new(&args.next().ok_or(USAGE)?))?;
            entrants = lineup.iter().map(|(name, defender)| (
                name.as_str(),
                match defender {
                    TournamentDefender::Rules => LabRaidDefender::Rules,
                    TournamentDefender::Search => LabRaidDefender::Search,
                    TournamentDefender::Budgeted(simulations, model) => {
                        LabRaidDefender::Budgeted(*simulations, model.as_ref())
                    }
                    TournamentDefender::Plan(plan) => LabRaidDefender::Plan(*plan),
                    TournamentDefender::OutcomeModel(model, strategy) => LabRaidDefender::OutcomeRanker(model, *strategy),
                    TournamentDefender::EndgameTeacher => LabRaidDefender::EndgameTeacher,
                    TournamentDefender::ContactTeacher => LabRaidDefender::ContactTeacher,
                    TournamentDefender::MatchedTeacher => LabRaidDefender::MatchedTeacher,
                    TournamentDefender::MatchedTactics => LabRaidDefender::MatchedTactics,
                    TournamentDefender::MatchedPool(value, policy) => LabRaidDefender::MatchedPool(value, policy),
                    TournamentDefender::AnchoredTactics(value, policy) => LabRaidDefender::AnchoredTactics(value, policy),
                    TournamentDefender::Weights(value, policy) => LabRaidDefender::Weights(value, policy),
                },
            )).collect::<Vec<_>>();
            stress_models = if command == "--raid-defence-stress" {
                let value = args.next().ok_or("Missing stress attacker value model")?;
                let policy = args.next().ok_or("Missing stress attacker policy model")?;
                Some((LabSelfPlayValue::load(Path::new(&value))?, LabSelfPlayPolicy::load(Path::new(&policy))?))
            } else {
                None
            };
            LabRaidControllerMode::DefenceTournament {
                opponent: &opponent,
                entrants: &entrants,
                opening_probe: command == "--raid-opening-probe",
                stress_attacker: stress_models.as_ref().map(|(value, policy)| (value, policy)),
            }
        } else if matches!(command.as_str(), "--raid-plan-search" | "--raid-plan-search-with-control"
            | "--raid-adaptive-plans" | "--raid-adaptive-plans-with-control" | "--raid-plan-trace"
            | "--raid-siege-plans" | "--raid-siege-plans-with-control" | "--raid-siege-trace"
            | "--raid-siege-model" | "--raid-siege-model-with-control" | "--raid-siege-model-trace"
            | "--raid-siege-experiment" | "--raid-siege-experiment-with-control" | "--raid-siege-experiment-trace") {
            LabRaidControllerMode::PlanSearch {
                opponent: &opponent,
                include_parent: command.ends_with("-with-control"),
                search_mode: if command.starts_with("--raid-siege-experiment") {
                    let name = args.next().ok_or("Expected siege experiment name")?;
                    RaidPlanSearchMode::SiegeExperiment(
                        RaidSiegeExperiment::parse(&name).ok_or("Unknown siege experiment")?,
                    )
                } else if command.starts_with("--raid-siege") {
                    RaidPlanSearchMode::Siege {
                        shortlist: command.starts_with("--raid-siege-model"),
                    }
                } else if command.starts_with("--raid-adaptive-plans") || command == "--raid-plan-trace" {
                    RaidPlanSearchMode::Adaptive
                } else {
                    RaidPlanSearchMode::Fixed
                },
                trace: command.ends_with("-trace"),
            }
        } else {
            candidate = (
                LabSelfPlayValue::load(Path::new(&args.next().ok_or(USAGE)?))?,
                LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(USAGE)?))?,
            );
            LabRaidControllerMode::PatternMatch {
                opponent: &opponent,
                candidate: (&candidate.0, &candidate.1),
                include_parent: command == "--raid-pattern-match",
                audit: command == "--raid-pattern-audit",
            }
        };
        if args.next().is_some() {
            return Err(USAGE.into());
        }
        return evaluate_raid_controller(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            mode, budget, limit,
        );
    }
    if matches!(pack.as_str(), "--raid-controller" | "--raid-plan-teacher" | "--raid-attack-audit" | "--raid-league" | "--raid-opponent-league" | "--raid-rules-benchmark") {
        const RAID_CONTROLLER: &str = "Usage: ai_arena --raid-controller PACK BUDGET PLY_LIMIT VALUE POLICY [CANDIDATE_VALUE] < starts.jsonl
       ai_arena --raid-attack-audit PACK BUDGET PLY_LIMIT VALUE POLICY CANDIDATE_VALUE < starts.jsonl
       ai_arena --raid-opponent-league PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl
       ai_arena --raid-rules-benchmark PACK BUDGET PLY_LIMIT VALUE POLICY ARCHIVED_ATTACK_POLICY < starts.jsonl
       ai_arena --raid-league PACK BUDGET PLY_LIMIT PARENT_VALUE PARENT_POLICY GEN001_VALUE GEN001_POLICY [CANDIDATE_VALUE] < starts.jsonl";
        let command = pack;
        let pack = args.next().ok_or(RAID_CONTROLLER)?;
        let budget = args.next().ok_or(RAID_CONTROLLER)?.parse().map_err(|_| RAID_CONTROLLER)?;
        let limit = args.next().ok_or(RAID_CONTROLLER)?.parse().map_err(|_| RAID_CONTROLLER)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_CONTROLLER)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_CONTROLLER)?))?;
        let reference = if command == "--raid-league" {
            let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_CONTROLLER)?))?;
            let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_CONTROLLER)?))?;
            Some((value, policy))
        } else {
            None
        };
        let opponent = if matches!(command.as_str(), "--raid-opponent-league" | "--raid-rules-benchmark") {
            Some(LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_CONTROLLER)?))?)
        } else {
            None
        };
        let candidate = args.next().map(|path| LabSelfPlayValue::load(Path::new(&path))).transpose()?;
        if args.next().is_some() {
            return Err(RAID_CONTROLLER.into());
        }
        let mode = match (command.as_str(), candidate.as_ref(), reference.as_ref()) {
            ("--raid-league", candidate, Some((value, policy))) => LabRaidControllerMode::League {
                reference: (value, policy),
                candidate,
            },
            ("--raid-attack-audit", Some(candidate), _) => LabRaidControllerMode::AttackAudit(candidate),
            ("--raid-controller", Some(candidate), _) => LabRaidControllerMode::Compare(candidate),
            ("--raid-controller", None, _) => LabRaidControllerMode::Collect,
            ("--raid-plan-teacher", None, _) => LabRaidControllerMode::CollectCommitments,
            ("--raid-opponent-league" | "--raid-rules-benchmark", None, _) => {
                LabRaidControllerMode::OpponentLeague {
                    opponent: opponent.as_ref().unwrap(),
                    include_forecast: command == "--raid-opponent-league",
                }
            }
            _ => return Err(RAID_CONTROLLER.into()),
        };
        return evaluate_raid_controller(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            mode, budget, limit,
        );
    }
    if matches!(
        pack.as_str(),
        "--raid-attack-plans" | "--raid-attack-openings" | "--raid-attack-gate"
    ) {
        const RAID_PLANS: &str = "Usage: ai_arena --raid-attack-plans PACK VALUE.json POLICY.json [STUDENT_POLICY.json] < starts.jsonl\n       ai_arena --raid-attack-openings PACK VALUE.json POLICY.json < starts.jsonl\n       ai_arena --raid-attack-gate PACK VALUE.json POLICY.json GATE.json < starts.jsonl";
        let command = pack;
        let pack = args.next().ok_or(RAID_PLANS)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_PLANS)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_PLANS)?))?;
        let gate;
        let student;
        let mode = match command.as_str() {
            "--raid-attack-openings" => LabRaidAttackMode::Openings,
            "--raid-attack-gate" => {
                gate = LabRaidAttackGate::load(Path::new(&args.next().ok_or(RAID_PLANS)?))?;
                LabRaidAttackMode::Gate(&gate)
            }
            _ => match args.next() {
                Some(path) => {
                    student = LabSelfPlayPolicy::load(Path::new(&path))?;
                    LabRaidAttackMode::Student(&student)
                }
                None => LabRaidAttackMode::Teacher,
            },
        };
        if args.next().is_some() {
            return Err(RAID_PLANS.into());
        }
        return evaluate_raid_attack_plans(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            mode,
        );
    }
    if pack == "--raid-opening-features" {
        const OPENING: &str = "Usage: ai_arena --raid-opening-features PACK VALUE.json POLICY.json < starts.jsonl";
        let pack = args.next().ok_or(OPENING)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(OPENING)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(OPENING)?))?;
        if args.next().is_some() {
            return Err(OPENING.into());
        }
        return evaluate_raid_controller(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            LabRaidControllerMode::OpeningFeatures,
            1,
            2,
        );
    }
    if pack == "--raid-starts" {
        const RAID_STARTS: &str = "Usage: ai_arena --raid-starts PACK SIMULATIONS ATTACK_VALUE.json POLICY.json DEFENCE_VALUE.json... < starts.jsonl";
        let pack = args.next().ok_or(RAID_STARTS)?;
        let budget = args
            .next()
            .ok_or(RAID_STARTS)?
            .parse()
            .map_err(|_| RAID_STARTS)?;
        let attacker = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_STARTS)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_STARTS)?))?;
        let defenders = args
            .map(|path| LabSelfPlayValue::load(Path::new(&path)))
            .collect::<Result<Vec<_>, _>>()?;
        return evaluate_raid_starts(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&attacker, &policy),
            &defenders,
            budget,
        );
    }
    if matches!(
        pack.as_str(),
        "--raid-defence-labels"
            | "--raid-defence-forks"
            | "--raid-defence-hq"
            | "--raid-defence-replies"
            | "--raid-defence-timing"
            | "--raid-verified-replies"
            | "--raid-verified-outcomes"
            | "--raid-outcome-teacher"
            | "--raid-outcome-teacher-fast"
            | "--raid-tactical-outcomes"
            | "--raid-plan-policy-labels"
            | "--raid-plan-policy-timing"
            | "--raid-siege-teacher"
            | "--raid-action-parity"
            | "--raid-archived-attack"
            | "--raid-defence-coverage"
            | "--raid-defence-plans"
    ) {
        const RAID_LABELS: &str = "Usage: ai_arena --raid-defence-labels|--raid-defence-forks|--raid-defence-hq|--raid-defence-replies|--raid-archived-attack PACK VALUE.json POLICY.json < positions.jsonl\n       ai_arena --raid-defence-plans PACK VALUE.json POLICY.json ATTACKER_VALUE.json ATTACKER_POLICY.json < positions.jsonl\n       ai_arena --raid-defence-coverage PACK VALUE.json POLICY.json [ATTACKER_VALUE.json ATTACKER_POLICY.json] < positions.jsonl\n       ai_arena --raid-verified-replies PACK VALUE.json POLICY.json [CANDIDATE_VALUE.json CANDIDATE_POLICY.json] < positions.jsonl\n       ai_arena --raid-verified-outcomes PACK VALUE.json POLICY.json ARCHIVED_ATTACK_POLICY.json < positions.jsonl\n       ai_arena --raid-defence-timing PACK VALUE.json POLICY.json OTHER_VALUE.json OTHER_POLICY.json < positions.jsonl";
        let mode = pack;
        let pack = args.next().ok_or(RAID_LABELS)?;
        let value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
        let policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
        let attacker_value;
        let attacker_policy;
        let archived_policy;
        let plan_policies;
        let mode = match mode.as_str() {
            "--raid-defence-hq" => LabRaidDefenceLabels::Headquarters,
            "--raid-defence-replies" => LabRaidDefenceLabels::Replies,
            "--raid-siege-teacher" => LabRaidDefenceLabels::SiegeTeacher,
            "--raid-plan-policy-labels" => LabRaidDefenceLabels::PlanPolicy,
            "--raid-plan-policy-timing" => {
                const HELP: &str = "Usage: ai_arena --raid-plan-policy-timing PACK VALUE POLICY PLAN0 PLAN24 PLAN48 < positions.jsonl";
                let mut load = || LabRaidOutcomeModel::load(Path::new(&args.next().ok_or(HELP)?));
                plan_policies = [load()?, load()?, load()?];
                LabRaidDefenceLabels::PlanPolicyTiming(plan_policies.each_ref())
            }
            "--raid-defence-timing" => {
                attacker_value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                attacker_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                LabRaidDefenceLabels::Timing {
                    challenger: (&attacker_value, &attacker_policy),
                }
            }
            "--raid-verified-replies" => {
                let challenger = if let Some(path) = args.next() {
                    attacker_value = LabSelfPlayValue::load(Path::new(&path))?;
                    attacker_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                    Some((&attacker_value, &attacker_policy))
                } else {
                    None
                };
                LabRaidDefenceLabels::VerifiedReplies { challenger }
            }
            "--raid-tactical-outcomes" => {
                const HELP: &str = "Usage: ai_arena --raid-tactical-outcomes PACK VALUE POLICY ARCHIVED_ATTACK_POLICY THIRD_VALUE THIRD_POLICY [--pressure] < positions.jsonl";
                archived_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?;
                attacker_value = LabSelfPlayValue::load(Path::new(&args.next().ok_or(HELP)?))?;
                attacker_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(HELP)?))?;
                let pressure = match args.next().as_deref() {
                    None => false,
                    Some("--pressure") if args.next().is_none() => true,
                    _ => return Err(HELP.into()),
                };
                LabRaidDefenceLabels::TacticalOutcomes {
                    opponent: &archived_policy, alternate: (&attacker_value, &attacker_policy), pressure,
                }
            }
            "--raid-verified-outcomes" | "--raid-outcome-teacher" | "--raid-outcome-teacher-fast" => {
                attacker_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                if mode != "--raid-verified-outcomes" {
                    LabRaidDefenceLabels::OutcomeTeacher { opponent: &attacker_policy, fast: mode == "--raid-outcome-teacher-fast" }
                } else {
                    LabRaidDefenceLabels::VerifiedOutcomes { opponent: &attacker_policy }
                }
            }
            "--raid-action-parity" => LabRaidDefenceLabels::ActionParity,
            "--raid-archived-attack" => LabRaidDefenceLabels::ArchivedAttack,
            "--raid-defence-coverage" => {
                let reference = if let Some(path) = args.next() {
                    attacker_value = LabSelfPlayValue::load(Path::new(&path))?;
                    attacker_policy = LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                    Some((&attacker_value, &attacker_policy))
                } else {
                    None
                };
                LabRaidDefenceLabels::Coverage { reference }
            }
            "--raid-defence-forks" => LabRaidDefenceLabels::TacticalForks,
            "--raid-defence-plans" => {
                attacker_value =
                    LabSelfPlayValue::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                attacker_policy =
                    LabSelfPlayPolicy::load(Path::new(&args.next().ok_or(RAID_LABELS)?))?;
                LabRaidDefenceLabels::Plans {
                    attacker: (&attacker_value, &attacker_policy),
                }
            }
            _ => LabRaidDefenceLabels::Outcomes,
        };
        if args.next().is_some() {
            return Err(RAID_LABELS.into());
        }
        return export_raid_defence_labels(
            &Scene::load(Path::new(&pack))?,
            std::io::stdin().lock(),
            std::io::LineWriter::new(std::io::stdout().lock()),
            (&value, &policy),
            mode,
        );
    }
    if pack == "--self-play" {
        let pack = args.next().ok_or(USAGE)?;
        let battles = args
            .next()
            .ok_or(USAGE)?
            .parse()
            .map_err(|_| "Invalid battle count")?;
        let directory = PathBuf::from(args.next().ok_or(USAGE)?);
        let mut settings = LabSelfPlay {
            battles,
            start_at: 1,
            seed: 0,
            random_deployment: false,
            compact: false,
            policy_openings: false,
            simulations: 32,
            search_depth: None,
            opponent_depth: None,
            search_audit: false,
            short_refutations: false,
            alpha_beta_nodes: None,
            alpha_beta_width: 12,
            adaptive_simulations: None,
            tactical_root: false,
            finish_guard: false,
            defence_hybrid: false,
            policy_replies: false,
            verify_replies: false,
            solve_terminal: false,
            gumbel_actions: None,
            gumbel_interior: false,
            gumbel_noise: 0.,
            opponent_simulations: None,
            opponent_rules: false,
            opponent_checkpoint: None,
            candidate_checkpoint: None,
            value_model: None,
            opponent_value_model: None,
            policy_model: None,
            opponent_policy_model: None,
            suite: LabSuite::Curriculum,
            objective: LabObjective::Elimination,
            directory: &directory,
        };
        let mut value_model = None;
        let mut opponent_value_model = None;
        let mut policy_model = None;
        let mut opponent_policy_model = None;
        let mut opponent_checkpoint = None;
        let mut candidate_checkpoint = None;
        while let Some(flag) = args.next() {
            let mut number = || {
                args.next()
                    .ok_or_else(|| format!("Missing value for {flag}"))?
                    .parse()
                    .map_err(|_| format!("Invalid value for {flag}"))
            };
            match flag.as_str() {
                "--start-at" => settings.start_at = number()?,
                "--seed" => settings.seed = number()?,
                "--random-deployment" => settings.random_deployment = true,
                "--compact" => settings.compact = true,
                "--policy-openings" => settings.policy_openings = true,
                "--simulations" => settings.simulations = number()?,
                "--search-depth" => settings.search_depth = Some(number()?),
                "--opponent-depth" => settings.opponent_depth = Some(number()?),
                "--search-audit" => settings.search_audit = true,
                "--short-refutations" => settings.short_refutations = true,
                "--alpha-beta-nodes" => settings.alpha_beta_nodes = Some(number()?),
                "--alpha-beta-width" => settings.alpha_beta_width = number()?,
                "--adaptive-simulations" => settings.adaptive_simulations = Some(number()?),
                "--tactical-root" => settings.tactical_root = true,
                "--finish-guard" => settings.finish_guard = true,
                "--defence-hybrid" => settings.defence_hybrid = true,
                "--policy-replies" => settings.policy_replies = true,
                "--verify-replies" => settings.verify_replies = true,
                "--solve-terminal" => settings.solve_terminal = true,
                "--gumbel-actions" => settings.gumbel_actions = Some(number()?),
                "--gumbel-interior" => settings.gumbel_interior = true,
                "--gumbel-noise" => {
                    settings.gumbel_noise = args
                        .next()
                        .ok_or("Missing Gumbel noise scale")?
                        .parse()
                        .map_err(|_| "Invalid Gumbel noise scale")?;
                }
                "--opponent-rules" => settings.opponent_rules = true,
                "--candidate-checkpoint" => {
                    let path = args.next().ok_or("Missing candidate checkpoint path")?;
                    candidate_checkpoint = Some(Checkpoint::load(Path::new(&path))?);
                }
                "--opponent-checkpoint" => {
                    let path = args.next().ok_or("Missing opponent checkpoint path")?;
                    opponent_checkpoint = Some(Checkpoint::load(Path::new(&path))?);
                }
                "--value-model" => {
                    let path = args
                        .next()
                        .ok_or("Missing self-play value checkpoint path")?;
                    value_model = Some(LabSelfPlayValue::load(Path::new(&path))?);
                }
                "--policy-model" => {
                    let path = args
                        .next()
                        .ok_or("Missing self-play policy checkpoint path")?;
                    policy_model = Some(LabSelfPlayPolicy::load(Path::new(&path))?);
                }
                "--opponent-policy-model" => {
                    let path = args
                        .next()
                        .ok_or("Missing opponent policy checkpoint path")?;
                    opponent_policy_model = Some(LabSelfPlayPolicy::load(Path::new(&path))?);
                }
                "--opponent-value-model" => {
                    let path = args
                        .next()
                        .ok_or("Missing opponent value checkpoint path")?;
                    opponent_value_model = Some(LabSelfPlayValue::load(Path::new(&path))?);
                }
                "--opponent-simulations" => settings.opponent_simulations = Some(number()?),
                "--objective" => {
                    settings.objective =
                        args.next().ok_or("Missing self-play objective")?.parse()?;
                }
                "--suite" => {
                    settings.suite = match args.next().as_deref() {
                        Some("curriculum") => LabSuite::Curriculum,
                        Some("expanded") => LabSuite::Expanded,
                        Some("matchups") => LabSuite::Matchups,
                        Some("mixed") => LabSuite::Mixed,
                        Some("varied") => LabSuite::Varied,
                        Some("arena") => LabSuite::Arena,
                        Some("arena_mixed") => LabSuite::ArenaMixed,
                        Some("dense") => LabSuite::Dense,
                        Some("garrison") => LabSuite::Garrison,
                        Some("full_garrison") => LabSuite::FullGarrison,
                        Some("validation") => LabSuite::Validation,
                        Some("blind") => LabSuite::Blind,
                        _ => {
                            return Err(
                                "Choose curriculum, expanded, matchups, varied, validation, blind, mixed, arena, arena_mixed, dense, garrison or full_garrison for self-play"
                                    .into(),
                            );
                        }
                    }
                }
                _ => return Err(format!("Unknown self-play option {flag}")),
            }
        }
        let scene = Scene::load(Path::new(&pack))?;
        settings.value_model = value_model.as_ref();
        settings.opponent_value_model = opponent_value_model.as_ref();
        settings.policy_model = policy_model.as_ref();
        settings.opponent_policy_model = opponent_policy_model.as_ref();
        settings.opponent_checkpoint = opponent_checkpoint.as_ref();
        settings.candidate_checkpoint = candidate_checkpoint.as_ref();
        println!("{:#}", run_lab_self_play(&scene, settings)?);
        return Ok(());
    }
    if pack == "--position" {
        let pack = args.next().ok_or(USAGE)?;
        let playtest = args.next().ok_or(USAGE)?;
        let turn = args
            .next()
            .ok_or(USAGE)?
            .parse()
            .map_err(|_| "Invalid turn number")?;
        let mut checkpoint = None;
        let mut rollout = 0usize;
        let mut recorded_reply = false;
        while let Some(value) = args.next() {
            if value == "--rollout" {
                rollout = args
                    .next()
                    .ok_or("Missing rollout length")?
                    .parse()
                    .map_err(|_| "Invalid rollout length")?;
            } else if value == "--recorded-reply" {
                recorded_reply = true;
            } else if checkpoint.is_none() && !value.starts_with("--") {
                checkpoint = Some(Checkpoint::load(Path::new(&value))?);
            } else {
                return Err(USAGE.into());
            }
        }
        let scene = Scene::load(Path::new(&pack))?;
        let report = inspect_lab_position(
            &scene,
            Path::new(&playtest),
            turn,
            checkpoint.as_ref(),
            rollout,
            recorded_reply,
        )?;
        println!("{report:#}");
        return Ok(());
    }
    let matches = args
        .next()
        .ok_or(USAGE)?
        .parse()
        .map_err(|_| "Invalid battle count")?;
    let mut suite = LabSuite::Legacy;
    let mut objective = LabObjective::Headquarters;
    let mut branches = None;
    let mut dataset = None;
    let mut results = None;
    let mut sample_outcomes = false;
    let mut positional = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--suite" => {
                suite = match args.next().as_deref() {
                    Some("legacy") => LabSuite::Legacy,
                    Some("train") => LabSuite::Train,
                    Some("curriculum") => LabSuite::Curriculum,
                    Some("validation") => LabSuite::Validation,
                    Some("pressure") => LabSuite::Pressure,
                    Some("blind") => LabSuite::Blind,
                    Some("stress") => LabSuite::Stress,
                    _ => {
                        return Err(
                            "Choose legacy, train, curriculum, validation, pressure, blind or stress for --suite"
                                .into(),
                        );
                    }
                };
            }
            "--dataset" => {
                dataset = Some(PathBuf::from(args.next().ok_or("Missing dataset path")?))
            }
            "--results" => {
                results = Some(PathBuf::from(args.next().ok_or("Missing results path")?))
            }
            "--sample-outcomes" => sample_outcomes = true,
            "--branches" => {
                branches = Some(
                    args.next()
                        .ok_or("Missing search branch count")?
                        .parse()
                        .map_err(|_| "Invalid search branch count")?,
                );
            }
            "--objective" => {
                objective = args.next().ok_or("Missing battle objective")?.parse()?;
            }
            value if value.starts_with("--") => return Err(format!("Unknown option {value}")),
            _ if positional.len() < 2 => positional.push(arg),
            _ => return Err(USAGE.into()),
        }
    }
    let mut checkpoint = positional
        .first()
        .filter(|name| name.as_str() != "baseline")
        .map(|path| Checkpoint::load(Path::new(path)))
        .transpose()?;
    if let Some(limit) = branches {
        checkpoint
            .as_mut()
            .ok_or("--branches requires a checkpoint")?
            .set_branch_limit(limit)?;
    }
    let replay_dir = positional.get(1).map(Path::new);
    if sample_outcomes && dataset.is_none() {
        return Err("--sample-outcomes requires --dataset".into());
    }
    let scene = Scene::load(Path::new(&pack))?;
    let report = benchmark_lab(
        &scene,
        matches,
        checkpoint.as_ref(),
        suite,
        objective,
        LabExports {
            replays: replay_dir,
            dataset: dataset.as_deref(),
            results: results.as_deref(),
            sample_outcomes,
        },
    )?;
    println!("{report:#}");
    Ok(())
}
