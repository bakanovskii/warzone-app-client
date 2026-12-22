//! Objective pictures are exercise symbols, not the white-bordered quest buttons.
use crate::interface::{Config, Node, pvp};

pub(super) fn clock(now: i64) -> String {
    let seconds = 86_400 - (now.rem_euclid(86_400) + 10_800) % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

pub(super) fn objective(c: &Config, name: &str) -> Option<Node> {
    let image = |group: &str, id: &str| {
        c.symbols
            .get(group)?
            .nodes
            .iter()
            .find(|n| n.kind == "image" && n.id == id)
            .cloned()
    };
    let node = match name {
        "badge" => c
            .quest_symbols
            .get("bc_gui_011_custom_quest_icon_pvp")?
            .nodes
            .first()?
            .clone(),
        "golden" => image("pvp_profile", "golden_trophy")?,
        "star" => image("pvp_stars", "start1")?,
        "vest" => image("training_item_normal", "defence_icon")?,
        "fuel" => image("quests_bottom", "oil_icon")?,
        "iron" => image("quests_bottom", "iron_icon")?,
        "clock" => c
            .symbols
            .get("production_speedup")?
            .nodes
            .iter()
            .find(|n| n.kind == "image" && n.rect[2..] == [40., 40.])?
            .clone(),
        // Both pictures exist in the IPA but neither is part of the campaign exercise list.
        #[cfg(ok_hud_preview)]
        "bc_gui_011_custom_quest_icon_headquarters"
        | "bc_gui_011_custom_quest_icon_cannon_turret" => {
            let (key, h) = if name.ends_with("headquarters") {
                ("hq", 156.)
            } else {
                ("cannon", 162.)
            };
            let mut node = pvp::panel_node(key, [0., 0., 164., h], "image");
            node.texture = format!("ok:quest:{key}");
            node
        }
        #[cfg(not(ok_hud_preview))]
        "bc_gui_011_custom_quest_icon_headquarters" => {
            image("battle_result_enemyItems", "headquaters")?
        }
        #[cfg(not(ok_hud_preview))]
        "bc_gui_011_custom_quest_icon_cannon_turret" => {
            let mut node = pvp::panel_node("cannon", [0., 0., 1., 1.], "image");
            node.texture = c.building_thumbs.get(&1022)?.clone();
            node
        }
        _ => c.exercise_icons.get(name)?.nodes.first()?.clone(),
    };
    Some(node)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Camera, Scene, daily,
        interface::{Action, View},
        production::State,
    };

    #[test]
    fn daily_timer_rolls_at_moscow_midnight() {
        assert_eq!(clock(21 * 3600 - 1), "00:00:01");
        assert_eq!(clock(21 * 3600), "24:00:00");
    }

    #[test]
    fn fallback_dialog_tracks_the_mission_and_keeps_all_buttons_visible() {
        check_dialog(super::super::daily_fallback::daily);
    }

    #[cfg(ok_hud_preview)]
    #[test]
    fn quest_dialog_tracks_the_mission_and_keeps_all_buttons_visible() {
        check_dialog(super::super::quest_dialog::daily);
    }

    fn check_dialog(render: fn(&mut View, &Scene, &State, &Camera, i64) -> bool) {
        let path = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
        let scene = Scene::load(&path).unwrap();
        let c = scene.interface.as_ref().unwrap();
        for key in ["star", "badge", "golden", "clock", "vest", "fuel", "iron"] {
            assert!(objective(c, key).is_some(), "{key}");
        }
        for suffix in [
            "headquarters",
            "minition_factory",
            "academy",
            "minigun_turret",
            "cannon_turret",
            "oil_derricksL1",
            "mineL1",
            "scoutL1",
            "trooperL1",
            "sniperL1",
            "bmp",
            "tank",
        ] {
            let key = format!("bc_gui_011_custom_quest_icon_{suffix}");
            assert!(objective(c, &key).is_some(), "{key}");
        }

        let mut initial = State::seed(&scene, "daily-dialog".into()).unwrap();
        initial.resources.insert("level".into(), 30);
        let now = 75_599;
        // Include both material icons and a banknote bonus to test the widest row.
        let mut state = (0..500)
            .find_map(|seed| {
                let mut s = initial.clone();
                daily::roll(&mut s, &scene, now, true, seed).unwrap();
                let awards = daily::current(&s)?.quest(false).awards;
                (awards.len() == 4 && awards.iter().any(|a| a.item_id == 4808)).then_some(s)
            })
            .unwrap();
        let day = daily::day(now);
        for action in [Action::DailyFight, Action::ClaimDaily(day)] {
            if action == Action::ClaimDaily(day) {
                for id in 1..=3 {
                    daily::record(
                        &mut state,
                        &daily::Battle {
                            id,
                            stars: 3,
                            win: true,
                            turns: 5,
                            squads: 2,
                            higher: true,
                            fuel: 2000,
                            iron: 500,
                            ..Default::default()
                        },
                    );
                }
            }
            for (width, height) in [(1366, 768), (812, 375), (360, 640)] {
                let camera = Camera {
                    width,
                    height,
                    x: 0.,
                    y: 0.,
                    zoom: 1.,
                };
                let mut v = View::default();
                assert!(render(&mut v, &scene, &state, &camera, now));
                assert!(v.modal);
                assert_eq!(v.hits.len(), 2);
                let mut paused = state.clone();
                paused
                    .systems
                    .as_mut()
                    .unwrap()
                    .set("__native_mission_paused".into(), 1);
                let mut preview = View::default();
                assert!(render(&mut preview, &scene, &paused, &camera, now));
                assert!(
                    preview
                        .hits
                        .iter()
                        .any(|h| h.action == Action::ResumeMission)
                );
                assert!(!preview.hits.iter().any(|h| h.action == action));
                for target in [Action::Close, action] {
                    let [x, y, w, h] = v.hits.iter().find(|h| h.action == target).unwrap().rect;
                    assert!(
                        x >= 0.
                            && y >= 0.
                            && x + w <= width as f64 + 0.01
                            && y + h <= height as f64 + 0.01
                    );
                }
                assert_eq!(
                    v.draws
                        .iter()
                        .filter(|d| d.node.id == "description_txt")
                        .count(),
                    3
                );
                assert_eq!(
                    v.draws
                        .iter()
                        .filter(|d| d.node.id == "quest_reward_value")
                        .count(),
                    4
                );
                assert!(
                    v.draws
                        .iter()
                        .any(|d| d.node.texture == c.item_icons[&4808].nodes[0].texture)
                );
            }
        }
    }
}
