//! Offline proof trees for the authored tactical catalogue. Only compiled in tests.
//! Run with cargo test --locked --lib audit_authored_tactics -- --ignored --nocapture
use super::*;
use std::rc::Rc;

#[derive(Serialize)]
struct Proof {
    met: bool,
    reason: &'static str,
    legal: usize,
    branches: Vec<(SelfPlayAction, Rc<Proof>)>,
}

type Answer = Option<Rc<Proof>>;
type Key = (u8, SelfPlayPosition, Vec<bool>);
struct Audit<'a> {
    puzzle: &'a LabPuzzle,
    config: &'a Config,
    cache: BTreeMap<Key, Rc<Proof>>,
    remaining: usize,
    cutoffs: usize,
    repeated: usize,
}

fn leaf(met: bool, reason: &'static str) -> Rc<Proof> {
    Rc::new(Proof {
        met,
        reason,
        legal: 0,
        branches: vec![],
    })
}

impl Audit<'_> {
    fn visit(&mut self, board: &Battle, side: SelfPlaySide, left: u8) -> Result<Answer, String> {
        let p = self.puzzle;
        if !p.kept_protected_units(board)? {
            return Ok(Some(leaf(false, "protection_lost")));
        }
        if self_play_terminal(board).is_some() {
            return Ok(Some(leaf(p.met(self.config, board)?, "terminal")));
        }
        if left == 0 {
            let met = p.met(self.config, board)?;
            if p.plies.is_none() && !met {
                self.cutoffs += 1;
                return Ok(None);
            }
            return Ok(Some(leaf(met, "objective_at_horizon")));
        }
        let key = (
            left,
            self_play_position(board, side),
            board.units.iter().map(|u| u.damaged).collect(),
        );
        if let Some(hit) = self.cache.get(&key) {
            self.repeated += 1;
            return Ok(Some(hit.clone()));
        }
        let scripted = p.scripted_move(self.config, board, side)?;
        let mut actions = self_play_candidates(self.config, board, side);
        if let Some(fixed) = scripted {
            actions.retain(|e| e.action == fixed);
        }
        actions.sort_by_key(|e| {
            matches!(e.action, SelfPlayAction::Move { .. } | SelfPlayAction::Hold)
        });
        let legal = actions.len();
        if legal == 0 {
            return Err(format!("{} has no legal reply", p.id));
        }
        let want = side == p.side;
        let mut branches = Vec::new();
        let mut decisive = false;
        for edge in actions {
            if self.remaining == 0 {
                break;
            }
            self.remaining -= 1;
            let mut next = board.clone();
            self_play_apply(self.config, &mut next, side, edge.action)?;
            let child = if p.lost_on_move(self.config, board, &next, side)? {
                Some(leaf(false, "constraint_breached"))
            } else {
                self.visit(&next, side.other(), left - 1)?
            };
            if let Some(proof) = child {
                decisive = proof.met == want;
                if decisive {
                    branches.clear();
                }
                branches.push((edge.action, proof));
                if decisive {
                    break;
                }
            }
        }
        // An unknown child never supports a universal proof or refutation.
        if !decisive && branches.len() != legal {
            return Ok(None);
        }
        let result = Rc::new(Proof {
            met: if decisive { want } else { !want },
            reason: if scripted.is_some() {
                "script"
            } else if decisive {
                "witness"
            } else {
                "all_replies"
            },
            legal,
            branches,
        });
        self.cache.insert(key, result.clone());
        Ok(Some(result))
    }
}

// Re-apply every retained branch without memoization. A witness is sufficient only
// for success on the player's turn or failure on the opponent's turn.
fn replay(
    p: &LabPuzzle,
    c: &Config,
    b: &Battle,
    side: SelfPlaySide,
    left: u8,
    proof: &Proof,
) -> Result<usize, String> {
    if !p.kept_protected_units(b)? {
        assert!(!proof.met);
        return Ok(1);
    }
    if self_play_terminal(b).is_some() || left == 0 {
        assert_eq!(proof.met, p.met(c, b)?);
        assert!(p.plies.is_some() || self_play_terminal(b).is_some() || proof.met);
        return Ok(1);
    }
    let mut actions = self_play_candidates(c, b, side);
    if let Some(a) = p.scripted_move(c, b, side)? {
        actions.retain(|e| e.action == a);
    }
    assert_eq!(proof.legal, actions.len());
    let witness = proof.met == (side == p.side);
    assert_eq!(
        proof.branches.len(),
        if witness { 1 } else { actions.len() }
    );
    let mut total = 1;
    for (a, child) in &proof.branches {
        let slot = actions
            .iter()
            .position(|edge| edge.action == *a)
            .expect("Illegal proof edge");
        actions.swap_remove(slot);
        assert_eq!(child.met, proof.met);
        let mut next = b.clone();
        self_play_apply(c, &mut next, side, *a)?;
        if p.lost_on_move(c, b, &next, side)? {
            assert!(!child.met);
            total += 1;
        } else {
            total += replay(p, c, &next, side.other(), left - 1, child)?;
        }
    }
    Ok(total)
}

fn run_case(
    p: &LabPuzzle,
    scene: &crate::Scene,
    limit: usize,
    free: bool,
) -> Result<Value, String> {
    let (c, mut board) = p.opening(scene)?;
    let mut side = SelfPlaySide::Attack;
    let opening = if p.side == SelfPlaySide::Defence && p.plies.is_some() {
        let a = p.opening_move(&c, &board)?;
        self_play_apply(&c, &mut board, side, a)?;
        side = side.other();
        Some(a)
    } else {
        None
    };
    let mut goal = p.clone();
    if free {
        goal.attack_moves.clear();
    }
    let depth = p.plies.unwrap_or(3);
    let mut audit = Audit {
        puzzle: &goal,
        config: &c,
        cache: BTreeMap::new(),
        remaining: limit,
        cutoffs: 0,
        repeated: 0,
    };
    let answer = audit.visit(&board, side, depth)?;
    let checked = if let Some(proof) = &answer {
        replay(&goal, &c, &board, side, depth, proof)?
    } else {
        0
    };
    let verdict = match &answer {
        Some(proof) if proof.met => "proved",
        Some(_) => "refuted",
        None if audit.remaining == 0 => "unknown_budget",
        None => "unknown_horizon",
    };
    Ok(
        json!({"verdict":verdict,"fixed_opening":opening,"depth":depth,"side":side,
        "transitions":limit-audit.remaining,"cached":audit.repeated,"horizon_cutoffs":audit.cutoffs,
        "replayed_nodes":checked,"tree":answer}),
    )
}

#[test]
#[ignore = "Explicit offline audit of all authored exercises"]
fn audit_authored_tactics() -> Result<(), String> {
    let root = std::path::Path::new(env!("WARZONE_REPO_ROOT"));
    let scene = crate::Scene::load(&root.join("assets/pack"))?;
    let out = root.join(".local/puzzle-audit-121226");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let limit = std::env::var("PUZZLE_NODES").map_or(60000, |s| s.parse().unwrap());
    for p in builtin_puzzles() {
        if std::env::var("PUZZLE_ID").is_ok_and(|id| id != p.id) {
            continue;
        }
        let result = run_case(&p, &scene, limit, false)?;
        let mut record = json!({"id":p.id,"side":p.side,"family":p.family,"plies":p.plies,"limit":limit,"authored":result});
        if p.attack_moves.len() > 1 {
            record["free_followups"] = run_case(&p, &scene, limit, true)?;
        }
        if matches!(p.goal, PuzzleGoal::Duel) && result["verdict"] == "refuted" {
            let mut survive = p.clone();
            survive.goal = PuzzleGoal::AvoidDefeat;
            record["avoid_defeat"] = run_case(&survive, &scene, limit, false)?;
        }
        if p.prove_endgame {
            let (c, b) = p.opening(&scene)?;
            record["endgame"] = p.duel_endgame(&c, &b)?;
        }
        println!("{} {} {}", p.id, result["verdict"], result["transitions"]);
        std::fs::write(
            out.join(format!("{}.json", p.id)),
            serde_json::to_vec(&record).unwrap(),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[path = "puzzle_forced_win.rs"]
mod forced_win;

#[path = "puzzle_frames.rs"]
mod frames;
