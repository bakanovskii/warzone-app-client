//! Generate nearby tactical exercises with an independently replayed three-ply win.
use super::*;
use std::collections::BTreeSet;

const SEED: u64 = 121226;
const DEPTH: u8 = 3;

fn sample(rng: &mut SelfPlayRng, n: usize) -> usize {
    (rng.uniform() * n as f64) as usize
}

// Do not change the unit types or combat rules. Jitter two troop locations and
// sometimes lower starting HP. The validator rejects blocked openings.
fn perturb(raw: &Value, p: &LabPuzzle, round: usize, rng: &mut SelfPlayRng) -> Value {
    let mut v = raw.clone();
    v["id"] = json!(format!("var-{}-{round:04}", p.id));
    v["goal"] = json!("win");
    v["objective"] = json!(p.objective());
    v["task"] = json!("Добейся победы за три полухода при любом ответе соперника.");
    v["plies"] = json!(DEPTH);
    v["prove_endgame"] = json!(false);
    v["source"] = json!(p.id);
    if let Some(moves) = v.get_mut("attack_moves").and_then(Value::as_array_mut) {
        moves.truncate(1);
    }
    for _ in 0..2 {
        let side = if sample(rng, 2) == 0 {
            "attack"
        } else {
            "defence"
        };
        let arr = v[side].as_array_mut().unwrap();
        let i = sample(rng, arr.len());
        let unit = &mut arr[i];
        if unit[0].as_u64().unwrap() >= 2000 {
            for axis in [1, 2] {
                let x = unit[axis].as_i64().unwrap();
                unit[axis] = json!(
                    (x + sample(rng, 5) as i64 - 2).clamp(0, i64::from(p.size[axis - 1]) - 1)
                );
            }
        }
        let hp = unit[3].as_u64().unwrap() as usize;
        if hp > 1 && sample(rng, 3) != 0 {
            unit[3] = json!(1 + sample(rng, hp));
        }
    }
    v
}

fn valid_board(p: &LabPuzzle, b: &Battle) -> bool {
    let mut occupied: BTreeSet<_> = p.rocks.iter().copied().collect();
    for u in &b.units {
        let (x, y, _, _) = state(p, u);
        let [w, h] = u.size();
        for a in x - w / 2..x - w / 2 + w {
            for t in y - h / 2..y - h / 2 + h {
                if a < 0 || a >= p.size[0] || t < 0 || t >= p.size[1] || !occupied.insert([a, t]) {
                    return false;
                }
            }
        }
    }
    true
}

fn try_case(
    p: &LabPuzzle,
    scene: &crate::Scene,
    seen: &mut BTreeSet<String>,
    limit: usize,
) -> Result<Option<(Value, Value)>, String> {
    let Ok((c, mut board)) = p.opening(scene) else {
        return Ok(None);
    };
    if !valid_board(p, &board) {
        return Ok(None);
    }
    let Ok((turn, mut frames)) = prepare(p, &c, &mut board) else {
        return Ok(None);
    };
    assert_eq!(turn, p.side);
    if self_play_terminal(&board).is_some() {
        return Ok(None);
    }
    // The fingerprint describes the actual starting position after the opening.
    let key = json!([
        p.size,
        p.rocks,
        turn,
        c.lab_objective,
        frames["units"],
        board.units.iter().map(|u| state(p, u)).collect::<Vec<_>>()
    ])
    .to_string();
    if !seen.insert(key) {
        return Ok(None);
    }
    for e in self_play_action_candidates(&c, &board, turn, false) {
        let mut next = board.clone();
        self_play_apply(&c, &mut next, turn, e.action)?;
        if self_play_terminal(&next) == Some(turn.sign()) {
            return Ok(None);
        }
    }
    let mut audit = Audit {
        puzzle: p,
        config: &c,
        cache: BTreeMap::new(),
        remaining: limit,
        cutoffs: 0,
        repeated: 0,
    };
    let Some(tree) = audit.visit(&board, turn, DEPTH)? else {
        return Ok(None);
    };
    if !tree.met || tree.branches.len() != 1 {
        return Ok(None);
    }
    let replies = &tree.branches[0].1;
    if replies.legal < 2
        || replies.reason != "all_replies"
        || replies
            .branches
            .iter()
            .any(|(_, child)| child.branches.len() != 1 || child.branches[0].1.reason != "terminal")
    {
        return Ok(None);
    }
    // Exclude puzzles where every choice wins. A losing alternative must have a certificate.
    let mut wrong = None;
    for edge in self_play_candidates(&c, &board, turn) {
        if edge.action == tree.branches[0].0 {
            continue;
        }
        let mut after = board.clone();
        self_play_apply(&c, &mut after, turn, edge.action)?;
        if let Some(refutation) = audit.visit(&after, turn.other(), DEPTH - 1)?
            && !refutation.met
        {
            replay(p, &c, &after, turn.other(), DEPTH - 1, &refutation)?;
            wrong = Some((edge.action, refutation));
            break;
        }
    }
    let Some((bad, _)) = wrong else {
        return Ok(None);
    };
    let checked = replay(p, &c, &board, turn, DEPTH, &tree)?;
    let result = json!({"id":p.id,"source_id":p.source,"winner":turn,"turn":turn,"depth":DEPTH,
        "tree":tree,"wrong_move":bad,"replayed_nodes":checked,"transitions":limit-audit.remaining,
        "opponent_replies":replies.legal});
    let key = if turn == SelfPlaySide::Attack {
        "attack"
    } else {
        "defence"
    };
    add_tree(p, &c, &board, &mut frames, key, &result)?;
    Ok(Some((result, frames)))
}

#[test]
#[ignore = "Offline deterministic nearby forced-win puzzles"]
fn generate_verified_variants() -> Result<(), String> {
    let root = Path::new(env!("WARZONE_REPO_ROOT"));
    let scene = crate::Scene::load(&root.join("assets/pack"))?;
    let out = root.join(".local/puzzle-audit-121226/generated");
    std::fs::create_dir_all(out.join("frames")).map_err(|e| e.to_string())?;
    let target: usize = std::env::var("PUZZLE_VARIANTS").map_or(512, |x| x.parse().unwrap());
    let limit = 4000;
    let raw: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("WARZONE_REPO_ROOT"),
        "/training/tactical-puzzles.json"
    )))
    .unwrap();
    let originals = builtin_puzzles();
    let mut seen = BTreeSet::new();
    let mut rng = SelfPlayRng(SEED);
    let mut cases = Vec::new();
    let mut counts = BTreeMap::<String, usize>::new();
    let mut attempts = 0;
    'outer: for round in 1..=512 {
        for (p, v) in originals.iter().zip(&raw) {
            if p.plies.is_none() || counts.get(&p.id).copied().unwrap_or_default() >= 48 {
                continue;
            }
            attempts += 1;
            let modified = perturb(v, p, round, &mut rng);
            if modified["attack"] == v["attack"] && modified["defence"] == v["defence"] {
                continue;
            }
            let generated: LabPuzzle =
                serde_json::from_value(modified.clone()).map_err(|e| e.to_string())?;
            let Some((mut row, frames)) = try_case(&generated, &scene, &mut seen, limit)? else {
                continue;
            };
            row["puzzle"] = modified;
            let name = format!("{}.json", generated.id);
            write(&out.join("frames").join(&name), &frames)?;
            write(&out.join(&name), &row)?;
            cases.push(
                json!({"id":generated.id,"source_id":p.id,"winner":p.side,"depth":DEPTH,
                "opponent_replies":row["opponent_replies"],"replayed_nodes":row["replayed_nodes"]}),
            );
            *counts.entry(p.id.clone()).or_default() += 1;
            if cases.len().is_multiple_of(16) || cases.len() == target {
                println!(
                    "accepted={} tried={} sources={}",
                    cases.len(),
                    attempts,
                    counts.len()
                );
                write(
                    &out.join("index.json"),
                    &json!({"seed":SEED,"requested":target,"cases":cases,
                    "attempts":attempts,"per_source":counts,"limit_per_search":limit}),
                )?;
            }
            if cases.len() >= target {
                break 'outer;
            }
        }
    }
    assert_eq!(cases.len(), target);
    Ok(())
}
