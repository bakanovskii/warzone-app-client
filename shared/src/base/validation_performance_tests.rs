//! Optional diagnostics use an operator-supplied copy, never a live account.
use crate::{Scene, production::State};
use std::{path::Path, time::Instant};
#[test]
#[ignore = "set WARZONE_PROFILE_PROBE_DATA to a private saved State JSON"]
fn validation_stage_timings() {
    let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    let state: State = serde_json::from_slice(
        &std::fs::read(std::env::var("WARZONE_PROFILE_PROBE_DATA").expect("private State path"))
            .unwrap(),
    )
    .unwrap();
    macro_rules! bench {
        ($name:ident) => {{
            let start = Instant::now();
            for _ in 0..5 {
                state.$name(&scene).unwrap();
            }
            println!(
                "{} {:.3} ms",
                stringify!($name),
                start.elapsed().as_secs_f64() * 200.
            );
        }};
    }
    println!(
        "entities={} actions={}",
        state.entities.len(),
        state.actions.len()
    );
    bench!(validate);
    bench!(validate_world);
    bench!(validate_construction);
    bench!(validate_lifecycle);
    bench!(validate_workshop);
    bench!(validate_research);
    bench!(validate_purchases);
    bench!(validate_obstacles);
    bench!(validate_expansions);
    bench!(validate_shop_accesses);
    bench!(validate_upgrades);
    bench!(validate_upgrade_gathers);
    bench!(validate_production_gathers);
    bench!(validate_mission);
    bench!(validate_quest_story);
    bench!(validate_achievement_claims);
    bench!(validate_process_cancels);
}
