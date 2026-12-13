//! Optional native experiment. Rank completed defence actions by the expected
//! star payout under an ensemble of frozen spatial value networks.
use super::*;

const INPUTS: usize = 187;
const GLOBALS: usize = 9;
const HIDDEN: usize = 64;
const SECOND: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Network {
    w: Vec<f64>,
    b: Vec<f64>,
    w1: Vec<f64>,
    b1: Vec<f64>,
    w2: Vec<f64>,
    b2: Vec<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ensemble {
    format: SpatialFormat,
    networks: Vec<Network>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
enum SpatialFormat {
    #[serde(rename = "warzone-spatial-choice-v1")]
    Legacy,
    #[serde(rename = "warzone-spatial-choice-v2")]
    Centered,
}

impl SpatialFormat {
    fn distance(self, unit: &[f32; 17], hq: &[f32; 17]) -> f32 {
        let gap = |axis: usize| {
            let width = 4. * hq[axis + 2];
            match self {
                // Older weights learned from two top-left coordinates.
                Self::Legacy => (hq[axis] - unit[axis] - (4. * unit[axis + 2] - 1.))
                    .max(unit[axis] - hq[axis] - (width - 1.)),
                Self::Centered => {
                    // Unit::distance_to measures from the actor's cell to
                    // the target's occupied rectangle, including even sizes.
                    let left = hq[axis] - (width / 2.).floor();
                    (left - unit[axis])
                        .max(unit[axis] - (left + width - 1.))
                        .max(0.)
                }
            }
        };
        gap(0).max(gap(1))
    }
}

#[derive(Debug)]
pub(super) struct SpatialChoice {
    model: Ensemble,
    start: i32,
    through: i32,
    margin: f64,
}

fn linear<const N: usize>(x: &[f64], w: &[f64], b: &[f64]) -> [f64; N] {
    let mut result = [0.; N];
    result.copy_from_slice(b);
    for (&value, row) in x.iter().zip(w.chunks_exact(N)) {
        if value != 0. {
            for (dest, weight) in result.iter_mut().zip(row) {
                *dest += value * *weight;
            }
        }
    }
    result
}

impl Network {
    fn valid(&self) -> bool {
        [
            (&self.w, INPUTS * HIDDEN),
            (&self.b, HIDDEN),
            (&self.w1, HIDDEN * SECOND),
            (&self.b1, SECOND),
            (&self.w2, SECOND * 4),
            (&self.b2, 4),
        ]
        .into_iter()
        .all(|(entries, len)| entries.len() == len && entries.iter().all(|x| x.is_finite()))
    }

    fn expected(&self, x: &[f64; INPUTS]) -> f64 {
        let first = linear::<HIDDEN>(x, &self.w, &self.b).map(|v| v.max(0.));
        let next = linear::<SECOND>(&first, &self.w1, &self.b1).map(|v| v.max(0.));
        let logits = linear::<4>(&next, &self.w2, &self.b2);
        let peak = logits.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let p = logits.map(|v| (v - peak).exp());
        (p[1] + 2. * p[2] + 3. * p[3]) / p.iter().sum::<f64>()
    }
}

fn add(values: &mut [f64], fields: &[f32]) {
    for (x, v) in values.iter_mut().zip(fields) {
        *x += f64::from(*v);
    }
}

// Encoding matches the BoardTeacherInput features used to train the checkpoint.
// Keep the original HQ footprint as the anchor even after its HP reaches zero.
fn encode(
    format: SpatialFormat,
    globals: &[f32; GLOBALS],
    units: &[[f32; 17]],
) -> Option<[f64; INPUTS]> {
    let mut anchors = units.iter().filter(|row| row[15] > 0.);
    let hq = anchors.next()?;
    if anchors.next().is_some() {
        return None;
    }
    let mut x = [0.; INPUTS];
    add(&mut x, globals);
    for u in units {
        if u[16] <= 0. {
            continue;
        }
        let role = if u[12] > 0. {
            0
        } else if u[13] > 0. {
            1
        } else if u[15] > 0. {
            3
        } else if u[14] > 0. {
            2
        } else {
            continue;
        };
        if u[5] <= 0. {
            return None;
        }
        let ratio = u[4] / u[5];
        let effective = u[6] * ratio;
        add(
            &mut x[GLOBALS + 12 * role..],
            &[
                1.,
                u[4],
                u[5],
                u[6],
                u[7],
                u[8],
                u[10],
                u[11],
                ratio,
                effective,
                u[6] * u[7],
                u[2] * u[3],
            ],
        );
        if role >= 3 {
            continue;
        }
        let distance = format.distance(u, hq);
        let ring = [1., 3., 5., 8., 12.].partition_point(|&v| v < distance);
        let offset = GLOBALS + 48 + (role * 6 + ring) * 5;
        add(&mut x[offset..], &[1., u[4], u[6], u[7], effective]);
        if role < 2 {
            let turns = (distance - 8. * u[7]).max(0.) / (8. * u[8]).max(1.);
            let bucket = [0., 1., 2., 4.].partition_point(|&v| v < turns);
            let start = GLOBALS + 48 + 90 + (role * 5 + bucket) * 4;
            add(&mut x[start..], &[1., u[4], u[6], effective]);
        }
    }
    Some(x)
}

impl SpatialChoice {
    pub(super) fn active(&self, energy: i32) -> bool {
        (self.start..=self.through).contains(&energy)
    }
    pub(super) fn score(&self, c: &Config, after: &Battle) -> Result<f64, String> {
        if let Some(payout) = raid_official_payout(c, after) {
            return Ok(f64::from(payout.stars));
        }
        let board = board_teacher_input(c, after, SelfPlaySide::Attack, []);
        let x = encode(self.model.format, &board.globals, &board.units)
            .ok_or("Spatial choice needs one HQ and valid HP")?;
        let stars = self
            .model
            .networks
            .iter()
            .map(|n| n.expected(&x))
            .sum::<f64>()
            / self.model.networks.len() as f64;
        if !stars.is_finite() {
            return Err("Invalid spatial prediction".into());
        }
        Ok(stars)
    }

    pub(super) fn improves(&self, candidate: f64, original: f64) -> bool {
        original - candidate > self.margin
    }
}

impl RaidSiegeModel {
    pub fn use_lab_spatial_choice(
        &mut self,
        data: &[u8],
        start: i32,
        through: i32,
        margin: f64,
    ) -> Result<(), String> {
        if start < 1 || start > through || !(0.0..=3.0).contains(&margin) {
            return Err(
                "Spatial choice needs a positive reply window and a star margin in [0,3]".into(),
            );
        }
        let model: Ensemble = serde_json::from_slice(data).map_err(|e| e.to_string())?;
        if !(1..=4).contains(&model.networks.len()) || !model.networks.iter().all(Network::valid) {
            return Err("Invalid spatial choice checkpoint".into());
        }
        self.lab_spatial_choice = Some(SpatialChoice {
            model,
            start,
            through,
            margin,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_bins_anchor_even_after_the_headquarters_is_lost() {
        let mut hq = [0f32; 17];
        hq[0] = 8.;
        hq[2] = 0.75;
        hq[3] = 0.5;
        hq[15] = 1.;
        let mut unit = [0f32; 17];
        unit[..9].copy_from_slice(&[13., 0., 0.25, 0.25, 0.125, 0.25, 0.5, 0.125, 0.25]);
        unit[12] = 1.;
        unit[16] = 1.;
        let x = encode(SpatialFormat::Legacy, &[0.; GLOBALS], &[unit, hq]).unwrap();
        assert_eq!(x[GLOBALS + 1], 0.125);
        assert_eq!(x[GLOBALS + 9], 0.25);
        // Three cells to the footprint, one movement after range.
        assert_eq!(x[GLOBALS + 48 + 5], 1.);
        assert_eq!(x[GLOBALS + 48 + 90 + 4 + 2], 0.5);
        assert_eq!(
            encode(SpatialFormat::Legacy, &[0.; GLOBALS], &[hq, unit]).unwrap(),
            x
        );
        assert!(encode(SpatialFormat::Legacy, &[0.; GLOBALS], &[unit]).is_none());
        assert!(encode(SpatialFormat::Legacy, &[0.; GLOBALS], &[unit, hq, hq]).is_none());
    }

    #[test]
    fn centered_distance_uses_the_actor_cell_and_both_hq_edges() {
        let mut hq = [0.; 17];
        hq[..4].copy_from_slice(&[10., 8., 1., 0.75]);
        let mut actor = [0.; 17];
        // Occupied x cells 8..=11 and y cells 7..=9.
        for (x, y, expected) in [(7., 8., 1.), (12., 8., 1.), (8., 9., 0.), (13., 4., 3.)] {
            for size in [0.25, 1.] {
                actor[..4].copy_from_slice(&[x, y, size, size]);
                assert_eq!(SpatialFormat::Centered.distance(&actor, &hq), expected);
            }
        }
        actor[..4].copy_from_slice(&[14., 8., 0.25, 0.25]);
        assert_eq!(SpatialFormat::Centered.distance(&actor, &hq), 3.);
        assert_eq!(SpatialFormat::Legacy.distance(&actor, &hq), 1.);
    }

    #[test]
    fn spatial_checkpoint_rejects_bad_shapes_and_stabilizes_logits() {
        let mut model = Network {
            w: vec![0.; INPUTS * HIDDEN],
            b: vec![0.; HIDDEN],
            w1: vec![0.; HIDDEN * SECOND],
            b1: vec![0.; SECOND],
            w2: vec![0.; SECOND * 4],
            b2: vec![900.; 4],
        };
        assert!(model.valid());
        assert_eq!(model.expected(&[0.; INPUTS]), 1.5);
        model.b[0] = f64::NAN;
        assert!(!model.valid());
        model.b[0] = 0.;
        model.w.pop();
        assert!(!model.valid());
    }

    #[test]
    #[ignore = "Needs local frozen spatial checkpoint and reference frames"]
    fn spatial_numpy_parity() {
        let dir = std::path::PathBuf::from(std::env::var_os("WARZONE_SPATIAL_PARITY").unwrap());
        let model: Ensemble =
            serde_json::from_slice(&std::fs::read(dir.join("spatial-choice.json")).unwrap())
                .unwrap();
        assert_eq!(model.networks.len(), 3);
        assert!(model.networks.iter().all(Network::valid));
        #[derive(Deserialize)]
        struct Example {
            globals: [f32; GLOBALS],
            units: Vec<[f32; 17]>,
            features: Vec<f64>,
            expected: f64,
        }
        let frames: Vec<Example> =
            serde_json::from_slice(&std::fs::read(dir.join("parity.json")).unwrap()).unwrap();
        assert!(!frames.is_empty());
        let mut max_error = 0.0f64;
        for frame in &frames {
            let x = encode(model.format, &frame.globals, &frame.units).unwrap();
            assert_eq!(frame.features.len(), INPUTS);
            assert!(
                x.iter()
                    .zip(&frame.features)
                    .all(|(a, b)| (a - b).abs() < 1e-5)
            );
            let expected = model.networks.iter().map(|n| n.expected(&x)).sum::<f64>() / 3.;
            max_error = max_error.max((frame.expected - expected).abs());
        }
        println!("{} frames, maximum star error {max_error}", frames.len());
        assert!(max_error < 1e-5);
    }
}
