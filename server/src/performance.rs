//! Fixed request categories only. No account IDs, paths or per-request samples.
use crate::App;
use std::{collections::BTreeMap, fs, sync::Mutex, time::Duration};

const LIMITS_MS: [u64; 9] = [10, 25, 50, 100, 250, 500, 1000, 2500, 5000];

#[derive(Default)]
struct Window {
    ok: u64,
    errors: u64,
    sum_us: u128,
    max_us: u128,
    buckets: [u64; LIMITS_MS.len() + 1],
}

impl Window {
    fn add(&mut self, elapsed: Duration, ok: bool) {
        if !ok {
            self.errors += 1;
            return;
        }
        self.ok += 1;
        self.sum_us += elapsed.as_micros();
        self.max_us = self.max_us.max(elapsed.as_micros());
        let bucket = LIMITS_MS.partition_point(|&ms| elapsed > Duration::from_millis(ms));
        self.buckets[bucket] += 1;
    }
    // Upper bounds from a fixed histogram, not precise per-request samples.
    // For the open-ended bucket use the largest observation in the window.
    fn upper_ms(&self, percentile: u64) -> u128 {
        let rank = (self.ok * percentile).div_ceil(100);
        let mut seen = 0;
        for (limit, count) in LIMITS_MS.iter().zip(self.buckets) {
            seen += count;
            if seen >= rank && rank > 0 {
                return u128::from(*limit).min(self.max_us.div_ceil(1000));
            }
        }
        self.max_us.div_ceil(1000)
    }
}

static REQUESTS: Mutex<BTreeMap<&'static str, Window>> = Mutex::new(BTreeMap::new());

type Stages = BTreeMap<(&'static str, &'static str), Window>;
static STAGES: Mutex<Stages> = Mutex::new(BTreeMap::new());

/// Only successful handlers report completed stages. Zero means the stage
/// was skipped, e.g. a cache hit has no profile decoding.
pub fn stages(category: &'static str, times: &[(&'static str, Duration)]) {
    let mut windows = STAGES.lock().unwrap_or_else(|e| e.into_inner());
    for &(stage, elapsed) in times {
        if !elapsed.is_zero() {
            windows
                .entry((category, stage))
                .or_default()
                .add(elapsed, true);
        }
    }
}

// Count decoded inputs, including prefetched opponents. Keep the bytes and
// their denominator together when the reporter rotates the window.
pub enum DefenceSource {
    Cached,
    Garrison(usize),
    Profile(usize),
}

#[derive(Default)]
struct DefenceReads {
    cached: u64,
    garrisons: u64,
    garrison_bytes: u64,
    profiles: u64,
    profile_bytes: u64,
}

impl DefenceReads {
    fn add(&mut self, source: DefenceSource) {
        match source {
            DefenceSource::Cached => self.cached += 1,
            DefenceSource::Garrison(bytes) => {
                self.garrisons += 1;
                self.garrison_bytes += bytes as u64;
            }
            DefenceSource::Profile(bytes) => {
                self.profiles += 1;
                self.profile_bytes += bytes as u64;
            }
        }
    }
}

static DEFENCE: std::sync::LazyLock<Mutex<DefenceReads>> = std::sync::LazyLock::new(Mutex::default);

pub fn defence(source: DefenceSource) {
    DEFENCE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .add(source);
}

pub fn record(category: &'static str, elapsed: Duration, ok: bool) {
    REQUESTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(category)
        .or_default()
        .add(elapsed, ok);
}

fn field<'a>(input: &'a str, key: &str) -> &'a str {
    input
        .lines()
        .find_map(|line| line.strip_prefix(key)?.split_whitespace().next())
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or("na")
}

fn report(app: &App) {
    let windows = std::mem::take(&mut *REQUESTS.lock().unwrap_or_else(|e| e.into_inner()));
    let stages = std::mem::take(&mut *STAGES.lock().unwrap_or_else(|e| e.into_inner()));
    for ((category, stage), w) in stages {
        eprintln!(
            "game_stage category={category} stage={stage} n={} sum_us={} max_us={} p50_le_ms={} p95_le_ms={} p99_le_ms={}",
            w.ok,
            w.sum_us,
            w.max_us,
            w.upper_ms(50),
            w.upper_ms(95),
            w.upper_ms(99)
        );
    }
    let d = std::mem::take(&mut *DEFENCE.lock().unwrap_or_else(|e| e.into_inner()));
    if d.cached + d.garrisons + d.profiles > 0 {
        eprintln!(
            "game_defence cached={} garrisons={} garrison_bytes={} profiles={} profile_bytes={}",
            d.cached, d.garrisons, d.garrison_bytes, d.profiles, d.profile_bytes
        );
    }
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let mem = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let (entries, bytes, hits, misses) = app.raid_journals.usage();
    eprintln!(
        "game_memory rss_kib={} peak_kib={} available_kib={} threads={} cache_entries={entries} cache_serialized_bytes={bytes} cache_hits={hits} cache_misses={misses}",
        field(&status, "VmRSS:"),
        field(&status, "VmHWM:"),
        field(&mem, "MemAvailable:"),
        field(&status, "Threads:")
    );
    for (category, w) in windows {
        eprintln!(
            "game_latency category={category} ok={} errors={} sum_us={} max_us={} buckets={:?}",
            w.ok, w.errors, w.sum_us, w.max_us, w.buckets
        );
    }
}

pub fn spawn(app: App) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let app = app.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || report(&app)).await {
                eprintln!("game_metrics reporter failed: {e}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defence_bytes_have_separate_denominators() {
        let mut d = DefenceReads::default();
        d.add(DefenceSource::Cached);
        d.add(DefenceSource::Garrison(21));
        d.add(DefenceSource::Garrison(34));
        d.add(DefenceSource::Profile(144));
        assert_eq!((d.cached, d.garrisons, d.profiles), (1, 2, 1));
        assert_eq!((d.garrison_bytes, d.profile_bytes), (55, 144));
    }

    #[test]
    fn counts_successes_once_and_separates_errors() {
        let mut w = Window::default();
        for ms in LIMITS_MS {
            w.add(Duration::from_millis(ms), true);
        }
        w.add(Duration::from_micros(5_000_001), true);
        w.add(Duration::from_secs(6), false);
        assert_eq!(w.buckets, [1; 10]);
        assert_eq!((w.ok, w.errors, w.max_us), (10, 1, 5_000_001));
        assert_eq!(
            w.sum_us,
            u128::from(LIMITS_MS.iter().sum::<u64>()) * 1000 + 5_000_001
        );
    }

    #[test]
    fn percentile_bounds_use_nearest_rank_and_include_slow_outliers() {
        let mut w = Window::default();
        assert_eq!(w.upper_ms(99), 0);
        for _ in 0..94 {
            w.add(Duration::from_millis(6), true);
        }
        for _ in 0..4 {
            w.add(Duration::from_millis(116), true);
        }
        for _ in 0..2 {
            w.add(Duration::from_micros(5_003_400), true);
        }
        assert_eq!(
            (w.upper_ms(50), w.upper_ms(95), w.upper_ms(99)),
            (10, 250, 5004)
        );
    }

    #[test]
    fn procfs_fields_can_be_unavailable() {
        let s = "RssAnon: 99 kB\nVmRSS:\t123 kB\nThreads: 8\n";
        assert_eq!(field(s, "VmRSS:"), "123");
        assert_eq!(field(s, "Threads:"), "8");
        assert_eq!(field(s, "MemAvailable:"), "na");
        assert_eq!(field("VmRSS: invalid", "VmRSS:"), "na");
    }
}
