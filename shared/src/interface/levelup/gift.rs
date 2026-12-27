//! The postcard is a receipt for a server grant. Both buttons acknowledge
//! the same notice. There is no client-side currency transaction.
use super::*;
use crate::interface::{
    Hit,
    pvp::{draw, label, panel_node, row_text_effect},
};

pub fn png(texture: &str) -> Option<&'static [u8]> {
    macro_rules! layer {
        ($name:literal) => {
            include_bytes!(concat!(
                env!("WARZONE_REPO_ROOT"),
                "/assets/ok-hud/gift/",
                $name,
                ".png"
            ))
            .as_slice()
        };
    }
    Some(match texture.strip_prefix("ok:gift:")? {
        "panel" => layer!("053-3"),
        "frame" => layer!("002-2"),
        "photo" => layer!("666284176293"),
        "rays" => layer!("013-39"),
        "medal" => layer!("062-25"),
        "notes" => layer!("award-banknotes"),
        "take" => layer!("002-13"),
        "close" => layer!("002-10"),
        _ => return None,
    })
}

pub(super) fn show(
    v: &mut View,
    scene: &Scene,
    camera: &Camera,
    amount: i64,
    ru: bool,
    failed: bool,
    seconds: f64,
) -> Option<()> {
    let root = scene.interface.as_ref()?.symbols.get("levelup_short")?;
    prepare(v, root, camera)?;
    let w = camera.width as f64;
    let h = camera.height as f64;
    let s = (w / 822.)
        .min(h / 384.)
        .min(1.25 * crate::browser::display_density().max(h / 1080.));
    let at = |x, y, width, height| {
        [
            (w / s - 788.) * 0.5 + x,
            (h / s - 348.) * 0.5 + y,
            width,
            height,
        ]
    };
    for (key, rect) in [
        ("panel", at(0., 0., 788., 348.)),
        ("frame", at(14., 14., 510., 320.)),
        ("photo", at(22., 22., 494., 304.)),
        ("rays", at(558., 67.5, 184., 184.)),
        ("medal", at(568., 117., 164., 85.)),
        ("notes", at(611.5, 132., 77., 54.5)),
        ("take", at(576., 266., 148., 50.)),
        ("close", at(764., -10., 34., 34.)),
    ] {
        let mut node = panel_node(key, rect, "image");
        node.texture = format!("ok:gift:{key}");
        // The spinning light is a separate Flash sprite. Keep its pivot
        // at the centre of the stationary medal, even after rescaling.
        if key == "rays" {
            node.rotation = seconds.rem_euclid(24.) * 15.;
        }
        draw(v, node, s, None);
        if key == "rays" {
            v.draws.last_mut()?.opacity = 142;
        }
        if matches!(key, "take" | "close") {
            v.hits.push(Hit {
                action: Action::Close,
                rect: rect.map(|z| z * s),
            });
        }
    }
    let heading = if ru {
        [msg!(gift.from, ru), msg!(gift.command, ru)]
    } else {
        [msg!(gift.from, en), msg!(gift.command, en)]
    };
    let value = format!("{amount} {}", msg!(confirmation.banknotes, if ru));
    let button = match (ru, failed) {
        (true, false) => msg!(gift.collect, ru),
        (true, true) => msg!(gift.retry, ru),
        (false, false) => msg!(gift.collect, en),
        (false, true) => msg!(gift.retry, en),
    };
    for (id, text, y, size, color) in [
        ("gift_from", heading[0], 26., 32., 0xffd924),
        ("gift_command", heading[1], 60., 32., 0xffd924),
        ("gift_amount", &value, 209., 35., 0xffdc25),
        ("gift_take", button, 273., 26., 0xffffff),
    ] {
        let mut node = label(
            id,
            text.into(),
            at(530., y, 240., 42.),
            size,
            color,
            "center",
        );
        let title = y < 100.;
        node.font_family = if title {
            "a_DomIno BoldItalic"
        } else {
            "Franklin Gothic Demi Cond"
        }
        .into();
        if title {
            node.glow = Some(row_text_effect(0x632807, 28., 1.4, 0.));
        }
        node.shadow = Some(row_text_effect(0x371b05, 3., 1.5, 2.));
        draw(v, node, s, None);
    }
    Some(())
}
