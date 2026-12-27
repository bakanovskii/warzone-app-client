use crate::{
    Scene,
    interface::{Draw, Node, View},
};
pub(crate) fn panel_node(id: &str, rect: [f64; 4], kind: &str) -> Node {
    Node {
        source: None,
        id: id.into(),
        group: String::new(),
        kind: kind.into(),
        rect,
        rotation: 0.,
        texture: String::new(),
        text: String::new(),
        font_family: "PT Sans".into(),
        font_size: 14.,
        bold: true,
        italic: false,
        flip_x: false,
        align: "center".into(),
        line_height: 16.,
        multiline: false,
        color: 0xffffff,
        parents: vec![],
        letter_spacing: 0.,
        shadow: None,
        glow: None,
    }
}

pub(crate) fn texture_node(
    scene: &Scene,
    id: &str,
    texture: String,
    rect: [f64; 4],
) -> Option<Node> {
    scene.textures.contains_key(&texture).then(|| {
        let mut node = panel_node(id, rect, "image");
        node.texture = texture;
        node
    })
}

pub(crate) fn draw(v: &mut View, mut node: Node, scale: f64, clip: Option<[f64; 4]>) {
    node.rect = node.rect.map(|x| x * scale);
    node.font_size *= scale;
    node.line_height *= scale;
    for effect in [&mut node.shadow, &mut node.glow].into_iter().flatten() {
        effect.blur_x *= scale;
        effect.blur_y *= scale;
        effect.offset_x *= scale;
        effect.offset_y *= scale;
    }
    v.draws.push(Draw {
        node,
        clip: clip.map(|r| r.map(|x| x * scale)),
        progress: 1.,
        opacity: 255,
        grayscale: false,
    });
}

pub fn label(
    id: &str,
    text: String,
    rect: [f64; 4],
    font_size: f64,
    color: u32,
    align: &str,
) -> Node {
    let mut node = panel_node(id, rect, "text");
    node.text = text;
    node.font_size = font_size;
    node.line_height = font_size + 2.;
    node.color = color;
    node.align = align.into();
    node
}

pub(crate) fn solid(id: &str, rect: [f64; 4], color: u32) -> Node {
    let mut node = panel_node(id, rect, "solid");
    node.color = color;
    node
}

pub(crate) fn row_text_effect(
    color: u32,
    strength: f64,
    blur: f64,
    y: f64,
) -> crate::interface::TextEffect {
    crate::interface::TextEffect {
        color,
        alpha: 1.,
        strength,
        blur_x: blur,
        blur_y: blur,
        offset_x: 0.,
        offset_y: y,
    }
}
