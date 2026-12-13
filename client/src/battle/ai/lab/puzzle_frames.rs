//! Replay saved certificates using the battle engine, without modifying their nodes.
use super::*;
use std::path::Path;

type CellState = (i32, i32, i32, bool);
type Changes = Vec<(usize, i32, i32, i32, bool)>;

fn origin(p: &LabPuzzle) -> [i32; 2] {
    p.origin.map(|x| x + OFFSET)
}

fn state(p: &LabPuzzle, u: &Unit) -> CellState {
    let [x, y] = u.cell();
    let [a, b] = origin(p);
    (x - a, y - b, u.hp, u.damaged)
}

fn delta(p: &LabPuzzle, before: &Battle, after: &Battle) -> Changes {
    assert_eq!(before.units.len(), after.units.len());
    after
        .units
        .iter()
        .enumerate()
        .filter_map(|(i, u)| {
            assert_eq!(u.uid, before.units[i].uid);
            let cell = state(p, u);
            (cell != state(p, &before.units[i])).then_some((i, cell.0, cell.1, cell.2, cell.3))
        })
        .collect()
}

fn initial(p: &LabPuzzle, b: &Battle) -> Value {
    let units: Vec<_> = b
        .units
        .iter()
        .map(|u| {
            let [w, h] = u.size();
            json!({"id":u.id,"type_id":u.id,"slot":u.profile.as_deref().unwrap_or(&u.uid).trim_start_matches("puzzle-"),
            "side":if u.own {"attack"}else{"defence"},"kind":u.kind,
            "w":w,"h":h,"hp_max":u.hp_max,"attack":u.attack,"range":u.distance,
            "effective_range":u.range(),"speed":u.speed,"ability":u.ability,"heavy":u.heavy})
        })
        .collect();
    let cells: Vec<_> = b.units.iter().map(|u| state(p, u)).collect();
    for (cell, spec) in cells.iter().zip(p.defence.iter().chain(&p.attack)) {
        assert_eq!((cell.0, cell.1, cell.2), (spec.1, spec.2, spec.3));
    }
    json!({"id":p.id,"origin":origin(p),"size":p.size,"rocks":p.rocks,"units":units,
        "initial":cells,"opening":[],"trees":{},"results":{}})
}

fn prepare(p: &LabPuzzle, c: &Config, b: &mut Battle) -> Result<(SelfPlaySide, Value), String> {
    let mut frames = initial(p, b);
    let mut side = SelfPlaySide::Attack;
    if p.side == SelfPlaySide::Defence && p.plies.is_some() {
        let before = b.clone();
        let a = p.opening_move(c, b)?;
        self_play_apply(c, b, side, a)?;
        frames["opening"] = json!(delta(p, &before, b));
        frames["opening_action"] = json!(a);
        side = side.other();
    }
    frames["turn"] = json!(side);
    Ok((side, frames))
}

#[derive(Default)]
struct Stream {
    deltas: Vec<Changes>,
    results: Vec<(usize, String)>,
}

impl Stream {
    fn walk(
        &mut self,
        p: &LabPuzzle,
        c: &Config,
        board: &Battle,
        side: SelfPlaySide,
        node: &Value,
    ) -> Result<(), String> {
        let edges = node["branches"]
            .as_array()
            .ok_or("Missing certificate branches")?;
        if edges.is_empty() {
            return Ok(());
        }
        if self_play_terminal(board).is_some() {
            return Err("Play continued after terminal state".into());
        }
        let legal = self_play_candidates(c, board, side);
        for edge in edges {
            let action: SelfPlayAction =
                serde_json::from_value(edge[0].clone()).map_err(|e| e.to_string())?;
            if !legal.iter().any(|e| e.action == action) {
                return Err(format!("Illegal action {action:?} in {}", p.id));
            }
            let mut next = board.clone();
            self_play_apply(c, &mut next, side, action)?;
            if let Some(result) = &next.result {
                self.results.push((self.deltas.len(), result.clone()));
            }
            self.deltas.push(delta(p, board, &next));
            self.walk(p, c, &next, side.other(), &edge[1])?;
        }
        Ok(())
    }
}

fn add_tree(
    p: &LabPuzzle,
    c: &Config,
    board: &Battle,
    frames: &mut Value,
    key: &str,
    record: &Value,
) -> Result<(), String> {
    let tree = &record["tree"];
    if tree.is_null() {
        return Ok(());
    }
    let turn = serde_json::from_value(frames["turn"].clone()).map_err(|e| e.to_string())?;
    let mut stream = Stream::default();
    stream.walk(p, c, board, turn, tree)?;
    assert_eq!(json!(stream.deltas.len() + 1), record["replayed_nodes"]);
    frames["trees"][key] = json!(stream.deltas);
    frames["results"][key] = json!(stream.results);
    Ok(())
}

fn write(path: &Path, data: &Value) -> Result<(), String> {
    std::fs::write(path, serde_json::to_vec(data).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

#[test]
#[ignore = "Offline rendering inputs from existing checked proof trees"]
fn audit_render_frames() -> Result<(), String> {
    let root = Path::new(env!("WARZONE_REPO_ROOT"));
    let scene = crate::Scene::load(&root.join("assets/pack"))?;
    let src = root.join(".local/puzzle-audit-121226");
    let out = src.join("frames");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    for p in builtin_puzzles() {
        let (c, mut board) = p.opening(&scene)?;
        let (_, mut frames) = prepare(&p, &c, &mut board)?;
        let name = format!("{}.json", p.id);
        for (dir, keys) in [
            ("", &["authored", "avoid_defeat", "free_followups"][..]),
            ("forced-win", &["attack", "defence"][..]),
        ] {
            let path = src.join(dir).join(&name);
            let record: Value =
                serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            assert_eq!(record["id"], p.id);
            let opening = if dir.is_empty() {
                &record["authored"]["fixed_opening"]
            } else {
                &record["fixed_opening"]
            };
            assert_eq!(opening, &frames["opening_action"]);
            for key in keys {
                add_tree(&p, &c, &board, &mut frames, key, &record[key])?;
            }
        }
        println!(
            "{} trees={}",
            p.id,
            frames["trees"].as_object().unwrap().len()
        );
        write(&out.join(name), &frames)?;
    }
    Ok(())
}

#[path = "puzzle_variants.rs"]
mod variants;

/// Keep Mini's actual opening fixed, then find the opposing reply
/// that denies a win by the deadline against every remaining continuation.
#[test]
#[ignore = "Offline counterexamples to Mini openings on generated puzzles"]
fn replay_mini_mistakes() -> Result<(), String> {
    let root = Path::new(env!("WARZONE_REPO_ROOT"));
    let scene = crate::Scene::load(&root.join("assets/pack"))?;
    let src = root.join(".local/puzzle-audit-121226/generated");
    let dest = src.join("counterexamples");
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    let load = |name: &str| -> Result<Value, String> {
        let data = std::fs::read(src.join(name)).map_err(|e| e.to_string())?;
        serde_json::from_slice(&data).map_err(|e| e.to_string())
    };
    let report = load("verification.json")?;
    let mut total = 0;
    for row in report["rows"]
        .as_array()
        .ok_or("Missing verified puzzles")?
    {
        if row["winning"]
            .as_array()
            .ok_or("Missing winners")?
            .contains(&row["mini24"])
        {
            continue;
        }
        let id = row["id"].as_str().ok_or("Missing puzzle id")?;
        assert!(id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        let name = format!("{id}.json");
        let p: LabPuzzle =
            serde_json::from_value(load(&name)?["puzzle"].clone()).map_err(|e| e.to_string())?;
        assert_eq!(p.id, id);
        let (c, mut board) = p.opening(&scene)?;
        let (turn, mut frames) = prepare(&p, &c, &mut board)?;
        let first = serde_json::from_value(row["mini24"].clone()).map_err(|e| e.to_string())?;
        assert_eq!(p.side, turn);
        assert!(matches!(p.goal, PuzzleGoal::Win));
        let depth = p.plies.ok_or("Missing deadline")?;
        let mut next = board.clone();
        self_play_apply(&c, &mut next, turn, first)?;
        let mut audit = Audit {
            puzzle: &p,
            config: &c,
            cache: BTreeMap::new(),
            remaining: 100000,
            cutoffs: 0,
            repeated: 0,
        };
        let proof = audit
            .visit(&next, turn.other(), depth - 1)?
            .ok_or("Incomplete search")?;
        assert!(!proof.met);
        let count = replay(&p, &c, &next, turn.other(), depth - 1, &proof)?;
        let record = json!({"tree":{"legal":1, "reason":"fixed_mini", "met":false,
            "branches":[[first,proof]]}, "replayed_nodes":count+1});
        add_tree(&p, &c, &board, &mut frames, "mini", &record)?;
        write(&dest.join(name), &json!({"proof":record, "frames":frames}))?;
        total += 1;
    }
    println!("Verified {total} missed wins");
    Ok(())
}
