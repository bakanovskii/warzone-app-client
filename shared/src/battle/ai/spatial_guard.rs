//! Frozen opening policy for siege-spatial-g15-v1. Mirrors raid_spatial.py.
//! Graph nodes are the 100 grid cells. Edges and diagonals pool separately.
use super::{BoardTeacherInput, spatial707::gelu};
use serde::Deserialize;

const SIDE: usize = 10;
const CELLS: usize = SIDE * SIDE;
type Hidden = [f32; 32];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layer {
    w: Vec<f32>,
    b: Vec<f32>,
}

impl Layer {
    fn valid(&self, inputs: usize, outputs: usize) -> bool {
        self.w.len() == inputs * outputs
            && self.b.len() == outputs
            && self.w.iter().chain(&self.b).all(|x| x.is_finite())
    }

    fn linear<const N: usize>(&self, input: &[f32]) -> [f32; N] {
        debug_assert_eq!(input.len() * N, self.w.len());
        let mut y = [0.; N];
        y.copy_from_slice(&self.b);
        for (&x, w) in input.iter().zip(self.w.chunks_exact(N)) {
            for (dest, &weight) in y.iter_mut().zip(w) {
                *dest += x * weight;
            }
        }
        y
    }

    fn normalize(&self, x: &mut [f32]) {
        let mean = x.iter().sum::<f32>() / x.len() as f32;
        let var = x.iter().map(|&v| (v - mean) * (v - mean)).sum::<f32>() / x.len() as f32;
        let scale = (var + 1e-5).sqrt().recip();
        for ((value, &w), &b) in x.iter_mut().zip(&self.w).zip(&self.b) {
            *value = (*value - mean) * scale * w + b;
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    norm: Layer,
    first: Layer,
    second: Layer,
}

impl Step {
    fn update(&self, grid: &[Hidden], index: usize) -> Hidden {
        let mut data = [0.; 96];
        data[..32].copy_from_slice(&grid[index]);
        let x = index % SIDE;
        let y = index / SIDE;
        let mut counts = [0u8; 2];
        for j in y.saturating_sub(1)..=(y + 1).min(SIDE - 1) {
            for i in x.saturating_sub(1)..=(x + 1).min(SIDE - 1) {
                if i == x && j == y {
                    continue;
                }
                let diagonal = usize::from(i != x && j != y);
                counts[diagonal] += 1;
                let start = 32 * (1 + diagonal);
                for (sum, &v) in data[start..start + 32].iter_mut().zip(&grid[j * SIDE + i]) {
                    *sum += v;
                }
            }
        }
        for (row, n) in data[32..].chunks_exact_mut(32).zip(counts) {
            for v in row {
                *v /= f32::from(n);
            }
        }
        self.norm.normalize(&mut data);
        let mut y = self
            .second
            .linear::<32>(&self.first.linear::<32>(&data).map(gelu));
        for (val, &skip) in y.iter_mut().zip(&grid[index]) {
            *val += skip
        }
        y
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    format: String,
    project: Layer,
    steps: [Step; 2],
    norm: Layer,
    context: Layer,
    unit: Layer,
    kind: [[f32; 8]; 5],
    score: Layer,
    output: Layer,
}

fn tile(x: i32, y: i32, w: usize, h: usize) -> usize {
    let bin = |p: i32, n: usize| (p.max(0) as usize * SIDE / n).min(SIDE - 1);
    bin(y, h) * SIDE + bin(x, w)
}

impl Policy {
    pub(super) fn load(data: &[u8]) -> Result<Self, String> {
        let p: Self = serde_json::from_slice(data).map_err(|e| e.to_string())?;
        if p.format != "warzone-siege-grid-gnn-v1"
            || !p.project.valid(23, 32)
            || !p
                .steps
                .iter()
                .all(|s| s.norm.valid(1, 96) && s.first.valid(96, 32) && s.second.valid(32, 32))
            || !p.norm.valid(1, 32)
            || !p.context.valid(41, 32)
            || !p.unit.valid(81, 32)
            || !p.kind.iter().flatten().all(|x| x.is_finite())
            || !p.score.valid(106, 32)
            || !p.output.valid(32, 1)
        {
            return Err("Invalid spatial defence weights".into());
        }
        Ok(p)
    }

    pub(super) fn priors(&self, board: &BoardTeacherInput) -> Result<Vec<f64>, String> {
        let [height, width] = board.shape;
        if !(1..=512).contains(&height)
            || !(1..=512).contains(&width)
            || board.globals[0] != 0.
            || !board.globals.iter().all(|v| v.is_finite())
            || !board.units.iter().flatten().all(|v| v.is_finite())
            || board.terrain.len() != (height * width) as usize
        {
            return Err("Invalid spatial defence board".into());
        }
        if board.actions.is_empty() {
            return Ok(vec![]);
        }
        let (w, h) = (width as usize, height as usize);
        let mut features = vec![[0f32; 23]; CELLS];
        for (i, t) in board.terrain.bytes().enumerate() {
            if !(b'0'..=b'2').contains(&t) {
                return Err("Invalid defence terrain".into());
            }
            features[tile((i % w) as i32, (i / w) as i32, w, h)][2 + usize::from(t - b'0')] += 1.;
        }
        // Keep the native slots including dead units. Slot zero is the absent actor/target.
        let mut people = Vec::with_capacity(board.units.len());
        for &u in &board.units {
            let (x, y) = (u[0], u[1]);
            if u[16] <= 0. || u[4] <= 0. || x < 0. || y < 0. || x >= w as f32 || y >= h as f32 {
                people.push(None);
                continue;
            }
            let cell = tile(x as i32, y as i32, w, h);
            let mut row = u;
            row[0] /= w as f32;
            row[1] /= h as f32;
            for (sum, v) in features[cell][6..].iter_mut().zip(row) {
                *sum += v;
            }
            people.push(Some((row, cell)));
        }
        for (i, row) in features.iter_mut().enumerate() {
            row[0] = ((i % SIDE) as f32 + 0.5) / SIDE as f32;
            row[1] = ((i / SIDE) as f32 + 0.5) / SIDE as f32;
            let terrain = row[2..5].iter().sum::<f32>().max(1.);
            for t in &mut row[2..5] {
                *t /= terrain;
            }
            let n = row[22];
            row[5] = n.ln_1p();
            for value in &mut row[6..] {
                *value /= n.max(1.);
            }
        }
        let mut grid: Vec<Hidden> = features.iter().map(|x| self.project.linear(x)).collect();
        for step in &self.steps {
            grid = (0..CELLS).map(|i| step.update(&grid, i)).collect();
        }
        let mut global = [0.; 41];
        for cell in &mut grid {
            self.norm.normalize(cell);
            for (sum, &value) in global.iter_mut().zip(cell.iter()) {
                *sum += value;
            }
        }
        for v in &mut global[..32] {
            *v /= CELLS as f32
        }
        global[32..].copy_from_slice(&board.globals);
        let context = self.context.linear::<32>(&global).map(gelu);
        let mut units = Vec::with_capacity(people.len() + 1);
        units.push([0f32; 32]);
        for &person in &people {
            let Some((u, cell)) = person else {
                units.push([0.; 32]);
                continue;
            };
            let mut input = [0.; 81];
            input[..17].copy_from_slice(&u);
            input[17..49].copy_from_slice(&grid[cell]);
            input[49..].copy_from_slice(&context);
            units.push(self.unit.linear::<32>(&input).map(|x| gelu(x) * u[16]));
        }
        let mut logits = Vec::with_capacity(board.actions.len());
        for &[kind, a, b, x, y] in &board.actions {
            if !(0..=4).contains(&kind)
                || (kind >= 2) != (a > 0)
                || (kind >= 3) != (b > 0)
                || a as usize >= units.len()
                || b as usize >= units.len()
                || a > 0 && people[a as usize - 1].is_none()
                || b > 0 && people[b as usize - 1].is_none()
            {
                return Err("Invalid spatial defence action".into());
            }
            let mut input = [0.; 106];
            input[..8].copy_from_slice(&self.kind[kind as usize]);
            input[8..40].copy_from_slice(&units[a as usize]);
            input[40..72].copy_from_slice(&units[b as usize]);
            if kind >= 2 {
                input[72..104].copy_from_slice(&grid[tile(x, y, w, h)]);
            }
            input[104] = x.max(0) as f32 / w as f32;
            input[105] = y.max(0) as f32 / h as f32;
            logits.push(f64::from(
                self.output
                    .linear::<1>(&self.score.linear::<32>(&input).map(gelu))[0],
            ));
        }
        let peak = logits.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        for x in &mut logits {
            *x = (*x - peak).exp();
        }
        let total = logits.iter().sum::<f64>();
        if !total.is_finite() || total <= 0. {
            return Err("Non-finite spatial defence scores".into());
        }
        for x in &mut logits {
            *x /= total;
        }
        Ok(logits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WEIGHTS: &[u8] =
        include_bytes!("../../../../server/models/siege-spatial-g15-v1/policy.json");

    fn board() -> BoardTeacherInput {
        BoardTeacherInput {
            shape: [12, 13],
            terrain: "012".repeat(52),
            globals: [0.; 9],
            units: vec![
                [
                    1., 2., 0.25, 0.25, 0.5, 1., 0.75, 0.5, 0.5, 0., 0., 0., 0., 1., 1., 0., 1.,
                ],
                [
                    4., 5., 0.25, 0.25, 1., 1., 0.25, 0.5, 0.5, 0., 0., 0., 1., 0., 0., 0., 1.,
                ],
                [
                    3., 3., 0.25, 0.25, 0., 1., 0.25, 0.5, 0.5, 0., 0., 0., 1., 0., 0., 0., 0.,
                ],
            ],
            actions: vec![
                [0, 0, 0, -1, -1],
                [3, 1, 2, 4, 5],
                [2, 1, 0, 3, 4],
                [4, 1, 2, 2, 3],
            ],
        }
    }

    #[test]
    fn spatial_guard_matches_pytorch_and_respects_unit_and_menu_slots() {
        let model = Policy::load(WEIGHTS).unwrap();
        let mut b = board();
        // raid_spatial.recommend, gnn-7-1701.pt, on the same synthetic frame.
        let mut reference = [0.00035008791, 0.94201177359, 0.01688653789, 0.04075164720];
        for _ in 0..2 {
            let priors = model.priors(&b).unwrap();
            assert_eq!(priors.len(), reference.len());
            assert!((priors.iter().sum::<f64>() - 1.).abs() < 1e-10);
            for (p, target) in priors.iter().zip(reference) {
                assert!((*p - target).abs() < 2e-6, "got {p}, expected {target}");
            }
            b.units[2][0] = 100.;
            b.actions.reverse();
            reference.reverse();
        }
    }

    #[test]
    fn spatial_guard_rejects_bad_shapes_and_masked_action_slots() {
        let mut params: serde_json::Value = serde_json::from_slice(WEIGHTS).unwrap();
        params["unit"]["b"].as_array_mut().unwrap().pop();
        assert!(Policy::load(&serde_json::to_vec(&params).unwrap()).is_err());
        let model = Policy::load(WEIGHTS).unwrap();
        let mut b = board();
        b.shape[0] = 13;
        assert!(model.priors(&b).is_err());
        for action in [
            [2, 0, 0, 0, 0],
            [3, 1, 3, 3, 3],
            [3, 1, 4, 3, 3],
            [3, -1, 2, 3, 3],
            [5, 1, 2, 3, 3],
        ] {
            let mut b = board();
            b.actions[1] = action;
            assert!(model.priors(&b).is_err());
        }
    }
}
