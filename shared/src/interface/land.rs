//! Source world expansion markers and BuyEarth/NoResources popups.
use crate::{
    Camera, Scene,
    interface::{Action, Hit, View},
    production::State,
    world::{PLOT_SIDE, expansion_position, plot_center, plot_origin},
};
fn text(scene: &Scene, key: &str, fallback: &str) -> String {
    super::lang(scene, key, fallback).to_owned()
}
pub fn markers(view: &mut View, scene: &Scene, state: &State, camera: &Camera) {
    let Some(symbol) = scene
        .interface
        .as_ref()
        .and_then(|c| c.symbols.get("land_marker"))
    else {
        return;
    };
    if state.mission.is_some() && !state.mission_paused() {
        return;
    }
    let z = camera.zoom;
    for id in state.available_expansions(scene) {
        let Ok(plot) = expansion_position(id as i32) else {
            continue;
        };
        let [x, y] = plot_center(plot).map(f64::from);
        let a = camera.screen(scene.projection.project(x, y));
        let origin = [a[0] / z, a[1] / z];
        view.add(
            symbol,
            origin,
            z,
            |_| true,
            |n| {
                (n.id == "expand_txt")
                    .then(|| text(scene, "#EXPAND", msg!(land.expand, ru)).to_uppercase())
            },
            None,
        );
        view.hits.push(Hit {
            action: Action::LandOpen(id),
            rect: [a[0] - 67.5 * z, a[1] - 34.5 * z, 132.3 * z, 47. * z],
        });
    }
}
pub fn build(
    view: &mut View,
    scene: &Scene,
    state: &State,
    camera: &Camera,
    id: u32,
    shortfall: bool,
) {
    let Some(c) = scene.interface.as_ref() else {
        return;
    };
    let Some(symbol) = c
        .symbols
        .get(if shortfall { "land_shortfall" } else { "land" })
    else {
        return;
    };
    let Ok(q) = state.expansion_quote(scene, id) else {
        return;
    };
    let s = crate::hud::scale(camera);
    let origin = [
        (camera.width as f64 / s - symbol.size[0]) * 0.5,
        (camera.height as f64 / s - symbol.size[1]) * 0.5,
    ];
    view.hits.clear();
    view.blocks.clear();
    view.modal = true;
    if let Some(n) = symbol.nodes.first() {
        view.popup_shade(n, camera);
    }
    view.add(
        symbol,
        origin,
        s,
        |_| true,
        |n| match n.id.as_str() {
            "header_txt" => Some(text(scene, "#expansion", msg!(land.expand_base, ru))),
            "buy_for_txt" | "buy_for2_txt" | "ok_txt" => {
                Some(text(scene, "#BUY_FOR", msg!(ui.buy_for, ru)))
            }
            "money_txt" => Some(q.cash.to_string()),
            "pricemoney_txt" => Some(q.coins.to_string()),
            "caption_txt" => Some(text(
                scene,
                "#buy_need_resources",
                msg!(land.resources_needed_to_continue, ru),
            )),
            "count_txt" => Some(q.missing.to_string()),
            "buyprice_txt" => Some(q.topup.to_string()),
            _ => None,
        },
        None,
    );
    view.button(symbol, "close_btn", origin, s, Action::Close);
    if shortfall {
        view.button(symbol, "ok_btn", origin, s, Action::LandTopup);
    } else {
        view.button(symbol, "buy_btn", origin, s, Action::LandCoins);
        view.button(symbol, "buyreal_btn", origin, s, Action::LandCash);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BorderPart {
    /// Zero-based index of a frame of territoryExpansionBorders.
    pub index: usize,
    pub rect: [f64; 4],
}

pub fn boundary(view: &mut View, scene: &Scene, state: &State, camera: &Camera) {
    let Some(map) = state
        .systems
        .as_ref()
        .and_then(|s| s.preferences.get("expansionsMap"))
        .and_then(|v| v.as_object())
    else {
        return;
    };
    let owned: std::collections::BTreeSet<_> = map
        .keys()
        .filter_map(|k| k.parse::<i32>().ok())
        .filter_map(|id| crate::world::expansion_position(id).ok())
        .collect();
    plot_boundary(view, scene, &owned, camera);
}

pub fn plot_boundary(
    view: &mut View,
    scene: &Scene,
    owned: &std::collections::BTreeSet<[i32; 2]>,
    camera: &Camera,
) {
    if scene
        .interface
        .as_ref()
        .is_some_and(|ui| ui.expansion_borders.is_some())
    {
        view.world_border_parts = border_parts(&scene.projection, owned, camera);
        return;
    }
    // Draw.drawEarthExpansionAreas0xea179: only outside edges of owned 6x6 plots.
    let edges = &mut view.world_boundary;
    for &[x, y] in owned {
        let [left, top] = plot_origin([x, y]);
        let [right, bottom] = [left + PLOT_SIDE, top + PLOT_SIDE];
        for (neighbor, a, b) in [
            ([x - 1, y], [left, top], [left, bottom]),
            ([x + 1, y], [right, top], [right, bottom]),
            ([x, y - 1], [left, top], [right, top]),
            ([x, y + 1], [left, bottom], [right, bottom]),
        ] {
            if !owned.contains(&neighbor) {
                edges.push([
                    camera.screen(scene.projection.project(a[0] as f64, a[1] as f64)),
                    camera.screen(scene.projection.project(b[0] as f64, b[1] as f64)),
                ]);
            }
        }
    }
}

// ExpansionView.updateExpansionView places each frame at the vertex between
// plots. A frame draws two half-edges with the shade on the unopened side.
fn border_parts(
    projection: &crate::Projection,
    owned: &std::collections::BTreeSet<[i32; 2]>,
    camera: &Camera,
) -> Vec<BorderPart> {
    // The source diamond uses 64×32 half-tiles, the IPA projection 62×32.
    let w = 507. * camera.zoom * projection.half_width / 64.;
    let h = 254. * camera.zoom * projection.half_height / 32.;
    let mut parts = Vec::new();
    let mut add = |frame: usize, x: i32, y: i32| {
        let [vx, vy] = plot_origin([x, y]).map(f64::from);
        let [cx, cy] = camera.screen(projection.project(vx, vy));
        let (left, top) = (cx - w * 0.5, cy - h * 0.5);
        if left < f64::from(camera.width)
            && top < f64::from(camera.height)
            && left + w > 0.
            && top + h > 0.
        {
            parts.push(BorderPart {
                index: frame - 1,
                rect: [left, top, w, h],
            });
        }
    };
    for &[x, y] in owned {
        let west = owned.contains(&[x - 1, y]);
        let east = owned.contains(&[x + 1, y]);
        let north = owned.contains(&[x, y - 1]);
        let south = owned.contains(&[x, y + 1]);
        let ne = owned.contains(&[x + 1, y - 1]);
        let se = owned.contains(&[x + 1, y + 1]);
        let sw = owned.contains(&[x - 1, y + 1]);
        // Outer corners. Plots touching only diagonally keep two separate
        // corners instead of painting a second layer over the same edges.
        if !west && !south {
            add(10, x, y + 1);
        }
        if !east && !north {
            add(12, x + 1, y);
        }
        if !west && !north {
            add(11, x, y);
        }
        if !east && !south {
            add(9, x + 1, y + 1);
        }
        // Inner corners: three of the four plots are open.
        if east != south && se {
            add(if east { 8 } else { 6 }, x + 1, y + 1);
        }
        if east != north && ne {
            add(if east { 5 } else { 7 }, x + 1, y);
        }
        // Straight edges span two adjacent plots.
        if east && !north && !ne {
            add(1, x + 1, y);
        }
        if east && !south && !se {
            add(3, x + 1, y + 1);
        }
        if south && !west && !sw {
            add(4, x, y + 1);
        }
        if south && !east && !se {
            add(2, x + 1, y + 1);
        }
    }
    parts
}

#[test]
fn expansion_borders_cover_every_plot_junction() {
    // At lattice vertex (1,1), clockwise from the screen's top plot.
    let plots = [[0, 0], [1, 0], [1, 1], [0, 1]];
    let expected: [&[usize]; 16] = [
        &[],
        &[9],
        &[10],
        &[3],
        &[11],
        &[9, 11],
        &[4],
        &[8],
        &[12],
        &[2],
        &[10, 12],
        &[7],
        &[1],
        &[6],
        &[5],
        &[],
    ];
    let projection = crate::Projection {
        half_width: 62.,
        half_height: 32.,
        offset_x: 66.,
        offset_y: 46.,
    };
    let [x, y] = projection.project(6., 6.);
    for zoom in [0.65, 1., 1.6] {
        let camera = Camera {
            x,
            y,
            zoom,
            width: 960,
            height: 640,
        };
        for (mask, frames) in expected.iter().enumerate() {
            let owned = plots
                .into_iter()
                .enumerate()
                .filter_map(|(i, plot)| (mask & (1 << i) != 0).then_some(plot))
                .collect();
            let mut found = Vec::new();
            for part in border_parts(&projection, &owned, &camera) {
                let [left, top, w, h] = part.rect;
                if (left + 0.5 * w - 480.).abs() < 0.01 && (top + 0.5 * h - 320.).abs() < 0.01 {
                    assert!((w * 384. / 507. - 6. * 62. * zoom).abs() < 0.01);
                    assert!((h * 192. / 254. - 6. * 32. * zoom).abs() < 0.01);
                    found.push(part.index + 1);
                }
            }
            found.sort_unstable();
            assert_eq!(found.as_slice(), *frames, "mask {mask:04b} zoom {zoom}");
        }
    }
}
