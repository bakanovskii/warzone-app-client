//! Export matched post-Start PvP deployments without running a search.
//! cargo run --release --example raid_placements -- PACK < starts.jsonl > variants.jsonl
//! Add --wide after PACK for 32 layouts instead of the original eight.
//! Keep the same family and raid across variants. A non-null duplicate_of names
//! the first variant with exactly the same landing cells in deployed-unit order.
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, Write};
use std::path::Path;
use warzone_app_client::{
    Scene,
    battle::{Battle, Config, GRID, Mission, OFFSET, Unit},
    online::RAID,
};

type Cell = [i32; 2];

fn cell(unit: &Unit) -> Cell {
    unit.cell().map(|n| n - OFFSET)
}

fn distance(a: Cell, b: Cell) -> i32 {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs())
}

fn plans(
    cells: &[Cell],
    original: Vec<Cell>,
    hq: Cell,
    wide: Option<&Battle>,
) -> Vec<(&'static str, Vec<Cell>)> {
    let n = original.len();
    let closest = |a: Cell, b: Cell| {
        let [dx, dy] = [a[0] - b[0], a[1] - b[1]];
        (distance(a, b), dx * dx + dy * dy, a)
    };
    let near = *cells.iter().min_by_key(|&&p| closest(p, hq)).unwrap();
    let far = *cells.iter().max_by_key(|&&p| closest(p, near)).unwrap();
    // Choose opposite flanks relative to the line from the HQ to the near landing.
    let cross = |p: Cell| (near[0] - hq[0]) * (p[1] - hq[1]) - (near[1] - hq[1]) * (p[0] - hq[0]);
    let flank = |sign: i32| {
        *cells
            .iter()
            .min_by_key(|&&p| (sign * cross(p), closest(p, hq)))
            .unwrap()
    };
    let compact = |anchor| {
        let mut points = cells.to_vec();
        points.sort_unstable_by_key(|&p| (distance(p, anchor), closest(p, hq)));
        points.truncate(n);
        points
    };
    let close = compact(near);
    let other = compact(far);
    let combine = |a: &[Cell], b: &[Cell]| {
        let mut taken = BTreeSet::new();
        let mut fronts = [a.iter(), b.iter()];
        (0..n)
            .map(|i| *fronts[i % 2].find(|&&p| taken.insert(p)).unwrap())
            .collect::<Vec<_>>()
    };
    let split = combine(&close, &other);
    let mut spread = vec![far];
    let mut gaps = vec![i32::MAX; cells.len()];
    while spread.len() < n {
        let last = *spread.last().unwrap();
        for (&p, gap) in cells.iter().zip(&mut gaps) {
            *gap = (*gap).min(distance(p, last));
        }
        let (&point, _) = cells
            .iter()
            .zip(&gaps)
            .max_by_key(|&(&p, &gap)| (gap, Reverse(closest(p, hq))))
            .unwrap();
        spread.push(point);
    }
    let left = compact(flank(-1));
    let right = compact(flank(1));
    let mut result = vec![
        ("original", original),
        ("close", close.clone()),
        ("close_reverse", close.iter().copied().rev().collect()),
        ("split", split.clone()),
        ("split_reverse", split.iter().copied().rev().collect()),
        ("left", left.clone()),
        ("right", right.clone()),
        ("spread", spread.clone()),
    ];
    let Some(board) = wide else { return result };
    // Permute the assigned cells, preserving the original profile and actor indices.
    let army: Vec<_> = board.units.iter().filter(|u| u.own).collect();
    let assign = |front: &[Cell], stat: fn(&Unit) -> i32| {
        let mut order: Vec<_> = (0..n).collect();
        order.sort_by_key(|&i| Reverse(stat(army[i])));
        let mut out = vec![[0, 0]; n];
        for (i, &p) in order.into_iter().zip(front) {
            out[i] = p;
        }
        out
    };
    let hp = |u: &Unit| u.hp;
    let speed = |u: &Unit| u.speed;
    let damage = |u: &Unit| u.attack;
    let guards: Vec<_> = board
        .units
        .iter()
        .filter(|u| u.enemy && u.hp > 0 && u.kind == "unit")
        .collect();
    let buildings: Vec<_> = board
        .units
        .iter()
        .filter(|u| !u.own && u.hp > 0 && !u.damaged && u.kind == "building" && u.id != 1000)
        .collect();
    let target_front = |targets: &[&Unit]| {
        let anchor = *cells
            .iter()
            .min_by_key(|&&p| {
                let nearest = targets.iter().map(|u| (distance(p, cell(u)), u.hp)).min();
                (nearest, closest(p, hq))
            })
            .unwrap();
        compact(anchor)
    };
    let building = target_front(&buildings);
    let guard = target_front(&guards);
    // Match the Start activation distance. Safety here is a visible spacing heuristic.
    let mut pressure: Vec<_> = cells
        .iter()
        .map(|&p| {
            let gaps = guards.iter().map(|u| distance(p, cell(u)) - u.speed);
            let active = gaps.clone().filter(|&gap| gap <= 0).count();
            let gap = gaps.min().unwrap_or(GRID);
            (active, gap, p)
        })
        .collect();
    pressure.sort_unstable_by_key(|&(active, gap, p)| (active, Reverse(gap), closest(p, hq)));
    let safe: Vec<_> = pressure.iter().take(n).map(|t| t.2).collect();
    pressure.sort_unstable_by_key(|&(active, gap, p)| (Reverse(active), gap, closest(p, hq)));
    let contact: Vec<_> = pressure.iter().take(n).map(|t| t.2).collect();
    let side = |axis: usize, sign: i32| {
        compact(
            *cells
                .iter()
                .min_by_key(|&&p| (sign * p[axis], closest(p, hq)))
                .unwrap(),
        )
    };
    let pincer = combine(&left, &right);
    result.extend([
        ("close_hp", assign(&close, hp)),
        ("close_range", assign(&close, Unit::range)),
        ("close_speed", assign(&close, speed)),
        ("close_damage", assign(&close, damage)),
        ("left_hp", assign(&left, hp)),
        ("right_hp", assign(&right, hp)),
        ("far", other.clone()),
        ("far_range", assign(&other, Unit::range)),
        ("building", building.clone()),
        ("building_damage", assign(&building, damage)),
        ("guard", guard.clone()),
        ("guard_range", assign(&guard, Unit::range)),
        ("safe", safe.clone()),
        ("safe_speed", assign(&safe, speed)),
        ("contact", contact.clone()),
        ("contact_hp", assign(&contact, hp)),
        ("north", side(1, 1)),
        ("south", side(1, -1)),
        ("west", side(0, 1)),
        ("east", side(0, -1)),
        ("pincer", pincer.clone()),
        ("pincer_hp", assign(&pincer, hp)),
        ("split_speed", assign(&split, speed)),
        ("spread_range", assign(&spread, Unit::range)),
    ]);
    result
}

fn placement(
    board: &Battle,
    cfg: &Config,
    indices: &[usize],
    cells: &[Cell],
    targets: &[Cell],
) -> Result<Battle, String> {
    let mut next = board.clone();
    let mut occupied: BTreeMap<_, _> = indices.iter().map(|&i| (cell(&next.units[i]), i)).collect();
    // Use a legal vacant cell to break cycles, e.g. when swapping two raiders.
    for (&i, &to) in indices.iter().zip(targets) {
        let from = cell(&next.units[i]);
        if let Some(&j) = occupied.get(&to)
            && j != i
        {
            let spare = cells
                .iter()
                .find(|p| !occupied.contains_key(*p))
                .ok_or("Swapping landings requires a vacant legal cell")?;
            if !next.reposition(cfg, &next.units[j].uid.clone(), *spare) {
                return Err("The game rejected the temporary landing".into());
            }
            occupied.insert(*spare, j);
        }
        if !next.reposition(cfg, &next.units[i].uid.clone(), to) {
            return Err("The game rejected a planned landing".into());
        }
        occupied.remove(&from);
        occupied.insert(to, i);
    }
    next.start(cfg)?;
    Ok(next)
}

fn generate(cfg: &mut Config, row: &Value, wide: bool) -> Result<Vec<Value>, String> {
    let mission: Mission =
        serde_json::from_value(row["mission"].clone()).map_err(|e| e.to_string())?;
    let mut board: Battle =
        serde_json::from_value(row["position"].clone()).map_err(|e| e.to_string())?;
    if row["raid"].as_u64().is_none()
        || mission.mission != RAID
        || board.mission != mission.mission
        || board.phase != "battle"
        || board.energy != 0
        || board.result.is_some()
        || board.pvp.is_none()
        || mission.opponent.is_none()
        || !board.triggers.is_empty()
        || row["position"]["queue"]
            .as_array()
            .is_none_or(|q| !q.is_empty())
    {
        return Err("Expected an archived PvP start immediately after deployment".into());
    }
    let hq = board
        .units
        .iter()
        .find(|u| u.id == 1000 && !u.own && u.hp > 0)
        .map(cell)
        .ok_or("Missing headquarters")?;
    let mut indices = Vec::new();
    let mut original = Vec::new();
    board.phase = "placement".into();
    for (i, u) in board.units.iter_mut().enumerate() {
        if u.own {
            if u.hp <= 0 || u.profile.is_none() {
                return Err("Invalid deployed unit".into());
            }
            indices.push(i);
            original.push(cell(u));
        } else if u.enemy && u.kind == "unit" && u.mode == 2 && !u.by_trigger {
            // Undo proximity activation exactly as RaidPattern::deploy does.
            u.mode = 0;
        }
    }
    if indices.is_empty() || original.iter().collect::<BTreeSet<_>>().len() != indices.len() {
        return Err("Missing or overlapping raiders".into());
    }
    cfg.missions.insert(board.mission.clone(), mission.into());
    let mut replay = board.clone();
    replay.start(cfg)?;
    let input: Battle =
        serde_json::from_value(row["position"].clone()).map_err(|e| e.to_string())?;
    if serde_json::to_value(&replay).unwrap() != serde_json::to_value(&input).unwrap() {
        return Err("Replaying Start changed the original deployment".into());
    }
    let mut legal = BTreeSet::new();
    for &i in &indices {
        let u = &board.units[i];
        if !board.can_reposition(cfg, &u.uid, cell(u)) {
            return Err("Original deployment is not legal on this map".into());
        }
        legal.insert(cell(u));
    }
    for z in cfg.missions[RAID].zones.iter().filter(|z| z.kind == 2) {
        for x in z.x.max(-OFFSET)..z.x.saturating_add(z.w).min(GRID - OFFSET) {
            for y in z.y.max(-OFFSET)..z.y.saturating_add(z.h).min(GRID - OFFSET) {
                if board
                    .placement_cell(cfg, [x, y], board.units[indices[0]].id)
                    .is_some()
                {
                    legal.insert([x, y]);
                }
            }
        }
    }
    let legal: Vec<_> = legal.into_iter().collect();
    let mut seen = BTreeMap::new();
    let mut output = Vec::new();
    for (name, targets) in plans(&legal, original, hq, wide.then_some(&board)) {
        let mut result = row.clone();
        let duplicate = seen.get(&targets).copied();
        result["placement"] = name.into();
        result["duplicate_of"] = Value::from(duplicate);
        if name != "original" {
            let next = placement(&board, cfg, &indices, &legal, &targets)?;
            result["position"] = serde_json::to_value(&next).map_err(|e| e.to_string())?;
        }
        seen.entry(targets).or_insert(name);
        output.push(result);
    }
    Ok(output)
}

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    const USAGE: &str = "Usage: raid_placements PACK [--wide] < starts.jsonl > variants.jsonl";
    let pack = args.next().ok_or(USAGE)?;
    let wide = match args.next() {
        None => false,
        Some(flag) if flag == "--wide" && args.next().is_none() => true,
        _ => return Err(USAGE.into()),
    };
    let scene = Scene::load(Path::new(&pack))?;
    let mut cfg = scene
        .combat
        .as_deref()
        .ok_or("Missing combat rules")?
        .clone();
    let mut out = io::BufWriter::new(io::stdout().lock());
    for (i, line) in io::stdin().lock().lines().enumerate() {
        let row: Value = serde_json::from_str(&line.map_err(|e| e.to_string())?)
            .map_err(|e| format!("Line {}: {e}", i + 1))?;
        for start in generate(&mut cfg, &row, wide).map_err(|e| format!("Line {}: {e}", i + 1))? {
            serde_json::to_writer(&mut out, &start).map_err(|e| e.to_string())?;
            writeln!(out).map_err(|e| e.to_string())?;
        }
    }
    out.flush().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use warzone_app_client::battle::ArmyUnit;

    fn start(army: &[Cell]) -> (Config, Value) {
        let def = |group| {
            json!({
                "group": group, "alias": "", "model": "", "width": 1, "height": 1,
                "health": 10, "attack": 4, "distance": 1, "speed": 2, "ability": 0, "heavy": false
            })
        };
        let mission = json!({
            "mission": RAID, "mission_id":5991, "title":"",
            "opponent":{"name":"", "level":1, "resources":[0,0,0],"honor":[-10,1,3,5]},
            "fog":[16,16,30,30], "map_data":[], "locked":[], "fractions":[],
            "entities":[{"uid":"hq", "id":1000, "x":10, "y":10},
                        {"uid":"guard", "id":2001, "x":8, "y":10, "fraction":"enemy"}],
            "zones":[{"type":2, "name":"near","x":6,"y":9,"w":3,"h":3},
                     {"type":2, "name":"far","x":20,"y":20,"w":3,"h":3}],
            "triggers":[],"obstacles":[]
        });
        let cfg: Config = serde_json::from_value(json!({
            "defs":{"1000":def("buildings"), "2001":def("units")},
            "missions":{(RAID):mission}
        }))
        .unwrap();
        let roster = (0..=army.len())
            .map(|n| ArmyUnit {
                uid: format!("unit{n}"),
                type_id: 2001,
            })
            .collect();
        let mut board = Battle::new(&cfg, RAID, roster).unwrap();
        for &p in army {
            assert!(board.place(&cfg, p, 2001).unwrap());
        }
        board.start(&cfg).unwrap();
        (
            cfg,
            json!({"raid":4,"family":"hold","mission":mission,"position":board}),
        )
    }

    #[test]
    fn matched_placements_preserve_profiles_and_recompute_activation() {
        // Move two adjacent units through each other's cells in close_reverse.
        let (mut cfg, row) = start(&[[8, 9], [8, 11], [7, 10]]);
        let variants = generate(&mut cfg, &row, false).unwrap();
        assert_eq!(variants.len(), 8);
        assert_eq!(variants[0]["position"], row["position"]);
        assert_eq!(variants, generate(&mut cfg, &row, false).unwrap());
        let positions = |n: usize| {
            let b: Battle = serde_json::from_value(variants[n]["position"].clone()).unwrap();
            b.units
                .iter()
                .filter(|u| u.own)
                .map(cell)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            positions(1),
            positions(2).into_iter().rev().collect::<Vec<_>>()
        );
        assert_eq!(
            positions(3),
            positions(4).into_iter().rev().collect::<Vec<_>>()
        );
        assert!(distance(positions(3)[0], positions(3)[1]) > 8);
        for variant in variants {
            assert_eq!(variant["family"], "hold");
            assert_eq!(variant["mission"], row["mission"]);
            let b = &variant["position"];
            assert_eq!(b["roster"], row["position"]["roster"]);
            assert_eq!(b["energy"], 0);
            assert_eq!(b["phase"], "battle");
            let mut landing: Battle = serde_json::from_value(b.clone()).unwrap();
            landing.phase = "placement".into();
            for (i, u) in landing.units.iter().enumerate().filter(|(_, u)| u.own) {
                assert!(landing.can_reposition(&cfg, &u.uid, cell(u)));
                assert_eq!(
                    b["units"][i]["profile"],
                    row["position"]["units"][i]["profile"]
                );
            }
        }
        let (mut cfg, row) = start(&[[22, 22]]);
        let variants = generate(&mut cfg, &row, false).unwrap();
        assert_eq!(variants[0]["position"]["units"][1]["mode"], 0);
        assert_eq!(variants[1]["position"]["units"][1]["mode"], 2);
        assert_eq!(variants[2]["duplicate_of"], "close");
        assert_eq!(variants[7]["position"]["units"][1]["mode"], 0);
    }

    #[test]
    fn wide_preserves_legacy_starts_and_assigns_units_by_visible_properties() {
        let (mut cfg, mut row) = start(&[[22, 22], [21, 21], [20, 20]]);
        row["position"]["units"][4]["hp"] = json!(20);
        row["position"]["units"][4]["hp_max"] = json!(20);
        row["position"]["units"][3]["speed"] = json!(5);
        let normal = generate(&mut cfg, &row, false).unwrap();
        let wide = generate(&mut cfg, &row, true).unwrap();
        assert_eq!(wide.len(), 32);
        assert_eq!(normal, wide[..8]);
        let mut names = BTreeSet::new();
        let mut seen = BTreeMap::new();
        for r in &wide {
            let name = r["placement"].as_str().unwrap();
            assert!(names.insert(name));
            let mut board: Battle = serde_json::from_value(r["position"].clone()).unwrap();
            assert_eq!(board.phase, "battle");
            board.phase = "placement".into();
            let mut assigned = Vec::new();
            for u in board.units.iter().filter(|u| u.own) {
                assert!(board.can_reposition(&cfg, &u.uid, cell(u)));
                assigned.push(cell(u));
            }
            assert_eq!(r["duplicate_of"], json!(seen.get(&assigned)));
            seen.entry(assigned).or_insert(name);
        }
        let battle = |name| -> Battle {
            let r = wide.iter().find(|r| r["placement"] == name).unwrap();
            serde_json::from_value(r["position"].clone()).unwrap()
        };
        let near = cell(&battle("close").units[2]);
        assert_eq!(cell(&battle("close_hp").units[4]), near);
        assert_eq!(cell(&battle("close_speed").units[3]), near);
        assert_eq!(battle("contact").units[1].mode, 2);
        assert_eq!(battle("safe").units[1].mode, 0);
    }

    #[test]
    fn rejects_midgame_and_inconsistent_guard_states() {
        let (mut cfg, mut row) = start(&[[22, 22]]);
        row["position"]["energy"] = json!(1);
        assert!(generate(&mut cfg, &row, false).is_err());
        row["position"]["energy"] = json!(0);
        row["position"]["units"][1]["mode"] = json!(2);
        assert!(generate(&mut cfg, &row, false).is_err());
    }
}
