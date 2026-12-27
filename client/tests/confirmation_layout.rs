use std::path::Path;
use warzone_app_client::{
    Camera, Scene,
    interface::{
        Action, View,
        decisions::{self, Decision::*},
    },
    production::State,
};

#[test]
fn decision_cards_isolate_input_and_fit_the_screen() {
    let mut scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    let flash = scene
        .interface
        .as_ref()
        .unwrap()
        .production_dialogs
        .contains_key("speed_stop");
    for locale in [1, 0] {
        scene.select_language(locale).unwrap();
        let mut state = State::seed(&scene, "decision-cards".into()).unwrap();
        state
            .systems
            .as_mut()
            .unwrap()
            .set("langID".into(), i64::from(locale));
        for (width, height) in [(320, 640), (844, 390), (1120, 670), (1920, 1080)] {
            let cam = Camera {
                x: 0.,
                y: 0.,
                zoom: 1.,
                width,
                height,
            };
            for kind in [
                Surrender,
                EndTruce,
                Refill,
                Disband(2001),
                Disband(2015),
                Disband(2009),
                Component(4802, 174),
                Component(4805, 227),
            ] {
                let mut v = View::default();
                v.hits.push(warzone_app_client::interface::Hit {
                    rect: [0., 0., 5., 5.],
                    action: Action::EnergyBuy,
                });
                assert_eq!(
                    decisions::show(&mut v, &scene, &state, &cam, kind).is_some(),
                    flash
                );
                if !flash {
                    assert!(v.draws.is_empty() && !v.modal);
                    assert_eq!(v.hits.len(), 1);
                    continue;
                }
                assert!(v.modal);
                assert_eq!(v.hits.len(), 3);
                if matches!(kind, EndTruce | Surrender) {
                    let question = &v
                        .draws
                        .iter()
                        .find(|d| d.node.id == "battle_question")
                        .unwrap()
                        .node;
                    let buttons = v
                        .hits
                        .iter()
                        .find(|h| h.action == Action::Confirm)
                        .unwrap()
                        .rect;
                    let s = buttons[3] / 34.;
                    assert!(question.parents.iter().any(|p| p == "source_center_lines"));
                    assert!((question.rect[1] + question.rect[3] - buttons[1]).abs() < 0.01);
                    let top = (height as f64 - 139. * s) / 2. + 16. * s;
                    assert!((question.rect[1] - top).abs() < 0.01);
                    if matches!(kind, EndTruce) {
                        assert_eq!(question.text.lines().count(), 2);
                    }
                }
                assert_eq!(
                    v.hits
                        .iter()
                        .filter(|h| h.action == Action::Confirm)
                        .count(),
                    1
                );
                for hit in &v.hits {
                    assert!(matches!(hit.action, Action::Confirm | Action::Dismiss));
                    let [x, y, w, h] = hit.rect;
                    assert!(x >= 0. && y >= 0. && x + w <= width as f64 && y + h <= height as f64);
                    assert_eq!(
                        v.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                        Some(hit.action)
                    );
                }
                if let Component(_, cost) = kind {
                    let close = v.hits[0].rect;
                    let plate = &v
                        .draws
                        .iter()
                        .find(|d| d.node.source == Some([0, 42, 460, 120]))
                        .unwrap()
                        .node;
                    assert!(plate.rect[1] > close[1] + close[3]);
                    assert!(
                        v.draws.iter().any(|d| d.node.id == "item_purchase_price"
                            && d.node.text == cost.to_string())
                    );
                }
                if let Disband(_) = kind {
                    assert!(v.hits[1].rect[2] > v.hits[2].rect[2]);
                    let rect =
                        |id: &str| v.draws.iter().find(|d| d.node.id == id).unwrap().node.rect;
                    let [x, y, w, h] = rect("disband_preview");
                    let [tx, ty, tw, th] = rect("bottomTileImg");
                    assert!((x + w / 2. - tx - tw / 2.).abs() < 0.01);
                    assert!(y + h >= ty + th / 2. && y + h < ty + th);
                }
            }
        }
    }
    let mut state = State::seed(&scene, "fallback".into()).unwrap();
    state.systems.as_mut().unwrap().set("langID".into(), 1);
    scene
        .interface
        .as_mut()
        .unwrap()
        .production_dialogs
        .remove("speed_stop");
    let cam = Camera {
        x: 0.,
        y: 0.,
        zoom: 1.,
        width: 640,
        height: 390,
    };
    let mut v = View::default();
    assert!(decisions::show(&mut v, &scene, &state, &cam, Disband(2015)).is_none());
    assert!(v.draws.is_empty() && v.hits.is_empty() && !v.modal);
}

#[test]
fn material_help_follows_clicks_and_blocks_the_shop_below() {
    use warzone_app_client::interface::Hit;
    let mut scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    for locale in [1, 0] {
        scene.select_language(locale).unwrap();
        for (width, height) in [(320, 640), (844, 390), (1120, 670), (1920, 1080)] {
            let camera = Camera {
                x: 0.,
                y: 0.,
                zoom: 1.,
                width,
                height,
            };
            let s = warzone_app_client::hud::scale(&camera);
            for (name, y) in [
                ("upgrade_unit_item01", 53.),
                ("upgrade_unit_item01", 109.),
                ("upgrade_unit_item01", 165.),
                ("research_unit_item01", 119.),
            ] {
                let frame =
                    scene.interface.as_ref().unwrap().symbols[name].frames["tapZoneItemInfo"];
                let rect = [
                    width as f64 * 0.5,
                    height as f64 * 0.5 + (y - 160.) * s,
                    frame[2] * s,
                    frame[3] * s,
                ];
                let materials: std::collections::BTreeSet<u32> = scene
                    .upgrades
                    .as_ref()
                    .unwrap()
                    .items
                    .values()
                    .flat_map(|job| job.items.keys().copied())
                    .chain(
                        scene
                            .research
                            .as_ref()
                            .unwrap()
                            .items
                            .values()
                            .flat_map(|job| job.items.keys().copied()),
                    )
                    .collect();
                assert!(materials.len() >= 8);
                for id in materials.into_iter().chain([4809]) {
                    let mut view = View::default();
                    view.hits.push(Hit {
                        action: Action::BuyMaterial(id),
                        rect: [0., 0., width as f64, height as f64],
                    });
                    view.hits.push(Hit {
                        action: Action::MaterialInfo(id),
                        rect,
                    });
                    warzone_app_client::interface_upgrades::material_info(
                        &mut view, &scene, &camera, id,
                    );
                    assert!(view.modal);
                    if id == 4809 {
                        // This catalogue entry has a description but no picture.
                        assert!(view.hits.iter().any(|hit| hit.action == Action::Close));
                        assert!(
                            !view
                                .hits
                                .iter()
                                .any(|hit| matches!(hit.action, Action::BuyMaterial(_)))
                        );
                        continue;
                    }
                    assert_eq!(view.hit(1, 1), Some(Action::Dismiss), "{locale} {id}");
                    assert_eq!(
                        view.hit((rect[0] + 5.) as i32, (rect[1] + 4.) as i32),
                        Some(Action::MaterialInfo(id))
                    );
                    let bg = view
                        .draws
                        .iter()
                        .find(|d| d.node.id == "material_tip")
                        .unwrap()
                        .node
                        .rect;
                    assert!(
                        bg[0] >= 0.
                            && bg[1] >= 0.
                            && bg[0] + bg[2] <= width as f64
                            && bg[1] + bg[3] <= height as f64
                    );
                    if y == 109. {
                        let top = (height as f64 - 320. * s) * 0.5;
                        assert!(bg[1] >= top + 216. * s && bg[1] + bg[3] < top + 275. * s);
                        assert!(bg[0] >= width as f64 * 0.5 - 55. * s);
                    }
                    for draw in view.draws.iter().filter(|d| d.node.kind == "text") {
                        let [x, y, w, h] = draw.node.rect;
                        assert!(!draw.node.text.is_empty());
                        assert!(
                            x >= bg[0]
                                && y >= bg[1]
                                && x + w <= bg[0] + bg[2]
                                && y + h <= bg[1] + bg[3]
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn ministry_cards_keep_the_clock_beside_the_duration_above_the_purchase() {
    use warzone_app_client::interface::mid;
    let mut scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    for (locale, expected) in [
        (1, ["2 часа", "18 часов", "24 часа", "48 часов"]),
        (0, ["2 hours", "18 hours", "24 hours", "48 hours"]),
    ] {
        scene.select_language(locale).unwrap();
        let mut state = State::seed(&scene, "ministry-cards".into()).unwrap();
        state
            .systems
            .as_mut()
            .unwrap()
            .set("langID".into(), i64::from(locale));
        for (width, height) in [(844, 390), (1920, 1080), (390, 844)] {
            let camera = Camera {
                x: 0.,
                y: 0.,
                zoom: 1.,
                width,
                height,
            };
            let mut view = View::default();
            mid::build(&mut view, &scene, &state, &camera, 0);
            let nodes = |name: &str| {
                view.draws
                    .iter()
                    .map(|d| &d.node)
                    .filter(|n| n.id == name)
                    .collect::<Vec<_>>()
            };
            let cards = nodes("mid_card");
            let clocks = nodes("mid_clock");
            let labels = nodes("mid_hours");
            assert_eq!(cards.len(), 4);
            assert_eq!(clocks.len(), 4);
            assert_eq!(labels.len(), 4);
            for (i, card) in cards.iter().enumerate() {
                assert_eq!(card.kind, "image");
                let [x, y, w, h] = card.rect;
                let [cx, cy, cw, ch] = clocks[i].rect;
                let [tx, ty, tw, th] = labels[i].rect;
                assert_eq!(labels[i].text, expected[i]);
                assert!(x < cx && cx + cw < tx && tx + tw < x + w);
                assert!((cy + ch / 2. - ty - th / 2.).abs() < 0.01);
                let [bx, by, bw, bh] = view.hits[i + 1].rect;
                assert!(bx > x && bx + bw < x + w && by + bh < y + h);
                assert!(cy + ch < by && ty + th < by);
            }
            for name in ["mid_hint", "mid_warning"] {
                assert_eq!(nodes(name)[0].color, 0x758044);
            }
        }
    }
}
