//! Return controls and busy markers for squads deployed in a suspended battle.
use crate::{
    Camera, Scene,
    interface::{Action, Draw, Hit, View},
    production::{State, number},
    world_markers::CLOCK_TEXTURE,
};
pub const PVP_DURATION: i64 = 2700;
pub fn remaining(state: &State, now: i64) -> Option<i64> {
    let started = state.pvp_battle_started_at()?;
    Some((PVP_DURATION - now.saturating_sub(started).max(0)).clamp(0, PVP_DURATION))
}
pub fn update_countdown(view: &mut View, state: &State, now: i64) {
    let Some(seconds) = remaining(state, now) else {
        return;
    };
    for draw in &mut view.draws {
        if draw.node.id == "resume_mission_countdown" {
            draw.node.text = format!("{}:{:02}", seconds / 60, seconds % 60);
        }
    }
}
pub fn button(v: &mut View, scene: &Scene, state: &State, camera: &Camera) -> Option<()> {
    let session = state.mission.as_ref().filter(|_| state.mission_paused())?;
    let pvp = session.battle.pvp.is_some();
    let ui = scene.interface.as_ref()?;
    let symbol = ui.symbols.get(if pvp {
        "resume_pvp_marker"
    } else {
        "resume_pve_marker"
    })?;
    let scale = crate::hud::scale(camera);
    let timer_scale = crate::browser::map_timer_scale();
    // Both flags share a pivot but the PvE pole reaches higher. Move the
    // entire widget, including timer and hits, only where the HUD overlaps.
    let x = camera.width as f64 / scale - 81.;
    let [dx, dy, width, _] = symbol.nodes.iter().find(|n| n.kind == "image")?.rect;
    let bottom = crate::hud::panel(camera).map_or(32. * scale, |panel| {
        panel.marker_clearance((x + dx) * scale, (x + dx + width) * scale)
    });
    let origin = [x, (bottom / scale + 2. - dy).max(76.)];
    let at = v.draws.len();
    v.add(
        symbol,
        origin,
        scale,
        |n| n.id != "txtProgress" || pvp,
        |_| None,
        None,
    );
    for draw in &mut v.draws[at..] {
        if draw.node.kind == "image" {
            draw.node.id = "resume_mission_button".into();
        }
        if draw.node.id == "txtProgress" {
            draw.node.id = "resume_mission_countdown".into();
            draw.node.rect = [
                (origin[0] - 5.5) * scale,
                (origin[1] + 22.5) * scale,
                35. * scale * timer_scale,
                15.5 * scale * timer_scale,
            ];
            draw.node.font_size *= timer_scale;
            draw.node.align = "left".into();
        }
    }
    v.button(symbol, "button", origin, scale, Action::ResumeMission);
    if pvp {
        let mut node = v.draws[at].node.clone();
        scene.textures.get(CLOCK_TEXTURE)?;
        node.texture = CLOCK_TEXTURE.into();
        node.source = None;
        node.id = "resume_mission_clock".into();
        node.parents.clear();
        node.rect = [
            (origin[0] - 5.5 - 15. * timer_scale) * scale,
            (origin[1] + 24.) * scale,
            12. * scale * timer_scale,
            12. * scale * timer_scale,
        ];
        v.draws.push(Draw {
            node,
            clip: None,
            progress: 1.,
            opacity: 255,
            grayscale: false,
        });
        v.hits.push(Hit {
            action: Action::ResumeMission,
            rect: [
                (origin[0] - 5.5 - 28.5 * timer_scale) * scale,
                (origin[1] + 22.) * scale,
                69. * scale * timer_scale,
                18. * scale * timer_scale,
            ],
        });
        update_countdown(v, state, state.last_action_time);
    }
    Some(())
}
pub fn units(v: &mut View, scene: &Scene, state: &State, camera: &Camera, seconds: f64) {
    if !state.mission_paused() || state.unit_timers_hidden() {
        return;
    }
    let fallback = scene
        .interface
        .as_ref()
        .and_then(|c| c.symbols.get("world_in_battle"));
    let scale = crate::hud::scale(camera) * (camera.zoom / scene.camera[2]).min(1.);
    for (uid, e) in &state.entities {
        if e["isDeleted"] == true || !state.unit_in_mission(uid) {
            continue;
        }
        let anchor = camera.screen(
            scene
                .projection
                .project((number(e, "x") - 16) as f64, (number(e, "y") - 16) as f64),
        );
        if crate::world_markers::unit_hint(
            v,
            scene,
            camera,
            uid,
            anchor,
            seconds,
            "busy",
            Action::ResumeMission,
        )
        .is_some()
        {
            continue;
        }
        let Some(symbol) = fallback else { continue };
        let bob = (crate::animation::idle_time(uid, seconds) * 3.).sin() * 2.;
        let origin = [anchor[0] / scale, anchor[1] / scale + bob];
        let at = v.draws.len();
        v.add(symbol, origin, scale, |_| true, |_| None, None);
        for draw in &mut v.draws[at..] {
            draw.node.id = format!("world:{uid}:in_battle");
        }
        v.hits.push(Hit {
            action: Action::ResumeMission,
            rect: [
                (origin[0] - 13.65) * scale,
                (origin[1] - 36.65) * scale,
                28. * scale,
                33.65 * scale,
            ],
        });
    }
}
