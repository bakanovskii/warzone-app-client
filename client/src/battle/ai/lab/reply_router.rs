// Offline tournament only. The inputs describe the current board and observed
// attacker orders. A checkpoint never receives the opponent's pilot or label.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RaidReplyWeights {
    format: String,
    start: i32,
    interval: i32,
    center: Vec<f64>,
    scale: Vec<f64>,
    hidden: Option<RaidCourseLayer>,
    weights: Vec<Vec<f64>>,
    bias: Vec<f64>,
    #[serde(default)]
    payoffs: Vec<Vec<f64>>,
    #[serde(default)]
    capture: bool,
}

impl RaidReplyWeights {
    fn valid(&self, experts: usize) -> bool {
        let width = RAID_COURSE_FEATURES + RAID_PRESSURE_FEATURES;
        let outputs = self.bias.len();
        let finite = |x: &f64| x.is_finite() && x.abs() <= 1e6;
        let features = match (self.format.as_str(), &self.hidden) {
            ("warzone-lab-reply-router-v1", None) => width,
            ("warzone-lab-reply-router-v2", Some(hidden)) => {
                let units = hidden.bias.len();
                if !(1..=128).contains(&units) || !hidden.valid(width, units) {
                    return false;
                }
                units
            }
            _ => return false,
        };
        (1..=8).contains(&experts)
            && (1..=32).contains(&self.start)
            && (0..=640).contains(&self.interval)
            && self.center.len() == width
            && self.scale.len() == width
            && self.scale.iter().all(|&x| x >= 1e-6)
            && self
                .center
                .iter()
                .chain(&self.scale)
                .chain(&self.bias)
                .all(finite)
            && (1..=32).contains(&outputs)
            && self.weights.len() == outputs
            && self
                .weights
                .iter()
                .all(|w| w.len() == features && w.iter().all(finite))
            && if self.payoffs.is_empty() {
                outputs == experts
            } else {
                self.payoffs.len() == experts
                    && self
                        .payoffs
                        .iter()
                        .all(|w| w.len() == outputs && w.iter().all(finite))
            }
    }

    fn review(&self, energy: i32) -> bool {
        energy == self.start
            || energy > self.start
                && self.interval > 0
                && (energy - self.start) % self.interval == 0
    }

    fn choose(&self, inputs: &[f64]) -> Result<usize, String> {
        if inputs.len() != self.center.len() || !inputs.iter().all(|x| x.is_finite()) {
            return Err("Invalid observed reply features".into());
        }
        let x: Vec<_> = inputs
            .iter()
            .zip(&self.center)
            .zip(&self.scale)
            .map(|((&v, &m), &s)| ((v - m) / s).clamp(-5., 5.))
            .collect();
        let x = if let Some(hidden) = &self.hidden {
            hidden.forward(&x).into_iter().map(|v| v.max(0.)).collect()
        } else {
            x
        };
        let dot = |w: &[f64], v: &[f64]| w.iter().zip(v).map(|(a, b)| a * b).sum::<f64>();
        let mut scores: Vec<_> = self
            .weights
            .iter()
            .zip(&self.bias)
            .map(|(w, b)| dot(w, &x) + b)
            .collect();
        if !self.payoffs.is_empty() {
            let max = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            // The common softmax denominator does not affect the argmax.
            let mass: Vec<_> = scores.iter().map(|s| (s - max).exp()).collect();
            scores = self.payoffs.iter().map(|w| dot(w, &mass)).collect();
        }
        let mut best = 0;
        for i in 1..scores.len() {
            if scores[i] > scores[best] {
                best = i;
            }
        }
        Ok(best)
    }
}

#[derive(Debug)]
struct RaidReplyRouter {
    rule: RaidReplyWeights,
    donors: Vec<std::sync::Arc<RaidSiegeModel>>,
}

impl RaidSiegeModel {
    pub fn use_lab_reply_router(
        &mut self,
        weights: &[u8],
        mut donors: Vec<std::sync::Arc<RaidSiegeModel>>,
    ) -> Result<(), String> {
        let rule: RaidReplyWeights = serde_json::from_slice(weights).map_err(|e| e.to_string())?;
        if donors.is_empty()
            || !rule.valid(donors.len() + 1)
            || self.lab_reply_router.is_some()
            || self.lab_course.is_some()
            || !self.lab_course_schedule.is_empty()
            || self.lab_course_selector.is_some()
            || self.lab_paired_teacher.is_some()
            || self.lab_sampling.is_some()
        {
            return Err("Invalid reply router or incompatible laboratory controls".into());
        }
        for donor in &mut donors {
            let model = std::sync::Arc::get_mut(donor).ok_or("Reply donor is already shared")?;
            if model.lab_resolved_history != self.lab_resolved_history
                || model.lab_reply_router.is_some()
                || model.lab_course.is_some()
                || model.lab_course_selector.is_some()
                || !model.lab_course_schedule.is_empty()
                || model.lab_paired_teacher.is_some()
            {
                return Err("Reply donors need compatible history and no nested controller".into());
            }
            model.record_lab_pressure_history();
        }
        self.record_lab_pressure_history();
        self.lab_reply_router = Some(RaidReplyRouter { rule, donors });
        Ok(())
    }
}

#[cfg(test)]
mod reply_router_tests {
    use super::*;
    fn rule() -> RaidReplyWeights {
        RaidReplyWeights {
            format: "warzone-lab-reply-router-v1".into(),
            start: 4,
            interval: 2,
            capture: false,
            hidden: None,
            center: vec![0.; 119],
            scale: vec![1.; 119],
            weights: vec![vec![0.; 119]; 2],
            bias: vec![0.; 2],
            payoffs: Vec::new(),
        }
    }

    #[test]
    fn interval_zero_freezes_the_fourth_decision() {
        let mut r = rule();
        assert_eq!(
            (1..=9).filter(|&i| r.review(i)).collect::<Vec<_>>(),
            vec![4, 6, 8]
        );
        r.interval = 0;
        assert_eq!(
            (1..=9).filter(|&i| r.review(i)).collect::<Vec<_>>(),
            vec![4]
        );
    }

    #[test]
    fn identical_scores_keep_the_base_and_bad_widths_fail() {
        let mut r = rule();
        assert!(r.valid(2));
        assert_eq!(r.choose(&[0.; 119]).unwrap(), 0);
        assert!(r.choose(&[0.; 103]).is_err());
        assert!(r.choose(&[f64::NAN; 119]).is_err());
        r.scale[4] = 0.;
        assert!(!r.valid(2));
        r.scale[4] = 1.;
        r.weights[1].pop();
        assert!(!r.valid(2));
    }

    #[test]
    fn hidden_router_checks_format_and_applies_relu_before_expert_choice() {
        let mut r = rule();
        r.hidden = Some(RaidCourseLayer {
            weights: vec![vec![0.; 119]],
            bias: vec![0.],
        });
        r.hidden.as_mut().unwrap().weights[0][103] = 1.;
        r.weights = vec![vec![0.], vec![1.]];
        r.bias = vec![0., 0.1];
        assert!(!r.valid(2));
        r.format = "warzone-lab-reply-router-v2".into();
        assert!(r.valid(2));
        let mut x = [0.; 119];
        x[103] = -1.;
        assert_eq!(r.choose(&x).unwrap(), 1);
        r.bias[1] = -0.5;
        assert_eq!(r.choose(&x).unwrap(), 0);
        x[103] = 1.;
        assert_eq!(r.choose(&x).unwrap(), 1);
        r.hidden.as_mut().unwrap().weights[0].pop();
        assert!(!r.valid(2));
        r.hidden = None;
        assert!(!r.valid(2));
    }

    #[test]
    fn mixes_specialist_gains_over_visible_pressure() {
        let mut r = rule();
        r.weights[0][103] = 1.;
        r.payoffs = vec![vec![0., 0.], vec![1., -2.], vec![-2., 1.]];
        assert!(r.valid(3));
        assert!(!r.valid(2));
        let mut x = [0.; 119];
        assert_eq!(r.choose(&x).unwrap(), 0);
        x[103] = 1.;
        assert_eq!(r.choose(&x).unwrap(), 1);
        x[103] = -1.;
        assert_eq!(r.choose(&x).unwrap(), 2);
    }
}
