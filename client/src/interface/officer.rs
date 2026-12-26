//! Officer insignia and the public details available during a social visit.
use crate::{
    Camera, Scene, hud,
    interface::{
        Action, Hit, Node, View,
        friends::military_rank,
        lang,
        pvp::{draw, label, panel_node, raid_button, row_button_text, row_text_effect, solid},
    },
    online::{FriendList, Standing},
    production::State,
};

#[derive(Default)]
pub struct VisitorProfile {
    // Friend.honor is lifetime glory. Standing.honor counts this week only.
    honor: Option<i64>,
    season: Option<(usize, usize, i64)>,
    pub invite: Option<String>,
}

impl VisitorProfile {
    pub fn from_lists(code: &str, friends: &FriendList, standings: &[Standing]) -> Self {
        if code.is_empty() || code == friends.own_code {
            return Self::default();
        }
        let honor = friends
            .players
            .iter()
            .find(|f| f.base_code == code && f.can_visit)
            .map(|f| f.honor);
        let season = standings
            .iter()
            .find(|s| !s.own && s.base_code == code && s.league < 4)
            .map(|s| (s.league, s.rank, s.honor));
        let invite = (honor.is_none()
            && season.is_some()
            && (2..=18).contains(&code.len())
            && code
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'))
        .then(|| format!("https://t.me/warzone_login_bot?text=%2Frequest%20{code}"));
        Self {
            honor,
            season,
            invite,
        }
    }
}

fn caption(id: &str, text: &str, rect: [f64; 4], size: f64, color: u32, align: &str) -> Node {
    let mut node = label(id, text.to_string(), rect, size, color, align);
    node.font_family = "Franklin Gothic Demi Cond".into();
    node.bold = false;
    node.shadow = Some(row_text_effect(0x281802, 3., 1., 1.4));
    node
}

/// bc_gui_053_dailybonus (2014), sprite 3. Preserve the original Flash
/// scaling grid at a 2x export. Shared edges snap to the same screen pixel.
pub(crate) fn panel(v: &mut View, [x, y, w, h]: [f64; 4], scale: f64) {
    let edge = (w / 119.).min(h / 128.).min(0.25);
    let sx = [0, 35, 792, 876];
    let sy = [0, 76, 464, 516];
    let mut plate = panel_node("officer_frame", [x, y, w, h], "image");
    plate.texture = "ok:place:officer".into();
    super::pvp::scaled_panel(v, &plate, sx, sy, edge, scale);
}

struct Card<'a> {
    v: &'a mut View,
    scene: &'a Scene,
    scale: f64,
    x: f64,
    y: f64,
    width: f64,
}

impl Card<'_> {
    fn push(&mut self, mut n: Node) {
        n.rect[0] += self.x;
        n.rect[1] += self.y;
        draw(self.v, n, self.scale, None);
    }
    fn hit(&mut self, action: Action, [x, y, w, h]: [f64; 4]) {
        self.v.hits.push(Hit {
            action,
            rect: [self.x + x, self.y + y, w, h].map(|z| z * self.scale),
        });
    }
    fn frame(&mut self, height: f64, action: Action) {
        let bounds = [0., 0., self.width, height];
        let own = action == Action::ShowRank;
        let close = if own {
            [self.width - 25., -9., 33., 33.]
        } else {
            [self.width - 24., -6., 30., 30.]
        };

        let mut cross = solid("officer_close", close, 0xab3810);
        if cfg!(new_year_art) && cfg!(ok_hud_preview) {
            cross.kind = "image".into();
            cross.texture = "ok:gift:close".into();
        } else if let Some(n) = crate::interface_pvp::texture_node(
            self.scene,
            "officer_close",
            "assets/bcm_gui_friendlist_close_btn.png".into(),
            close,
        ) {
            cross = n;
        }
        cross.parents.push("source_button_background".into());
        if cfg!(ok_hud_preview) {
            panel(self.v, [self.x, self.y, self.width, height], self.scale);
        } else {
            self.push(solid("officer_frame", bounds, 0x645740));
        }
        self.push(cross);
        self.hit(action, [self.width - 29., -10., 40., 40.]);
        self.v
            .blocks
            .push([self.x, self.y, self.width, height].map(|n| n * self.scale));
    }
    fn invite_button(&mut self, rect: [f64; 4]) {
        let Some(mut button) = crate::interface_pvp::texture_node(
            self.scene,
            "friend_visit_button",
            "assets/bcm_gui_friendlist_item_friend0_btn_visit.png".into(),
            rect,
        ) else {
            self.push(raid_button(self.scene, false, rect));
            return;
        };
        // The native 162x48 button has dark rounded end caps. Stretch only
        // the central gradient so the outline stays thin for long labels.
        button.parents.push("source_button_background".into());
        let [x, y, w, h] = rect;
        let edge = 12. * h / 48.;
        let src = [0, 12, 150, 162];
        let dest = [x, x + edge, x + w - edge, x + w].map(|u| ((self.x + u) * self.scale).round());
        for i in 0..3 {
            button.source = Some([src[i], 0, src[i + 1] - src[i], 48]);
            button.rect = [
                dest[i],
                ((self.y + y) * self.scale).round(),
                dest[i + 1] - dest[i],
                (h * self.scale).round(),
            ];
            draw(self.v, button.clone(), 1., None);
        }
    }
    fn insignia(&mut self, rank: i64, grade: i64) {
        let Some(ui) = self.scene.interface.as_ref() else {
            return;
        };
        if let Some(badge) = ui.symbols.get(&format!("pvp_rank_{rank}"))
            && let Some(base) = badge.nodes.first()
        {
            let [bx, by, bw, bh] = base.rect;
            for piece in &badge.nodes {
                let mut n = piece.clone();
                let [x, y, w, h] = piece.rect;
                n.rect = [
                    13. + (x - bx) * 56. / bw,
                    12. + (y - by) * 46. / bh,
                    w * 56. / bw,
                    h * 46. / bh,
                ];
                self.push(n);
            }
        }
        if cfg!(ok_hud_preview) {
            let mut n = panel_node("officer_grade", [41., 16., 40., 51.], "image");
            n.texture = format!("ok:grade{grade}");
            self.push(n);
        } else if let Some(node) = ui
            .symbols
            .get(&format!("pvp_rank_grade_{grade}"))
            .and_then(|s| s.nodes.first())
        {
            let mut n = node.clone();
            n.rect = [48., 23., 24., 37.];
            self.push(n);
        }
    }
    fn visitor_rank(&mut self, honor: i64) {
        let (rank, grade) = military_rank(honor.max(0));
        let title = lang(self.scene, &format!("#rank_base_{rank}"), "");
        let degree = lang(self.scene, &format!("#rank_add_{grade}"), "").to_lowercase();
        self.insignia(rank, grade);
        self.push(caption(
            "officer_rank",
            title,
            [83., 12., self.width - 110., 27.],
            21.,
            0xffdc2f,
            "left",
        ));
        self.push(caption(
            "officer_degree",
            &degree,
            [83., 37., self.width - 95., 22.],
            17.,
            0xfff3ca,
            "left",
        ));
    }

    fn own_rank(&mut self, title: &str, grade: i64) {
        let degree = lang(self.scene, &format!("#rank_add_{grade}"), "").to_lowercase();
        // Use the client's dialog heading and body faces. Keep the title
        // inside the close button inset even for a long localized name.
        let mut heading = row_button_text(
            label(
                "officer_rank",
                title.into(),
                [25., 4., self.width - 50., 26.],
                22_f64.min(310. / title.chars().count().max(1) as f64),
                0xffd400,
                "center",
            ),
            1.,
            0x382815,
        );
        heading.font_family = "a_DomIno BoldItalic".into();
        self.push(heading);
        let mut subtitle = label(
            "officer_degree",
            degree,
            [12., 28., self.width - 24., 24.],
            16.5,
            0xfff3cf,
            "center",
        );
        subtitle.font_family = "Candara".into();
        subtitle.bold = true;
        subtitle.shadow = Some(row_text_effect(0x382815, 1., 1., 0.5));
        self.push(subtitle);
    }
    fn stat(&mut self, y: f64, id: &str, icon: Option<&Node>, title: &str, value: &str) {
        if let Some(icon) = icon {
            let mut n = icon.clone();
            let [_, _, w, h] = n.rect;
            let fit = if n.id == "honor_icon" { 34. } else { 25. } / w.max(h);
            n.rect = [27. - w * fit / 2., y + 15. - h * fit / 2., w * fit, h * fit];
            self.push(n);
        }
        self.push(caption(
            id,
            title,
            [46., y, self.width - 146., 30.],
            16.,
            0xfff4cd,
            "left",
        ));
        self.push(caption(
            "officer_value",
            value,
            [self.width - 97., y, 83., 30.],
            17.,
            0xffdc2f,
            "right",
        ));
    }
}

pub fn rank_card(v: &mut View, scene: &Scene, camera: &Camera, state: &State) {
    let Some(panel) = hud::panel(camera) else {
        return;
    };
    let honor = state.systems.as_ref().map_or(0, |p| p.integer("honor"));
    let (rank, grade) = military_rank(honor.max(0));
    let title = lang(scene, &format!("#rank_base_{rank}"), "");
    // Fit the localized heading between the close button insets. Even
    // short names leave enough room for the longest grade on the next line.
    let width = match title.chars().count() {
        0..=9 => 156.,
        10..=14 => 178.,
        _ => 204.,
    };
    let height = 54.;
    let s = (0.85 * panel.scale.max(crate::browser::display_density()))
        .min(camera.width as f64 / (width + 28.));
    let x = ((camera.width as f64 / s - width) / 2.).round();
    let y = (85. * panel.scale / s).ceil();
    let mut card = Card {
        v,
        scene,
        scale: s,
        x,
        y,
        width,
    };
    card.hit(Action::ShowRank, [0., 0., width, height]);
    card.frame(height, Action::ShowRank);
    card.own_rank(title, grade);
}

pub fn visit_details(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    profile: &VisitorProfile,
    open: bool,
    russian: bool,
) {
    let Some([px, py, pw, ph]) = v.blocks.first().copied() else {
        return;
    };
    let Some(ui) = &scene.interface else { return };
    if profile.honor.is_none() && profile.season.is_none() {
        return;
    }
    v.hits.push(Hit {
        action: Action::VisitInfo,
        rect: [px, py, pw, ph],
    });
    let portrait_scale = hud::scale(camera);
    if let Some(n) = v.draws.iter_mut().find(|d| d.node.id == "level_txt") {
        n.node.color = 0x452a08;
        n.node.shadow = None;
        n.node.glow = Some(row_text_effect(0xffffcc, 7., 1.0 * portrait_scale, 0.));
    }
    if profile.honor.is_some()
        && let Some(icon) = ui
            .symbols
            .get("friends_button")
            .and_then(|s| s.nodes.iter().find(|n| n.kind == "image"))
    {
        let mut n = icon.clone();
        n.rect = [
            px + pw - 34. * portrait_scale,
            py + 87. * portrait_scale,
            28. * portrait_scale,
            28. * portrait_scale,
        ];
        draw(v, n, 1., None);
    }
    // A visible disclosure control also leaves the entire portrait tappable.
    let button = [
        px + pw - 36. * portrait_scale,
        py - 5. * portrait_scale,
        36. * portrait_scale,
        32. * portrait_scale,
    ];
    let mut info = ui
        .symbols
        .get("leagues")
        .and_then(|s| {
            s.nodes
                .iter()
                .find(|n| n.kind == "image" && n.parents.iter().any(|p| p == "help_btn"))
        })
        .cloned()
        .unwrap_or_else(|| raid_button(scene, false, button));
    info.rect = button;
    info.id = "visit_info_button".into();
    info.parents.push("source_button_background".into());
    draw(v, info, 1., None);
    let [bx, by, bw, bh] = button;
    if cfg!(ok_hud_preview) {
        // Original field radio, sprite 56 of the PC battle HUD.
        let mut radio = panel_node(
            "visit_info_icon",
            [
                bx + 4. * portrait_scale,
                by - 8. * portrait_scale,
                27. * portrait_scale,
                37. * portrait_scale,
            ],
            "image",
        );
        radio.texture = "ok:place:visit".into();
        draw(v, radio, 1., None);
    } else {
        draw(
            v,
            row_button_text(
                label(
                    "visit_info_label",
                    "?".into(),
                    button,
                    22. * portrait_scale,
                    0xffffff,
                    "center",
                ),
                portrait_scale,
                0x374600,
            ),
            1.,
            None,
        );
    }
    v.hits.push(Hit {
        action: Action::VisitInfo,
        rect: [
            bx - 4. * portrait_scale,
            by - 8. * portrait_scale,
            bw + 8. * portrait_scale,
            bh + 12. * portrait_scale,
        ],
    });
    if !open {
        return;
    }
    let width = 267.;
    let s = portrait_scale
        .min(1.62 * crate::browser::display_density())
        .min((camera.width as f64 - px - pw) / (width + 19.));
    let x = (px + pw) / s + 5.;
    let y = py / s;
    let top = if profile.honor.is_some() { 75. } else { 18. };
    let height = top
        + 30.
            * (profile.honor.is_some() as u8 as f64
                + if profile.season.is_some() { 2. } else { 0. })
        + if profile.invite.is_some() { 47. } else { 11. };
    let mut card = Card {
        v,
        scene,
        scale: s,
        x,
        y,
        width,
    };
    card.frame(height, Action::VisitInfo);
    let mut row = top;
    let honor = ui
        .symbols
        .get("pvp_profile")
        .and_then(|s| s.nodes.iter().find(|n| n.id == "honor_icon"));
    if let Some(total) = profile.honor {
        card.visitor_rank(total);
        card.stat(
            row,
            "total_honor",
            honor,
            if russian {
                "Боевая слава"
            } else {
                "Glory"
            },
            &total.to_string(),
        );
        row += 30.;
    }
    if let Some((league, place, score)) = profile.season {
        let key = ["wooden", "bronze", "silver", "golden"][league];
        let cup = ui
            .symbols
            .get("pvp_enemy")
            .and_then(|s| s.nodes.iter().find(|n| n.id == format!("{key}_trophy")));
        let title = if russian {
            [
                "Без лиги",
                "Бронзовая лига",
                "Серебряная лига",
                "Золотая лига",
            ][league]
        } else {
            ["Unranked", "Bronze league", "Silver league", "Gold league"][league]
        };
        card.stat(row, "league_name", cup, title, &format!("#{place}"));
        row += 30.;
        card.stat(
            row,
            "weekly_honor",
            honor,
            if russian {
                "Слава за неделю"
            } else {
                "Weekly glory"
            },
            &score.to_string(),
        );
        row += 30.;
    }
    if profile.invite.is_some() {
        let r = [13., row + 1., width - 26., 37.];
        card.invite_button(r);
        card.push(row_button_text(
            label(
                "visit_request",
                if russian {
                    "В друзья через Telegram"
                } else {
                    "Add via Telegram"
                }
                .into(),
                [r[0], r[1] + 6., r[2], r[3] - 10.],
                16.,
                0xffffff,
                "center",
            ),
            1.,
            0x374600,
        ));
        card.hit(Action::FriendsBot, r);
    }
}
