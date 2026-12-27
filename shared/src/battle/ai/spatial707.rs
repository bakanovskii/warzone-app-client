//! Native CPU inference for the regular attack decisions of PhaseAttack #707.
//! See tools/ai/export_spatial707.py for the fixed, input-major parameter layout.
//! The caller resolves the complete vehicle queue before submitting a board.

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

const WEIGHTS: &[u8] = include_bytes!("../../../../server/models/attack-spatial-707/weights.bin");
const SHA256: &str = "380c1cd75437a78fda5cff4c2533946f132724125441f8546f1f15d1b652e55e";
const WIDTH: usize = 48;
const HEADS: usize = 4;
const HEAD: usize = WIDTH / HEADS;
type Token = [f32; WIDTH];

// GELU(x) = x Phi(x). Approximate erf with A&S 7.1.26 (absolute
// error below 1.5e-7 before rounding), avoiding a new runtime dependency.
pub(super) fn gelu(x: f32) -> f32 {
    let v = x.abs() * std::f32::consts::FRAC_1_SQRT_2;
    let t = 1.0 / (1.0 + 0.327_591_1 * v);
    let p = ((((1.061_405_4 * t - 1.453_152_1) * t + 1.421_413_8) * t - 0.284_496_72) * t
        + 0.254_829_6)
        * t;
    let tail = 0.5 * p * (-v * v).exp();
    x * if x < 0.0 { tail } else { 1.0 - tail }
}

fn softmax(x: &mut [f32]) {
    let max = x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut total = 0.;
    for v in x.iter_mut() {
        *v = (*v - max).exp();
        total += *v;
    }
    for v in x {
        *v /= total;
    }
}

fn add<const N: usize>(a: &mut [f32; N], b: &[f32; N], scale: f32) {
    for (x, y) in a.iter_mut().zip(b) {
        *x += scale * y;
    }
}

struct Reader<'a>(std::slice::ChunksExact<'a, u8>);

impl Reader<'_> {
    fn array<const N: usize>(&mut self) -> [f32; N] {
        // The entire file is authenticated before decoding the fixed shapes.
        std::array::from_fn(|_| f32::from_le_bytes(self.0.next().unwrap().try_into().unwrap()))
    }

    fn linear<const I: usize, const O: usize>(&mut self, bias: bool) -> Linear<I, O> {
        Linear {
            weights: (0..I).map(|_| self.array()).collect(),
            bias: if bias { self.array() } else { [0.; O] },
        }
    }

    fn norm(&mut self) -> Norm {
        Norm {
            weight: self.array(),
            bias: self.array(),
        }
    }

    fn block(&mut self) -> Block {
        Block {
            norm: self.norm(),
            qkv: self.linear(true),
            merge: self.linear(true),
            ff_norm: self.norm(),
            expand: self.linear(true),
            project: self.linear(true),
        }
    }
}

struct Linear<const I: usize, const O: usize> {
    weights: Vec<[f32; O]>,
    bias: [f32; O],
}

impl<const I: usize, const O: usize> Linear<I, O> {
    fn apply(&self, x: &[f32; I]) -> [f32; O] {
        let mut y = self.bias;
        for (row, &v) in self.weights.iter().zip(x) {
            add(&mut y, row, v);
        }
        y
    }

    /// 3x3 convolution with stride two, implicit zero padding and GELU.
    fn convolve<const C: usize>(&self, grid: &[[f32; C]], h: usize, w: usize) -> Vec<[f32; O]> {
        debug_assert_eq!(I, 9 * C);
        let mut result = Vec::with_capacity(h.div_ceil(2) * w.div_ceil(2));
        for y in (0..h).step_by(2) {
            for x in (0..w).step_by(2) {
                let mut out = self.bias;
                for dy in 0..3 {
                    let row = (y + dy).wrapping_sub(1);
                    if row >= h {
                        continue;
                    }
                    for dx in 0..3 {
                        let col = (x + dx).wrapping_sub(1);
                        if col >= w {
                            continue;
                        }
                        let start = (dy * 3 + dx) * C;
                        for (i, &v) in grid[row * w + col].iter().enumerate() {
                            if v != 0. {
                                add(&mut out, &self.weights[start + i], v);
                            }
                        }
                    }
                }
                result.push(out.map(gelu));
            }
        }
        result
    }
}

struct Norm {
    weight: Token,
    bias: Token,
}

impl Norm {
    fn apply(&self, x: &Token) -> Token {
        let mean = x.iter().map(|&v| f64::from(v)).sum::<f64>() / WIDTH as f64;
        let centered = x.map(|v| v - mean as f32);
        let var = centered.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / WIDTH as f64;
        let scale = (var as f32 + 1e-5).sqrt().recip();
        std::array::from_fn(|i| centered[i] * scale * self.weight[i] + self.bias[i])
    }
}

struct Block {
    norm: Norm,
    qkv: Linear<48, 144>,
    merge: Linear<48, 48>,
    ff_norm: Norm,
    expand: Linear<48, 96>,
    project: Linear<96, 48>,
}

impl Block {
    fn apply(&self, tokens: &mut [Token], xy: &[[f32; 2]], scales: &[f32; HEADS]) {
        let qkv: Vec<_> = tokens
            .iter()
            .map(|t| self.qkv.apply(&self.norm.apply(t)))
            .collect();
        let mut scores = vec![0.; tokens.len()];
        let scale = (HEAD as f32).sqrt().recip();
        for (i, token) in tokens.iter_mut().enumerate() {
            let mut context = [0.; WIDTH];
            for (head, &penalty) in scales.iter().enumerate() {
                let begin = head * HEAD;
                for (j, score) in scores.iter_mut().enumerate() {
                    let mut dot = 0.;
                    for d in begin..begin + HEAD {
                        dot += qkv[i][d] * qkv[j][WIDTH + d];
                    }
                    // The world token has no distance bias to any object.
                    let dist = if i == 0 || j == 0 {
                        0.
                    } else {
                        (xy[i][0] - xy[j][0]).abs().max((xy[i][1] - xy[j][1]).abs())
                    };
                    *score = dot * scale - dist * penalty;
                }
                softmax(&mut scores);
                for (weight, values) in scores.iter().zip(&qkv) {
                    for d in begin..begin + HEAD {
                        context[d] += weight * values[2 * WIDTH + d];
                    }
                }
            }
            add(token, &self.merge.apply(&context), 1.);
            let hidden = self.expand.apply(&self.ff_norm.apply(token)).map(gelu);
            add(token, &self.project.apply(&hidden), 1.);
        }
    }
}

pub(super) struct Spatial707 {
    scales: [f32; HEADS],
    first: Linear<63, 12>,
    second: Linear<108, 16>,
    world: Linear<25, 48>,
    entity: Linear<33, 48>,
    blocks: [Block; 2],
    norm: Norm,
    value: Linear<48, 48>,
    stars: Linear<48, 4>,
    kind: [[f32; 8]; 5],
    policy: Linear<192, 64>,
    logit: Linear<64, 1>,
    rules: Linear<6, 48>,
    edge: Linear<127, 48>,
    board: Linear<153, 48>,
}

#[derive(Deserialize)]
struct Board<'a> {
    schema: &'a str,
    side: &'a str,
    phase: &'a str,
    energy: usize,
    active: usize,
    queue: Vec<usize>,
    vehicle_skills: bool,
    maneuver_after_shot: bool,
    shape: [usize; 2],
    terrain: &'a str,
    globals: [f32; 9],
    units: Vec<[f32; 17]>,
    mechanics: Vec<[u16; 4]>,
    actions: Vec<[i32; 5]>,
    cost: Vec<u8>,
}

fn live(u: &[f32; 17]) -> bool {
    u[16] > 0. && u[4] > 0.
}

impl Board<'_> {
    fn check(&self) -> Result<(), String> {
        let [h, w] = self.shape;
        let n = self.units.len();
        if self.schema != "raid-attack-phase-v1"
            || self.side != "attack"
            || self.phase != "regular"
            || self.energy > 2
            || self.active != 0
            || !self.queue.is_empty()
            || self.globals[0] != 1.
            || (self.globals[1] - self.energy as f32 / 80.).abs() > 1e-6
            || !(1..=128).contains(&h)
            || !(1..=128).contains(&w)
            || self.terrain.len() != h * w
            || !self.terrain.bytes().all(|v| (b'0'..=b'2').contains(&v))
            || self.mechanics.len() != n
            || self.actions.len() != self.cost.len()
            || !self
                .units
                .iter()
                .flatten()
                .chain(&self.globals)
                .all(|v| v.is_finite())
        {
            return Err("Invalid spatial attack observation".into());
        }
        for (u, m) in self.units.iter().zip(&self.mechanics) {
            if (live(u) && (u[0].fract() != 0. || u[1].fract() != 0.)) || m[2] > 1 || m[3] > 1 {
                return Err("Invalid spatial entity".into());
            }
        }
        for (&[kind, a, t, x, y], &cost) in self.actions.iter().zip(&self.cost) {
            if !(0..=4).contains(&kind)
                || (a as usize) > n
                || (t as usize) > n
                || (kind >= 2) != (a > 0)
                || (kind >= 3) != (t > 0)
                || (kind < 2 && (x != -1 || y != -1))
                || (kind >= 2 && (x as usize >= w || y as usize >= h))
                || (a > 0
                    && (!live(&self.units[a as usize - 1]) || self.units[a as usize - 1][12] == 0.))
                || (t > 0
                    && (!live(&self.units[t as usize - 1]) || self.units[t as usize - 1][12] != 0.))
                || cost != u8::from(kind != 1)
            {
                return Err("Invalid spatial order".into());
            }
        }
        Ok(())
    }

    fn raster(&self) -> Vec<[f32; 7]> {
        let [h, w] = self.shape;
        let mut pixels: Vec<_> = self
            .terrain
            .bytes()
            .map(|v| {
                let mut pixel = [0.; 7];
                pixel[(v - b'0') as usize] = 1.;
                pixel
            })
            .collect();
        for u in self.units.iter().filter(|u| live(u)) {
            if u[0] >= 0. && u[1] >= 0. && u[0] < w as f32 && u[1] < h as f32 {
                let p = &mut pixels[u[1] as usize * w + u[0] as usize];
                for c in 0..4 {
                    if u[12 + c] > 0. {
                        p[3 + c] = 1.;
                    }
                }
            }
        }
        pixels
    }
}

struct Group {
    sum: Token,
    count: usize,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            sum: [0.; WIDTH],
            count: 0,
        }
    }
}

impl Group {
    fn push(&mut self, x: &Token) {
        add(&mut self.sum, x, 1.);
        self.count += 1;
    }

    fn mean(&self) -> Token {
        self.sum.map(|v| v / self.count.max(1) as f32)
    }
}

impl Spatial707 {
    pub(super) fn load() -> Result<Self, String> {
        Self::decode(WEIGHTS)
    }

    fn decode(raw: &[u8]) -> Result<Self, String> {
        if raw.len() != 8 + 4 * 72_240
            || !raw.starts_with(b"SPAT707\x01")
            || format!("{:x}", Sha256::digest(raw)) != SHA256
        {
            return Err("Invalid spatial 707 weights".into());
        }
        let mut r = Reader(raw[8..].chunks_exact(4));
        let m = Self {
            scales: r.array(),
            first: r.linear(true),
            second: r.linear(true),
            world: r.linear(true),
            entity: r.linear(true),
            blocks: [r.block(), r.block()],
            norm: r.norm(),
            value: r.linear(true),
            stars: r.linear(true),
            kind: std::array::from_fn(|_| r.array()),
            policy: r.linear(true),
            logit: r.linear(false),
            rules: r.linear(false),
            edge: r.linear(true),
            board: r.linear(true),
        };
        if r.0.len() != 0 {
            return Err("Unexpected spatial 707 layout".into());
        }
        Ok(m)
    }

    fn entities(&self, b: &Board<'_>, cells: &[[f32; 16]]) -> (Token, Vec<Token>) {
        let [h, w] = b.shape;
        let mut world = [0.; 25];
        world[..9].copy_from_slice(&b.globals);
        for cell in cells {
            for (out, x) in world[9..].iter_mut().zip(cell) {
                *out += x;
            }
        }
        for v in &mut world[9..] {
            *v /= cells.len() as f32;
        }
        // Dead slots are masked as attention keys in Python. Omit their
        // tokens here and scatter the live rows back to native menu indices.
        let mut tokens = vec![self.world.apply(&world)];
        let mut xy = vec![[0., 0.]];
        let mut slots = Vec::new();
        for (i, u) in b.units.iter().enumerate().filter(|(_, u)| live(u)) {
            let mut row = [0.; 33];
            row[..17].copy_from_slice(u);
            row[0] /= w as f32;
            row[1] /= h as f32;
            if u[0] >= 0. && u[1] >= 0. && u[0] < w as f32 && u[1] < h as f32 {
                let cell = u[1] as usize / 4 * w.div_ceil(4) + u[0] as usize / 4;
                row[17..].copy_from_slice(&cells[cell]);
            }
            tokens.push(self.entity.apply(&row));
            xy.push([u[0], u[1]]);
            slots.push(i + 1);
        }
        for block in &self.blocks {
            block.apply(&mut tokens, &xy, &self.scales);
        }
        let mut units = vec![[0.; WIDTH]; b.units.len() + 1];
        // Slot zero is reserved for absent actors and targets.
        for (&slot, token) in slots.iter().zip(&tokens[1..]) {
            let [blind, travel, hyena, tank] = b.mechanics[slot - 1].map(f32::from);
            let rules = self
                .rules
                .apply(&[blind / 8., travel / 8., hyena, tank, 0., 0.]);
            units[slot] = self.norm.apply(token);
            add(&mut units[slot], &rules, 1.);
        }
        (self.norm.apply(&tokens[0]), units)
    }

    pub(super) fn predict(&self, board: &Value) -> Result<(Vec<f64>, [f64; 4]), String> {
        // Put a bound on self-attention and on the number of menu embeddings
        // before allocating them. No truncation or menu reordering.
        let count = |key: &str| board[key].as_array().map_or(usize::MAX, Vec::len);
        if count("units") > 1024
            || count("units") != count("mechanics")
            || !(1..=16_384).contains(&count("actions"))
            || count("actions") != count("cost")
            || count("queue") != 0
        {
            return Err("Invalid or oversized spatial menu".into());
        }
        let b = Board::deserialize(board).map_err(|e| e.to_string())?;
        b.check()?;
        let [h, w] = b.shape;
        let z = self.first.convolve(&b.raster(), h, w);
        let cells = self.second.convolve(&z, h.div_ceil(2), w.div_ceil(2));
        let (world, units) = self.entities(&b, &cells);
        let mut actors: Vec<Group> = (0..units.len()).map(|_| Group::default()).collect();
        let mut targets: Vec<Group> = (0..units.len()).map(|_| Group::default()).collect();
        let mut moves = vec![0usize; units.len()];
        let mut menu = Group::default();
        let mut edges = Vec::with_capacity(b.actions.len());
        let mut state = [0.; 153];
        state[..48].copy_from_slice(&world);
        // No pending queue in a regular phase. The queue embedding, free
        // flag and log(1 + waiting) are all zero.
        state[145] = f32::from(b.vehicle_skills);
        state[146] = f32::from(b.maneuver_after_shot);
        for (&[kind, a, t, x, y], &cost) in b.actions.iter().zip(&b.cost) {
            let (a, t, kind) = (a as usize, t as usize, kind as usize);
            let mut feature = [0.; 127];
            feature[..48].copy_from_slice(&units[a]);
            feature[48..96].copy_from_slice(&units[t]);
            if kind >= 2 {
                let cell = y as usize / 4 * w.div_ceil(4) + x as usize / 4;
                feature[96..112].copy_from_slice(&cells[cell]);
                let (x, y) = (x as f32, y as f32);
                feature[120] = x / w as f32;
                feature[121] = y / h as f32;
                feature[122] = (x - b.units[a - 1][0]) / 24.;
                feature[123] = (y - b.units[a - 1][1]) / 24.;
                if kind >= 3 {
                    feature[124] = (b.units[t - 1][0] - x) / 24.;
                    feature[125] = (b.units[t - 1][1] - y) / 24.;
                } else {
                    moves[a] += 1;
                }
            }
            feature[112..120].copy_from_slice(&self.kind[kind]);
            feature[126] = cost as f32;
            state[148 + kind] = 1.;
            let edge = self.edge.apply(&feature).map(gelu);
            if a != 0 {
                actors[a].push(&edge);
            }
            if t != 0 {
                targets[t].push(&edge);
            }
            menu.push(&edge);
            edges.push(edge);
        }
        state[96..144].copy_from_slice(&menu.mean());
        let context = self.board.apply(&state).map(gelu);
        let mut stars = self.stars.apply(&self.value.apply(&context).map(gelu));
        softmax(&mut stars);

        let movers = moves.iter().filter(|&&n| n > 0).count();
        let victims = targets.iter().filter(|g| g.count > 0).count();
        let mut logits = Vec::with_capacity(edges.len());
        for (edge, &[kind, a, t, _, _]) in edges.iter().zip(&b.actions) {
            let (a, t) = (a as usize, t as usize);
            let mut joint = [0.; 192];
            joint[..48].copy_from_slice(&context);
            joint[48..96].copy_from_slice(edge);
            joint[96..144].copy_from_slice(&actors[a].mean());
            joint[144..].copy_from_slice(&targets[t].mean());
            // balance_orders=True. Count cells per mover or shots per target,
            // then normalize the number of available choices in that family.
            let multiplicity = match kind {
                2 => moves[a] * movers,
                3 | 4 => targets[t].count * victims,
                _ => 1,
            };
            let hidden = self.policy.apply(&joint).map(gelu);
            logits.push(self.logit.apply(&hidden)[0] - (multiplicity as f32).ln());
        }
        softmax(&mut logits);
        if !stars.iter().chain(&logits).all(|x| x.is_finite()) {
            return Err("Non-finite spatial attack prediction".into());
        }
        Ok((
            logits.into_iter().map(f64::from).collect(),
            stars.map(f64::from),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Synthetic public observation. Odd dimensions exercise both padded
    // convolutions. Includes a dead slot and an off-board live object.
    fn board() -> Value {
        json!({
            "schema": "raid-attack-phase-v1", "side":"attack", "phase":"regular",
            "energy":1, "active":0, "queue":[], "vehicle_skills":true, "maneuver_after_shot":true,
            "shape":[5,7], "terrain":"01200100111002012001001110020120010",
            "globals":[1,0.0125,0.33333334,0.4,0.3,-1,0.33,0.67,1],
            "units":[
                [0,0,0.25,0.25,0.5,0.75,0.5,0.625,0.375,0.5,0,1,1,0,0,0,1],
                [1,2,0.25,0.25,0.75,0.75,0.5,0.625,0.25,0.5,1,1,1,0,0,0,1],
                [4,3,0.25,0.25,0.8,1,0.75,0.375,0.5,0.5,1,0,0,1,0,0,1],
                [5,4,0.5,0.5,1.25,1.5,0,0,0,0,0,0,0,0,1,1,1],
                [2,1,0.25,0.25,0,1,0.5,0.5,0.5,0.5,0,0,0,1,0,0,0],
                [-1,4,1,1,0.8,1,0.5,0.5,0.5,0.5,1,0,0,1,0,0,1]
            ],
            "mechanics":[[0,3,0,0],[0,2,1,0],[3,4,0,1],[0,0,0,0],[0,4,0,0],[0,4,0,0]],
            "actions":[[0,0,0,-1,-1],[1,0,0,-1,-1],[2,1,0,1,1],[2,1,0,6,4],
                       [2,2,0,5,0],[3,2,3,4,3],[4,1,3,2,1],[4,1,4,2,2]],
            "cost":[1,0,1,1,1,1,1,1]
        })
    }

    #[test]
    fn spatial707_matches_pytorch_policy_and_stars() {
        let model = Spatial707::load().unwrap();
        let (p, v) = model.predict(&board()).unwrap();
        // Full ContinuationAttack from training.pt, epoch 707, single CPU board.
        let prior = [
            0.000261998,
            0.008446224,
            0.234684169,
            0.139253899,
            0.485191524,
            0.120615080,
            0.002794142,
            0.008752991,
        ];
        let value = [0.010105922, 0.080853753, 0.184874266, 0.724166095];
        assert_eq!(p.len(), prior.len());
        for (x, y) in p.into_iter().chain(v).zip(prior.into_iter().chain(value)) {
            assert!((x - y).abs() < 2e-5, "actual {x} expected {y}");
        }
    }

    #[test]
    fn spatial707_preserves_menu_indices_and_masks_dead_slots() {
        let model = Spatial707::load().unwrap();
        let mut b = board();
        let (mut p, v) = model.predict(&b).unwrap();
        b["units"][4][0] = json!(100);
        assert_eq!(model.predict(&b).unwrap(), (p.clone(), v));
        b["actions"].as_array_mut().unwrap().reverse();
        b["cost"].as_array_mut().unwrap().reverse();
        p.reverse();
        let (s, t) = model.predict(&b).unwrap();
        assert_eq!(s.len(), p.len());
        for (x, y) in p.into_iter().chain(v).zip(s.into_iter().chain(t)) {
            assert!((x - y).abs() < 2e-5);
        }
    }

    #[test]
    fn spatial707_rejects_bad_weights_and_out_of_contract_inputs() {
        let mut bytes = WEIGHTS.to_vec();
        bytes[127] ^= 1;
        assert!(Spatial707::decode(&bytes).is_err());
        let model = Spatial707::load().unwrap();
        for (key, value) in [
            ("energy", json!(3)),
            ("queue", json!([2])),
            ("side", json!("defence")),
            ("shape", json!([5, 8])),
            ("phase", json!("maneuver")),
            ("terrain", json!("")),
            ("schema", json!("v0")),
            ("cost", json!([])),
            ("actions", json!([])),
        ] {
            let mut b = board();
            b[key] = value;
            assert!(model.predict(&b).is_err(), "{key}");
        }
        for order in [
            [3, 1, 5, 4, 3],
            [3, 1, 99, 4, 3],
            [3, -1, 3, 4, 3],
            [2, 2, 0, 7, 0],
        ] {
            let mut b = board();
            b["actions"][5] = json!(order);
            assert!(model.predict(&b).is_err());
        }
    }
}
