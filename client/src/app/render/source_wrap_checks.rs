use super::*;

#[test]
fn turret_silhouettes_only_mark_active_pvp_defenders() {
    let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    let mut e = scene.entities[0].clone();
    for id in [1021, 1022, 1036] {
        e.type_id = id;
        e.kind = "buildings".into();
        e.archived = serde_json::json!({"state":3});
        assert_eq!(silhouette_color(&e, false, true), None);
        assert_eq!(silhouette_color(&e, false, false), None);
        for tracks in scene.world.as_ref().unwrap().catalog[&id].variants.values() {
            let (sand, body) = turret_layers(&e, tracks).unwrap();
            assert!(body.iter().all(|track| track.texture != sand.texture));
        }
        e.kind = "building".into();
        e.archived["enemy"] = false.into();
        assert_eq!(
            silhouette_color(&e, true, true),
            Some(Color::RGB(255, 45, 33))
        );
        assert_eq!(silhouette_color(&e, true, false), None);
        for stage in 0..3 {
            e.archived["state"] = stage.into();
            assert_eq!(silhouette_color(&e, true, true), None);
        }
    }
    e.kind = "unit".into();
    e.archived["enemy"] = true.into();
    assert_eq!(
        silhouette_color(&e, true, false),
        Some(Color::RGB(255, 45, 33))
    );
}

#[test]
fn turret_ground_stays_below_the_cursor_during_recoil_and_rotation() {
    let pack = Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let scene = Scene::load(&pack).unwrap();
    if warzone_app_client::battle_selection::active_rings(&scene).is_none() {
        return;
    }
    let combat = scene.combat.as_ref().unwrap();
    let mut tower = scene.entities[0].clone();
    tower.kind = "building".into();
    for (id, model) in [(1021, 1021), (1036, 1021), (1022, 1022)] {
        tower.type_id = id;
        for side in ["", "black/"] {
            for facing in ["nw", "ne", "sw", "se"] {
                let tracks = &combat.sprites[&format!("{model}/{side}{facing}/done")];
                let (sand, body) = turret_layers(&tower, tracks).unwrap();
                assert_eq!(sand.frames.len(), 1);
                assert_eq!(body.len(), tracks.len() - 1);
                assert!(turret_layers(&tower, &tracks[..1]).is_none());
                if id == 1022 {
                    let recoil =
                        &combat.animations[&format!("building/1022/{side}{facing}/attack")];
                    let (ground, moving) = turret_layers(&tower, recoil).unwrap();
                    assert_eq!(ground.texture, sand.texture);
                    assert!(moving.iter().any(|t| t.frames.len() > 1));
                }
            }
        }
    }
    tower.type_id = 1051;
    assert!(turret_layers(&tower, &combat.sprites["1021/sw/done"]).is_none());
}

#[test]
fn purchase_receipts_centre_visible_ink_and_crop_in_every_locale() {
    use warzone_app_client::{
        interface::View,
        interface_shop::{Receipt, receipt_frames},
        production::State,
    };
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let mut scene = Scene::load(&pack).unwrap();
    let fonts = [
        (IMPACT, "impact"),
        (TITLE, "title"),
        (BUTTON, "button"),
        (CJK_FALLBACK, "cjk_fallback"),
    ]
    .map(|(key, role)| {
        // Match Renderer::load when an older pack has no CJK face.
        let faces = &scene.presentation.as_ref().unwrap().fonts;
        let path = match faces.get(role) {
            Some(face) => &face.path,
            None if key == CJK_FALLBACK => &scene.font,
            None => panic!("missing font {role}"),
        };
        (
            key,
            Font::try_from_vec(std::fs::read(pack.join(path)).unwrap()).unwrap(),
        )
    });
    let fonts = BTreeMap::from(fonts);
    let mut crops = BTreeMap::new();
    for item in scene
        .shop
        .as_ref()
        .unwrap()
        .items
        .values()
        .filter(|item| item.kind == "special_items")
    {
        let decoder = png::Decoder::new(BufReader::new(
            File::open(pack.join(&item.thumbnail)).unwrap(),
        ));
        let mut reader = decoder.read_info().unwrap();
        let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgba).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        crops.insert(item.id, portrait_bounds(&rgba, info.width, info.height));
    }
    assert!(crops.len() >= 10 && crops.contains_key(&4000));
    for locale in [1, 0, 2] {
        scene.select_language(locale).unwrap();
        let mut state = State::seed(&scene, "purchase-layout".into()).unwrap();
        state
            .systems
            .as_mut()
            .unwrap()
            .set("langID".into(), i64::from(locale));
        for (&id, &crop) in &crops {
            let receipt = Receipt::new(&scene, id, 0.).unwrap();
            for (width, height) in [(390, 844), (960, 640), (1920, 1080)] {
                let camera = Camera {
                    x: 0.,
                    y: 0.,
                    zoom: 1.,
                    width,
                    height,
                };
                let mut view = View::default();
                receipt.draw(&mut view, &scene, &state, &camera, 1.);
                let j = view
                    .draws
                    .iter()
                    .position(|d| d.node.id == "purchase_icon")
                    .unwrap();
                assert!(
                    view.draws[j]
                        .node
                        .parents
                        .iter()
                        .any(|p| p == "production_icon")
                );
                let mut frames = BTreeMap::new();
                receipt_frames(&view, &mut frames, Some((j, crop)), |n| {
                    &fonts[&source_face(n)]
                });
                let [ix, iy, iw, ih] = frames[&j];
                assert_eq!(frames.len(), 4);
                let mut previous_bottom = 0.;
                for (i, d) in view
                    .draws
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| d.node.kind == "text")
                {
                    let n = &d.node;
                    let font = &fonts[&source_face(n)];
                    let size = n.font_size as f32;
                    let [x, y, w, h] = frames[&i];
                    let measure = |s: &str| source_advance(font, s, size, n.letter_spacing);
                    let lines = wrap_source_text(&n.text, true, w + 0.25, measure);
                    assert_eq!(
                        lines.as_slice(),
                        std::slice::from_ref(&n.text),
                        "{id} {locale}"
                    );
                    // Reconstruct the one-pixel MTLabel inset and integer raster origin.
                    let scale = source_text_scale(font, size);
                    let origin = point(
                        (x + (w - measure(&n.text)) * 0.5 + 0.5).round() as f32,
                        (y + 1.).round() as f32 + font.v_metrics(scale).ascent,
                    );
                    let boxes: Vec<_> = font
                        .layout(&n.text, scale, origin)
                        .filter_map(|g| g.pixel_bounding_box())
                        .collect();
                    let left = f64::from(boxes.iter().map(|b| b.min.x).min().unwrap());
                    let right = f64::from(boxes.iter().map(|b| b.max.x).max().unwrap());
                    let top = f64::from(boxes.iter().map(|b| b.min.y).min().unwrap());
                    let bottom = f64::from(boxes.iter().map(|b| b.max.y).max().unwrap());
                    assert!(left >= 0. && right <= f64::from(width) && bottom <= y + h + 1.);
                    assert!(top > previous_bottom, "{id} {locale}");
                    previous_bottom = bottom;
                    if n.id == "purchase_amount" {
                        assert!(left > ix + iw && ix >= 0.);
                        assert!(((ix + right - f64::from(width)) * 0.5).abs() <= 1.);
                        assert!(((top + bottom - 2. * iy - ih) * 0.5).abs() <= 1.);
                    }
                }
            }
        }
    }
}

#[test]
fn health_tooltip_reveals_once_per_selection_even_in_paused_replays() {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut reveal = TooltipReveal::default();
    let mut at = |t, uid| reveal.update(uid, start + Duration::from_millis(t));
    assert_eq!(at(0, None), 255);
    assert_eq!(at(10, Some("squad")), 0);
    assert_eq!(at(110, Some("squad")), 191);
    assert_eq!(at(210, Some("squad")), 255);
    assert_eq!(at(840, Some("squad")), 255);
    assert_eq!(at(840, Some("building")), 0);
    assert_eq!(at(950, None), 255);
    assert_eq!(at(960, Some("building")), 0);
}

#[test]
fn deployment_hover_brightens_color_without_changing_alpha() {
    let mut pixels = [0, 100, 240, 32, 255, 255, 255, 0];
    deployment_hover_pixels(&mut pixels);
    assert_eq!(pixels, [4, 116, 255, 32, 255, 255, 255, 0]);
}

#[test]
fn shop_border_strips_leave_every_visible_pixel_once() {
    assert_eq!(
        exposed_border_strips(FRect::new(56., 19.2, 912., 601.6), 1024, 640),
        [
            Some(Rect::new(0, 0, 56, 640)),
            Some(Rect::new(968, 0, 56, 640)),
            Some(Rect::new(56, 0, 912, 20)),
            Some(Rect::new(56, 620, 912, 20)),
        ]
    );
    for area in [
        FRect::new(1.2, 2.5, 6.4, 5.),
        FRect::new(-1., 2.5, 6.4, 10.),
        FRect::new(15., 2., 4., 7.),
        FRect::new(-5., -4., 20., 16.),
    ] {
        let strips = exposed_border_strips(area, 10, 8);
        for y in 0..8 {
            for x in 0..10 {
                let pixel = FRect::new(x as f32, y as f32, 1., 1.);
                let count = strips
                    .iter()
                    .flatten()
                    .filter(|r| r.contains_point((x, y)))
                    .count();
                assert_eq!(count, usize::from(!area.contains_rect(pixel)));
            }
        }
    }
}

#[test]
fn only_opaque_dialog_interiors_hide_base_sprites() {
    let mut rgba = vec![255; 960 * 640 * 4];
    rgba[3] = 0;
    assert!(opaque_panel(&rgba, 960, 640));
    rgba[4 * (320 * 960 + 480) + 3] = 254;
    assert!(!opaque_panel(&rgba, 960, 640));
    let scene = Scene::load(&Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    let shop = &scene.interface.as_ref().unwrap().symbols["shop"];
    let mut view = warzone_app_client::interface::View::default();
    view.add(shop, [20., 0.], 2., |_| true, |_| None, None);
    let opaque = HashSet::from([view.draws[0].node.texture.clone()]);
    assert!(covered_world(&view, &opaque).is_none());
    view.modal = true;
    let area = covered_world(&view, &opaque).unwrap();
    assert!(area.contains_rect(FRect::new(300., 300., 120., 160.)));
    assert!(!area.contains_rect(FRect::new(21., 300., 120., 160.)));
    view.draws[0].opacity = 200;
    assert!(covered_world(&view, &opaque).is_none());
    view.draws[0].opacity = 255;
    view.draws[0].clip = Some([0., 0., 10., 10.]);
    assert!(covered_world(&view, &opaque).is_none());
}

#[test]
fn academy_tank_discount_fits_tree_and_detail_without_clipping_minutes() {
    use warzone_app_client::{interface::View, interface_upgrades, production::State};
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let mut scene = Scene::load(&pack).unwrap();
    scene.select_language(1).unwrap();
    let state = State::seed(&scene, "academy-discount".into()).unwrap();
    let load = |name: &str| Font::try_from_vec(std::fs::read(pack.join(name)).unwrap()).unwrap();
    let arial = load(&scene.hud.as_ref().unwrap().bold_font);
    let franklin = load(&scene.presentation.as_ref().unwrap().fonts["button"].path);
    for (width, height) in [(960, 640), (1920, 1080)] {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width,
            height,
        };
        let mut view = View::default();
        assert!(interface_upgrades::build(
            &mut view,
            &scene,
            &state,
            &camera,
            Some(2011),
            Some(interface_upgrades::Detail {
                id: 11138,
                info: false
            }),
            0.,
        ));
        for (id, font) in [
            ("upgrade_modifires_txt", &arial),
            ("upgradeslist_txt", &franklin),
        ] {
            let node = view
                .draws
                .iter()
                .map(|d| &d.node)
                .find(|n| n.id == id && n.text.contains("20%"))
                .unwrap();
            let fitted = fitting_hud_label(node, font);
            let label = fitted.as_ref().unwrap_or(node);
            let lines = wrap_source_text(&label.text, true, label.rect[2] + 0.25, |line| {
                source_advance(font, line, label.font_size as f32, label.letter_spacing)
            });
            assert!(lines.last().unwrap().ends_with("−30\u{a0}минут"));
            assert!(lines.len() as f64 * label.line_height + 1. <= label.rect[3]);
        }
    }
}

#[test]
fn pvp_profile_season_countdown_fits_the_original_font_at_both_widths() {
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let mut scene = Scene::load(&pack).unwrap();
    let font_path = &scene.hud.as_ref().unwrap().bold_font;
    let font = Font::try_from_vec(std::fs::read(pack.join(font_path)).unwrap()).unwrap();
    let mut state =
        warzone_app_client::production::State::seed(&scene, "countdown".into()).unwrap();
    let deadline = 1_800_000_000;
    state
        .systems
        .as_mut()
        .unwrap()
        .set("pvpSeasonEnd".into(), deadline);
    let durations = [
        (604_799, "23:59:59"),
        (3_645, "01:00:45"),
        (59, "00:59"),
        (1, "00:01"),
    ];

    for (locale, finished) in [
        (1, "Ожидание результатов сезона"),
        (0, "Awaiting season results"),
    ] {
        scene.select_language(locale).unwrap();
        state
            .systems
            .as_mut()
            .unwrap()
            .set("langID".into(), i64::from(locale));
        let template = scene.interface.as_ref().unwrap().symbols["pvp_profile"]
            .nodes
            .iter()
            .find(|node| node.id == "time_to_end")
            .unwrap();
        for (width, height) in [(640, 480), (1920, 1080)] {
            let camera = Camera {
                x: 0.,
                y: 0.,
                zoom: 1.,
                width,
                height,
            };
            let mut previous_rect = None;
            for (seconds, expected) in durations.into_iter().chain([(0, finished)]) {
                let mut view = warzone_app_client::interface::View::default();
                warzone_app_client::interface_pvp::profile(
                    &mut view,
                    &scene,
                    &state,
                    &camera,
                    deadline - seconds,
                )
                .unwrap();
                let node = &view
                    .draws
                    .iter()
                    .find(|draw| draw.node.id == "time_to_end")
                    .unwrap()
                    .node;
                assert!(node.text.ends_with(expected), "{}", node.text);
                assert_eq!(source_face(node), ARIAL_BOLD);
                assert_eq!(node.align, "right");
                assert_eq!(
                    node.font_size,
                    template.font_size * warzone_app_client::hud::scale(&camera)
                );
                assert!(
                    source_advance(
                        &font,
                        &node.text,
                        node.font_size as f32,
                        node.letter_spacing
                    ) <= node.rect[2],
                    "The label wraps at {width}×{height}: {}",
                    node.text
                );
                assert_eq!(*previous_rect.get_or_insert(node.rect), node.rect);
            }
        }
    }
}

#[test]
fn four_digit_iron_fits_factory_plate_at_phone_and_qhd_sizes() {
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let scene = Scene::load(&pack).unwrap();
    let font = Font::try_from_vec(
        std::fs::read(pack.join(&scene.hud.as_ref().unwrap().bold_font)).unwrap(),
    )
    .unwrap();
    let mut state =
        warzone_app_client::production::State::seed(&scene, "shop-iron".into()).unwrap();
    state.resources.insert("iron".into(), 1310);
    state
        .entities
        .insert("factory".into(), serde_json::json!({"type":1006,"state":3}));
    for (width, height) in [(844, 390), (2560, 1440)] {
        let camera = Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
            width,
            height,
        };
        let mut view = warzone_app_client::interface::View::default();
        assert!(warzone_app_client::interface_windows::workshop(
            &mut view, &scene, &state, &camera, "factory", 0., 0
        ));
        let i = view
            .draws
            .iter()
            .position(|d| d.node.id == "hud_iron_txt")
            .unwrap();
        let field = &view.draws[i].node;
        let plate = &view.draws[i - 1].node;
        assert_eq!(field.text, "1310");
        let right = field.rect[0] + field.rect[2];
        let measured = source_advance(&font, "9999", field.font_size as f32, field.letter_spacing);
        assert!(right <= plate.rect[0] + plate.rect[2] && right <= width as f64);
        let icon = &view.draws[i + 1].node;
        assert!(right - measured > icon.rect[0] + icon.rect[2]);
    }
}

#[test]
fn energy_purchase_price_has_an_inset_at_phone_and_desktop_scales() {
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let scene = Scene::load(&pack).unwrap();
    let font = Font::try_from_vec(
        std::fs::read(pack.join(&scene.presentation.as_ref().unwrap().fonts["button"].path))
            .unwrap(),
    )
    .unwrap();
    for scale in [1., 2., 2.5, 3.] {
        for label in ["Купить за", "Refill for"] {
            let left = source_advance(&font, label, (19. * scale) as f32, 0.);
            let right = source_advance(&font, "30", (19. * scale) as f32, 0.);
            let bg = [39. * scale, 111.5 * scale, 130. * scale, 33. * scale];
            let [lx, _, ix, iw, rx, rw] = energy_group_frames(bg, left, 29. * scale, right);
            assert!(lx >= bg[0] + 3.5 * scale);
            assert!(ix >= lx + left && rx >= ix + iw);
            assert!(
                rx + rw <= bg[0] + bg[2] - 3.5 * scale,
                "Price touches the edge for {label}"
            );
        }
    }
}
#[test]
fn hud_resource_values_fit_fields_without_overlapping_icons() {
    let pack = std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack");
    let scene = Scene::load(&pack).unwrap();
    let hud = scene.hud.as_ref().unwrap();
    let font = Font::try_from_vec(std::fs::read(pack.join(&hud.bold_font)).unwrap()).unwrap();
    let backgrounds = hud
        .nodes
        .iter()
        .filter(|n| n.kind == "image" && n.rect[1] == 8.5 && n.rect[0] >= 350.)
        .collect::<Vec<_>>();
    assert_eq!(backgrounds.len(), 3);
    let template = &scene.interface.as_ref().unwrap().symbols["main"].nodes[0];
    for (binding, icon_x, contour_right, ink_right) in [
        ("fuel", 358.825, 376.825, 376.825),
        ("iron", 415.6, 447.6, 447.6),
        ("army", 478., 505., 505.),
    ] {
        let field = hud.nodes.iter().find(|n| n.binding == binding).unwrap();
        let plate = backgrounds
            .iter()
            .find(|n| n.rect[0] > icon_x && n.rect[0] < contour_right)
            .unwrap();

        assert!(plate.rect[0] < contour_right); // expected hidden underlap
        if binding != "army" {
            assert!(field.rect[0] >= ink_right + 1.49);
        }
        let plate_at = hud
            .nodes
            .iter()
            .position(|n| std::ptr::eq(n, *plate))
            .unwrap();
        let icon_at = hud
            .nodes
            .iter()
            .position(|n| {
                n.kind == "image" && (n.rect[0] - icon_x).abs() < 1e-8 && n.rect[1] != 8.5
            })
            .unwrap();
        assert!(plate_at < icon_at); // oil must never be covered by its bar
        for scale in [0.75, 1., 2.5, 5.] {
            for text in ["1480", "88", "9/45", "12/21", "999/999", "2147483647"] {
                let mut node = template.clone();
                node.id = binding.into();
                node.kind = "text".into();
                node.text = text.into();
                node.rect = field.rect.map(|v| v * scale);
                node.font_size = field.font_size * scale;
                let fitted = fitting_hud_label(&node, &font);
                if binding == "army" && matches!(text, "9/45" | "12/21" | "999/999") {
                    assert!(
                        fitted.is_none(),
                        "Army count must keep the common HUD font size"
                    );
                }
                let fitted = fitted.unwrap_or(node);
                assert!(
                    source_advance(&font, text, fitted.font_size as f32, fitted.letter_spacing)
                        <= fitted.rect[2] + 0.01,
                    "{binding} {text}"
                );
                if binding != "army" {
                    assert!(fitted.rect[0] >= ink_right * scale);
                }
            }
        }
    }
}

#[test]
fn pressing_purchase_buttons_keeps_their_currency_and_label_group_paths() {
    use warzone_app_client::interface::{Action, Draw, Hit, View};
    let scene =
        Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack")).unwrap();
    let mut checked = 0;
    for symbol in scene
        .interface
        .as_ref()
        .unwrap()
        .symbols
        .values()
        .filter(|s| {
            s.nodes.iter().any(|n| {
                matches!(
                    n.id.as_str(),
                    "buy_for_txt"
                        | "researchlabel_txt"
                        | "upgradelabel_txt"
                        | "item_buy_txt"
                        | "buybtn_txt"
                )
            })
        })
    {
        for rect in symbol.buttons.values() {
            let mut view = View {
                draws: symbol
                    .nodes
                    .iter()
                    .cloned()
                    .map(|node| Draw {
                        node,
                        clip: None,
                        progress: 1.,
                        opacity: 255,
                        grayscale: false,
                    })
                    .collect(),
                ..View::default()
            };
            let before = view.clone();
            view.hits.push(Hit {
                action: Action::Confirm,
                rect: *rect,
            });
            view.highlight_pressed(
                Some(Action::Confirm),
                [rect[0] + rect[2] / 2., rect[1] + rect[3] / 2.],
            );
            if view
                .draws
                .iter()
                .any(|d| d.node.parents.iter().any(|p| p == "source_button_pressed"))
            {
                checked += 1;
                for (old, new) in before.draws.iter().zip(&view.draws) {
                    assert_eq!(
                        source_control_path(&old.node),
                        source_control_path(&new.node),
                        "{}",
                        old.node.id
                    );
                }
            }
        }
    }
    assert!(checked >= 10, "Only {checked} purchase controls checked");
}
fn lines(text: &str, w: f64) -> Vec<String> {
    wrap_source_text(text, true, w, |s| s.chars().count() as f64)
}
#[test]
fn source_mercenary_hyphen_break_is_preferred_to_a_trailing_two_letter_orphan() {
    assert_eq!(
        lines("Штурмовики-наёмники", 16.),
        ["Штурмовики-", "наёмники"]
    );
    assert_eq!(
        lines("a long-word suffix", 7.),
        ["a long-", "word", "suffix"]
    );
    assert_eq!(lines("long‐word", 5.), ["long‐", "word"]);
}
#[test]
fn explicit_paragraphs_nonbreaking_space_and_unbroken_unicode_remain_intact() {
    assert_eq!(lines("Первый\n\nВторой", 30.), ["Первый", "", "Второй"]);
    assert_eq!(lines("Цена: 10\u{a0}руб.", 7.), ["Цена:", "10\u{a0}руб."]);
    assert_eq!(lines("Абвгдежз", 3.), ["Абв", "где", "жз"]);
    assert_eq!(
        wrap_source_text("Штурмовики-наёмники", false, 3., |s| s.len()
            as f64),
        ["Штурмовики-наёмники"]
    );
}
