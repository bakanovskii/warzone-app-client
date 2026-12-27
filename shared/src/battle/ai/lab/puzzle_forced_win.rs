//! Two independent bounded win claims on the exact same board.
use super::*;

fn confirm_leaves(node: &Proof) {
    if node.branches.is_empty() {
        // A live state at the cutoff can refute a deadline, never prove victory.
        assert!(node.reason == "terminal" || (!node.met && node.reason == "objective_at_horizon"));
    } else {
        assert!(matches!(node.reason, "witness" | "all_replies"));
        for (_, child) in &node.branches {
            confirm_leaves(child);
        }
    }
}

fn claim(
    puzzle: &LabPuzzle,
    config: &Config,
    board: &Battle,
    turn: SelfPlaySide,
    claimant: SelfPlaySide,
    limit: usize,
) -> Result<Value, String> {
    let depth = puzzle.plies.unwrap_or(3);
    let mut goal = puzzle.clone();
    goal.side = claimant;
    goal.goal = PuzzleGoal::Win;
    goal.attack_moves.clear();
    goal.plies = Some(depth);
    let mut audit = Audit {
        puzzle: &goal,
        config,
        cache: BTreeMap::new(),
        remaining: limit,
        cutoffs: 0,
        repeated: 0,
    };
    let result = audit.visit(board, turn, depth)?;
    let checked = if let Some(tree) = &result {
        confirm_leaves(tree);
        replay(&goal, config, board, turn, depth, tree)?
    } else {
        assert_eq!(audit.remaining, 0);
        0
    };
    let verdict = match &result {
        Some(tree) if tree.met => "forced_win",
        Some(_) => "no_forced_win_by_deadline",
        None => "unknown_budget",
    };
    Ok(
        json!({"verdict":verdict,"transitions":limit-audit.remaining,"cached":audit.repeated,
        "replayed_nodes":checked,"tree":result}),
    )
}

#[test]
#[ignore = "Offline bounded win proofs with unrestricted replies"]
fn audit_unrestricted_wins() -> Result<(), String> {
    let root = std::path::Path::new(env!("WARZONE_REPO_ROOT"));
    let scene = crate::Scene::load(&root.join("assets/pack"))?;
    let out = root.join(".local/puzzle-audit-121226/forced-win");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let limit = std::env::var("PUZZLE_NODES").map_or(250000, |s| s.parse().unwrap());
    for p in builtin_puzzles() {
        if std::env::var("PUZZLE_ID").is_ok_and(|id| id != p.id) {
            continue;
        }
        // Preserve the actual objective and board before replacing the local goal.
        let (c, mut board) = p.opening(&scene)?;
        let mut turn = SelfPlaySide::Attack;
        let opening = if p.side == SelfPlaySide::Defence && p.plies.is_some() {
            let action = p.opening_move(&c, &board)?;
            self_play_apply(&c, &mut board, turn, action)?;
            turn = SelfPlaySide::Defence;
            Some(action)
        } else {
            None
        };
        let attack = claim(&p, &c, &board, turn, SelfPlaySide::Attack, limit)?;
        let defence = claim(&p, &c, &board, turn, SelfPlaySide::Defence, limit)?;
        assert!(!(attack["verdict"] == "forced_win" && defence["verdict"] == "forced_win"));
        let row = json!({"id":p.id,"author_side":p.side,"turn":turn,"fixed_opening":opening,
            "objective":c.lab_objective,"depth":p.plies.unwrap_or(3),"original_plies":p.plies,
            "limit_per_claim":limit,"attack":attack,"defence":defence});
        println!("{} {} {}", p.id, attack["verdict"], defence["verdict"]);
        std::fs::write(
            out.join(format!("{}.json", p.id)),
            serde_json::to_vec(&row).unwrap(),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}
