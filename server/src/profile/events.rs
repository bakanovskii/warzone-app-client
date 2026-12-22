//! Read-only inventory of currently retained receipts. Event blocks overlap
//! live evidence by design, so counting their contents again would be wrong.
use super::{GameState, journal};
use anyhow::{Result, ensure};
use postgres::{Client, IsolationLevel};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use warzone_app_client::production::ReceiptPolicy;

const OTHER: &str = "[other]";
const UNKNOWN_LIMIT: usize = 32;

fn label(kind: &str) -> &str {
    if kind.len() <= 63
        && kind.starts_with(|c: char| c.is_ascii_lowercase())
        && kind
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        kind
    } else {
        OTHER
    }
}

// Inspect only the new suffix of a normal player command. No names, UIDs,
// balances or raw event data in logs. Report each unknown type once per run.
pub fn new_unknowns(state: &GameState, after: u64) -> BTreeMap<String, u64> {
    let mut alerts = BTreeMap::new();
    for a in state
        .actions
        .iter()
        .rev()
        .take_while(|a| a.sequence > after)
    {
        if a.kind.policy() == ReceiptPolicy::Unknown {
            alerts.insert(label(&a.kind).to_owned(), a.sequence);
            if alerts.len() == UNKNOWN_LIMIT {
                break;
            }
        }
    }
    alerts
}

pub fn committed(alerts: BTreeMap<String, u64>) {
    use std::sync::Mutex;
    static SEEN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    if alerts.is_empty() {
        return;
    }
    let Ok(mut seen) = SEEN.lock() else { return };
    for (kind, sequence) in alerts {
        if seen.len() < UNKNOWN_LIMIT && seen.insert(kind.clone()) {
            eprintln!(
                "profile_unknown_event kind={kind} sequence={sequence} check=--profile-event-report"
            );
        }
    }
}

#[derive(Default, Serialize)]
pub struct Report {
    profiles: usize,
    receipts: usize,
    retained_through_checkpoint: usize,
    unknown_receipts: usize,
    profiles_with_unknown: usize,
    kinds: BTreeMap<String, Totals>,
}

#[derive(Serialize)]
struct Totals {
    policy: ReceiptPolicy,
    receipts: usize,
    profiles: usize,
    max_per_profile: usize,
    retained_through_checkpoint: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_sequence: Option<u64>,
}

impl Report {
    fn include(&mut self, state: &GameState, scoped: bool, unknown: &mut BTreeSet<String>) {
        self.profiles += 1;
        let mut counts = BTreeMap::<&str, usize>::new();
        let mut has_unknown = false;
        let through = state.facts.as_ref().map_or(0, |f| f.through);
        for action in &state.actions {
            let policy = action.kind.policy();
            let mut name = action.kind.as_str();
            if policy == ReceiptPolicy::Unknown {
                self.unknown_receipts += 1;
                has_unknown = true;
                name = label(name);
                if !unknown.contains(name) {
                    if unknown.len() < UNKNOWN_LIMIT {
                        unknown.insert(name.to_owned());
                    } else {
                        name = OTHER;
                    }
                }
            }
            if !self.kinds.contains_key(name) {
                self.kinds.insert(
                    name.to_owned(),
                    Totals {
                        policy,
                        receipts: 0,
                        profiles: 0,
                        max_per_profile: 0,
                        retained_through_checkpoint: 0,
                        first_sequence: scoped.then_some(action.sequence),
                    },
                );
            }
            let totals = self.kinds.get_mut(name).unwrap();
            let n = counts.entry(name).or_default();
            *n += 1;
            totals.profiles += usize::from(*n == 1);
            totals.max_per_profile = totals.max_per_profile.max(*n);
            totals.receipts += 1;
            self.receipts += 1;
            if action.sequence <= through {
                totals.retained_through_checkpoint += 1;
                self.retained_through_checkpoint += 1;
            }
        }
        self.profiles_with_unknown += usize::from(has_unknown);
    }
}

pub fn report(db: &mut Client, account: Option<&str>) -> Result<Report> {
    let mut tx = db
        .build_transaction()
        .read_only(true)
        .isolation_level(IsolationLevel::RepeatableRead)
        .start()?;
    tx.batch_execute("SET LOCAL lock_timeout='500ms'; SET LOCAL statement_timeout='30s'")?;
    tx.execute(
        "DECLARE event_scan NO SCROLL CURSOR FOR
        SELECT state,raid_history,raid_progress FROM game_profiles
        WHERE $1::text IS NULL OR account_id=$1",
        &[&account],
    )?;
    let mut report = Report::default();
    let mut unknown = BTreeSet::new();
    loop {
        let rows = tx.query("FETCH FORWARD 16 FROM event_scan", &[])?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            let state = journal::decode(row.get(0), row.get(1), row.get(2))
                .map_err(|e| anyhow::anyhow!("Profile decode: {}", e.1))?;
            report.include(&state, account.is_some(), &mut unknown);
        }
    }
    tx.commit()?;
    ensure!(
        account.is_none() || report.profiles == 1,
        "Profile not found"
    );
    Ok(report)
}
