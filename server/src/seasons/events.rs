//! Private, build-time campaign definitions. Delivery always uses the reservation.
pub(crate) struct TelegramGift {
    pub(crate) enabled: bool,
    pub(crate) start_param: &'static str,
    pub(crate) allow_web_link: bool,
    pub(crate) starts_at: i64,
    pub(crate) ends_at: i64,
    pub(crate) min_level: i64,
    pub(crate) banknotes: i64,
}

impl TelegramGift {
    pub(crate) fn active(&self, now: i64) -> bool {
        self.enabled && (self.starts_at..self.ends_at).contains(&now)
    }
}

include!(concat!(env!("OUT_DIR"), "/events.rs"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reservations_use_the_server_clock_and_an_exclusive_end() {
        let mut gift = TelegramGift {
            enabled: true,
            starts_at: 5,
            ends_at: 10,
            ..NEW_YEAR_2027
        };
        assert!(!gift.active(4));
        assert!(gift.active(5));
        assert!(gift.active(9));
        assert!(!gift.active(10));
        gift.enabled = false;
        assert!(!gift.active(5));
    }
}
