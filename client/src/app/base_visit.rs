use crate::{Input, render};
use sdl2::{event::Event, keyboard::Keycode, mouse::MouseButton, render::Canvas, video::Window};
use std::collections::{BTreeMap, BTreeSet};
use warzone_app_client::{
    Camera, Scene,
    interface::{
        Action,
        officer::{VisitorProfile, visit_details},
    },
    interface_land, interface_leagues,
    online::BaseVisit,
};

pub struct Visit {
    pub camera: Camera,
    map: Scene,
    input: Input,
    name: String,
    level: u32,
    stats: Vec<Option<warzone_app_client::online::VisitStats>>,
    plots: BTreeSet<[i32; 2]>,
    russian: bool,
    pressed: Option<Action>,
    details: VisitorProfile,
    opened: bool,
    pointer: [f64; 2],
}

impl Visit {
    pub fn new(
        scene: &Scene,
        base: BaseVisit,
        camera: &Camera,
        russian: bool,
    ) -> Result<Self, String> {
        let mut map = base.render_scene(scene)?;
        let mut objects: Vec<_> = std::mem::take(&mut map.entities)
            .into_iter()
            .zip(base.objects.iter().map(|object| object.stats))
            .collect();
        objects.sort_by(|(a, _), (b, _)| {
            warzone_app_client::world::depth_compare(a, b, &map.projection)
        });
        let (entities, stats) = objects.into_iter().unzip();
        map.entities = entities;
        Ok(Self {
            camera: Camera {
                x: map.camera[0],
                y: map.camera[1],
                zoom: warzone_app_client::browser::base_opening_zoom(map.camera[2])
                    * warzone_app_client::browser::zoom_factor(),
                ..camera.clone()
            },
            map,
            input: Input::default(),
            name: base.name,
            level: base.level,
            stats,
            plots: base.plots.into_iter().collect(),
            russian,
            pressed: None,
            details: VisitorProfile::default(),
            opened: false,
            pointer: [0.; 2],
        })
    }

    pub fn with_profile(
        mut self,
        code: &str,
        friends: &warzone_app_client::online::FriendList,
        standings: &[warzone_app_client::online::Standing],
    ) -> Self {
        self.details = VisitorProfile::from_lists(code, friends, standings);
        self
    }

    pub fn cancel_pointer(&mut self) {
        self.input.drag = None;
        self.pressed = None;
    }

    pub fn event(&mut self, scene: &Scene, event: Event) -> bool {
        match &event {
            Event::MouseButtonDown { x, y, .. }
            | Event::MouseButtonUp { x, y, .. }
            | Event::MouseMotion { x, y, .. } => self.pointer = [*x as f64, *y as f64],
            _ => {}
        }
        match event {
            Event::KeyDown {
                keycode: Some(Keycode::Escape),
                ..
            } => {
                if std::mem::take(&mut self.opened) {
                    return false;
                }
                if self.input.selected.take().is_none() {
                    return true;
                }
                return false;
            }
            Event::MouseButtonDown {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } => {
                let overlay = self.overlay(scene);
                self.pressed = overlay.hit(x, y);
                if self.pressed.is_some() || overlay.blocks(x, y) {
                    self.input.drag = None;
                    return false;
                }
            }
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } if self.pressed.is_some() => {
                let pressed = self.pressed.take();
                if pressed == self.overlay(scene).hit(x, y) {
                    match pressed {
                        Some(Action::VisitInfo) => self.opened = !self.opened,
                        Some(Action::Close) => return true,
                        Some(Action::FriendsBot) => {
                            // Only open a draft. The player sends it in Telegram.
                            if let Some(url) = self.details.invite.as_ref()
                                && !warzone_app_client::browser::open_telegram(url)
                            {
                                let _ = sdl2::messagebox::show_simple_message_box(
                                    sdl2::messagebox::MessageBoxFlag::INFORMATION,
                                    msg!(officer.add_via_telegram, if self.russian),
                                    url,
                                    None,
                                );
                            }
                        }
                        _ => {}
                    }
                }
                return false;
            }
            _ => {}
        }
        // Visits have no home-base HUD, so objects near the screen edges are
        // selectable too. Keep the same click-versus-pan gesture threshold.
        let pick = match &event {
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } if self.input.drag.is_some_and(|(_, _, moved)| !moved) => {
                Some([*x as f64, *y as f64])
            }
            _ => None,
        };
        self.input.event(event, &mut self.camera, &self.map);
        if let Some(pointer) = pick {
            self.opened = false;
            self.input.selected = self.map.pick(&self.camera, pointer);
        }
        false
    }

    fn overlay(&self, scene: &Scene) -> warzone_app_client::interface::View {
        let mut view = interface_leagues::visit_overlay(
            scene,
            &self.camera,
            &self.name,
            self.level,
            self.russian,
        );
        visit_details(
            &mut view,
            scene,
            &self.camera,
            &self.details,
            self.opened,
            self.russian,
        );
        view.highlight_pressed(self.pressed, self.pointer);
        view
    }

    pub fn draw(
        &self,
        art: &mut render::Art,
        canvas: &mut Canvas<Window>,
        scene: &Scene,
        seconds: f64,
    ) -> Result<usize, String> {
        let mut markers = warzone_app_client::interface::View {
            visiting_base: true,
            ..Default::default()
        };
        interface_land::plot_boundary(&mut markers, scene, &self.plots, &self.camera);
        let overlay = self.overlay(scene);
        let selected = self.input.selected.and_then(|i| self.map.entities.get(i));
        if let Some(entity) = selected {
            warzone_app_client::interface_unit_health::base_object(
                &mut markers,
                scene,
                &self.camera,
                &entity.uid,
                &entity.archived,
                self.input.selected.and_then(|i| self.stats[i]),
            );
        }
        art.draw(
            canvas,
            super::MapView {
                source: scene,
                world: &self.map,
            },
            &self.camera,
            seconds,
            self.input.selected,
            render::Hud {
                inspected: selected.map(|e| e.uid.as_str()),
                health_numbers: None,
                original: Some(&overlay),
                world_markers: Some(&markers),
                motion: None,
                landing_effects: None,
                dragged_uid: None,
                tactical: false,
                pvp: false,
                navigation: None,
                zones: None,
                preview: None,
                editing: false,
                resources: &BTreeMap::new(),
                energy: String::new(),
                values: None,
                quests: None,
                detail: "",
                action: "",
                message: "",
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use warzone_app_client::online::VisitObject;

    #[test]
    #[cfg(ok_hud_preview)]
    fn rank_and_visit_cards_keep_lifetime_and_weekly_honor_separate() {
        use warzone_app_client::{
            online::{Friend, FriendList, Standing},
            production::State,
        };
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, String::new()).unwrap();
        state.systems.as_mut().unwrap().set("honor".into(), 53420);
        let mut friends = FriendList::default();
        let rows = [Standing {
            rank: 23,
            league: 2,
            name: String::new(),
            level: 14,
            honor: 8453,
            own: false,
            base_code: "abcd".into(),
        }];
        for (width, height) in [(844, 390), (390, 844), (1920, 1080)] {
            let camera = Camera {
                x: 0.,
                y: 0.,
                zoom: 1.,
                width,
                height,
            };
            let mut view = warzone_app_client::interface::View::default();
            warzone_app_client::interface::officer::rank_card(&mut view, &scene, &camera, &state);
            assert!(!view.modal);
            assert_eq!(
                view.draws.iter().filter(|d| d.node.kind == "text").count(),
                2
            );
            assert!(
                view.draws
                    .iter()
                    .any(|d| d.node.id == "officer_rank" && !d.node.text.is_empty())
            );
            let cross = view
                .draws
                .iter()
                .find(|d| d.node.id == "officer_close")
                .unwrap();
            let [x, y, w, h] = cross.node.rect;
            assert_eq!(
                view.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                Some(Action::ShowRank)
            );
            assert!(view.draws.iter().all(|d| matches!(
                d.node.id.as_str(),
                "officer_frame" | "officer_close" | "officer_rank" | "officer_degree"
            )));
            for hit in &view.hits {
                let [x, y, w, h] = hit.rect;
                assert!(x >= 0. && y >= 0. && x + w <= width as f64 && y + h <= height as f64);
            }
            friends.players.clear();
            for friend in [false, true] {
                if friend {
                    friends.players.push(Friend {
                        base_code: "abcd".into(),
                        name: "Friend".into(),
                        level: 14,
                        honor: 53420,
                        can_visit: true,
                    });
                }
                let details = VisitorProfile::from_lists("abcd", &friends, &rows);
                let mut v =
                    interface_leagues::visit_overlay(&scene, &camera, "Commander", 14, true);
                visit_details(&mut v, &scene, &camera, &details, true, true);
                let has = |id: &str| v.draws.iter().any(|d| d.node.id == id);
                assert!(has("weekly_honor") && has("league_name") && has("visit_info_button"));
                assert_eq!(has("total_honor"), friend);
                assert_eq!(has("officer_rank"), friend);
                assert_eq!(has("visit_request"), !friend);
                if !friend {
                    let bot = warzone_app_client::telegram_links::BOT_URL;
                    assert_eq!(
                        details.invite,
                        Some(format!("{bot}?text=%2Frequest%20abcd"))
                    );
                }
                for hit in &v.hits {
                    let [x, y, w, h] = hit.rect;
                    assert!(
                        x >= 0. && y >= 0. && x + w <= width as f64 && y + h <= height as f64,
                        "{:?} {:?} {width} {height}",
                        hit.action,
                        hit.rect
                    );
                    assert_eq!(
                        v.hit((x + w / 2.) as i32, (y + h / 2.) as i32),
                        Some(hit.action)
                    );
                }
            }
        }
    }

    #[test]
    fn visits_select_fallen_and_regular_objects_including_the_bottom_of_the_map() {
        let scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width: 1100,
            height: 800,
        };
        for (kind, fallen) in [
            ("buildings", false),
            ("units", false),
            ("obstacles", false),
            ("units", true),
        ] {
            let source = scene
                .entities
                .iter()
                .find(|e| {
                    e.kind == kind && (40. ..60.).contains(&e.x) && (40. ..60.).contains(&e.y)
                })
                .unwrap();
            let base = BaseVisit {
                name: "Test player".into(),
                level: 7,
                plots: vec![],
                objects: vec![VisitObject {
                    fallen,
                    type_id: source.type_id,
                    x: source.x,
                    y: source.y,
                    direction: source.direction,
                    stage: 3,
                    working: None,
                    stats: scene
                        .combat
                        .as_ref()
                        .and_then(|c| c.defs.get(&source.type_id))
                        .map(|d| warzone_app_client::online::VisitStats {
                            health: d.health,
                            attack: d.attack,
                            distance: d.distance,
                            speed: d.speed,
                        }),
                    model: None,
                }],
            };
            let mut visit = Visit::new(&scene, base, &camera, true).unwrap();
            let at = scene.projection.project(source.x, source.y);
            visit.camera.x = at[0];
            visit.camera.y = at[1] - 310. / visit.camera.zoom;
            let point = if fallen {
                let [x, y, w, h] = visit.map.entities[0].tracks[0].frames[0][0].rect;
                [at[0] + x + w / 2., at[1] + y + h / 2.]
            } else {
                at
            };
            let point = visit.camera.screen(point).map(|v| v.round() as i32);
            assert!(point[1] > 680);
            for event in [
                Event::MouseButtonDown {
                    timestamp: 0,
                    window_id: 1,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x: point[0],
                    y: point[1],
                },
                Event::MouseButtonUp {
                    timestamp: 0,
                    window_id: 1,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x: point[0],
                    y: point[1],
                },
            ] {
                assert!(!visit.event(&scene, event));
            }
            let motion = Event::MouseMotion {
                timestamp: 0,
                window_id: 1,
                which: 0,
                mousestate: sdl2::mouse::MouseState::from_sdl_state(0),
                x: 300,
                y: 350,
                xrel: 300 - point[0],
                yrel: 350 - point[1],
            };
            assert!(!visit.event(&scene, motion));
            assert_eq!(visit.input.selected, Some(0), "{kind}");
            let mut markers = warzone_app_client::interface::View::default();
            let entity = &visit.map.entities[0];
            warzone_app_client::interface_unit_health::base_object(
                &mut markers,
                &scene,
                &visit.camera,
                &entity.uid,
                &entity.archived,
                visit.stats[0],
            );
            assert!(markers.base_selection.is_some());
            if kind != "obstacles" && !fallen {
                assert!(
                    markers
                        .draws
                        .iter()
                        .any(|d| d.node.id == "caption_txt" && !d.node.text.is_empty())
                );
                assert!(markers.draws.iter().any(|d| d.node.id == "health_txt"));
            } else {
                assert!(markers.draws.is_empty());
            }
            assert!(markers.hits.is_empty());
            let overlay = visit.overlay(&scene);
            assert!(
                overlay
                    .draws
                    .iter()
                    .any(|d| d.node.id == "user_name" && d.node.text == "Test player")
            );
            assert!(
                overlay
                    .draws
                    .iter()
                    .any(|d| d.node.id == "level_txt" && d.node.text == "7")
            );
            assert!(
                !overlay
                    .draws
                    .iter()
                    .any(|d| d.node.id.starts_with("visit_title")
                        || d.node.id.starts_with("visit_object"))
            );
        }
    }
}
