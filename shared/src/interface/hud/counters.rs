//! Presentation-only counters for the OK panel. Read the visible totals after
//! reward flight holds, never the wallet used for validation or purchases.
use super::Values;

#[derive(Default, Clone, Copy)]
struct Tween {
    from: f64,
    to: i64,
    start: f64,
}

impl Tween {
    fn sample(&mut self, now: f64, target: i64, reset: bool) -> i64 {
        // TextTweenner uses the one-second TweenLite quadratic ease-out.
        // Retarget from the *current* value if the next piece arrives early.
        let t = (now - self.start).clamp(0., 1.);
        let value = self.to as f64 + (self.from - self.to as f64) * (1. - t).powi(2);
        if reset || target != self.to {
            self.from = if reset { target as f64 } else { value };
            self.to = target;
            self.start = now;
            return self.from.round() as i64;
        }
        value.round() as i64
    }
}

#[derive(Default)]
pub struct Counters {
    slots: [Tween; 8],
    last: Option<f64>,
    level: i64,
}
impl Counters {
    pub fn update(&mut self, v: &mut Values, now: f64) {
        let reset = self
            .last
            .replace(now)
            .is_none_or(|last| now < last || now - last > 2.);
        let number = |name: &str| {
            v.texts
                .get(name)
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or_default()
        };
        let (level, low, high) = (number("level"), number("exp_low"), number("exp_high"));
        // Energy and the charge button follow the turn immediately. A level
        // change switches both XP thresholds together without a backward roll.
        for (i, key) in ["playMoney", "realMoney", "fuel", "iron", "honor", "exp"]
            .iter()
            .enumerate()
        {
            let Some(text) = v.texts.get_mut(*key) else {
                continue;
            };
            let Ok(n) = text.parse::<i64>() else { continue };
            let display =
                self.slots[i].sample(now, n, reset || (*key == "exp" && level != self.level));
            if display != n {
                *text = display.to_string();
                if *key == "exp" && high > low {
                    v.progress.insert(
                        "exp_progress".into(),
                        ((display - low) as f64 / (high - low) as f64).clamp(0., 1.),
                    );
                }
            }
        }
        self.level = level;
        if let Some(text) = v.texts.get_mut("army")
            && let Some((a, b)) = text.split_once('/')
            && let (Ok(used), Ok(limit)) = (a.parse::<i64>(), b.parse::<i64>())
        {
            let a = self.slots[6].sample(now, used, reset);
            let b = self.slots[7].sample(now, limit, reset);
            if a != used || b != limit {
                *text = format!("{a}/{b}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(gold: i64, xp: i64, level: i64, used: i64) -> Values {
        let mut v = Values::default();
        for (key, n) in [
            ("playMoney", gold),
            ("exp", xp),
            ("level", level),
            ("exp_low", 100),
            ("exp_high", 200),
            ("energy", 2),
        ] {
            v.texts.insert(key.to_owned(), n.to_string());
        }
        v.texts.insert("army".into(), format!("{used}/99"));
        v.progress
            .insert("exp_progress".into(), (xp - 100) as f64 / 100.);
        v
    }

    #[test]
    fn hud_counters_retarget_visible_totals_and_keep_xp_in_sync() {
        let mut c = Counters::default();
        let mut first = frame(200, 100, 3, 7);
        c.update(&mut first, 9.);
        assert_eq!(first.texts["playMoney"], "200");
        let later = || frame(300, 180, 3, 11);
        let mut a = later();
        c.update(&mut a, 10.);
        assert_eq!(a.texts["playMoney"], "200");
        let mut b = later();
        c.update(&mut b, 10.5);
        assert_eq!(b.texts["army"], "10/99");
        assert_eq!(b.texts["exp"], "160");
        assert_eq!(b.progress["exp_progress"], 0.6);
        assert_eq!(b.texts["playMoney"], "275");
        let mut next = frame(75, 180, 3, 11);
        c.update(&mut next, 10.5);
        assert_eq!(next.texts["playMoney"], "275");
        let mut last = frame(75, 180, 3, 11);
        c.update(&mut last, 11.5);
        assert_eq!(last.texts["playMoney"], "75");
        assert_eq!(last.texts["exp"], "180");
    }

    #[test]
    fn hud_counters_snap_on_clock_reset_and_new_level() {
        let mut c = Counters::default();
        c.update(&mut frame(10, 195, 3, 1), 10.);
        let mut v = frame(40, 102, 4, 2);
        v.texts.insert("energy".into(), "1/90".into());
        c.update(&mut v, 10.2);
        assert_eq!(v.texts["energy"], "1/90");
        assert_eq!(v.texts["exp"], "102");
        for t in [1., 9.] {
            let mut v = frame(t as i64, 140, 4, 1);
            c.update(&mut v, t);
            assert_eq!(v.texts["playMoney"], (t as i64).to_string());
        }
    }
}
