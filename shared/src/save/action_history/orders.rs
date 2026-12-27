//! Derive the same production facts for local saves and online replicas.
//! Positions refer to existing receipts. A timestamp locates candidates, but
//! the start sequence distinguishes a cancellation and restart in one second.
use super::{Action, ActionHistory, BLOCK_SIZE, HashMap};
use crate::{
    production::ProductionSource, production_speedup::FORCED_OFFSET, unit_recovery::TRAINED,
};

#[derive(Debug, Default)]
struct Facility {
    times: Vec<(i64, usize)>,
    starts: Vec<(u32, usize)>,
    terminal: Vec<u64>,
}

#[derive(Debug, Default)]
pub(super) struct Index {
    facilities: HashMap<String, Facility>,
    workshop: Vec<(u64, usize)>,
    upgrades: HashMap<u32, u64>,
    // Both the hospital timer and completion read the same paid start.
    treatments: HashMap<String, usize>,
}

fn positions<K: Ord + Copy>(rows: &[(K, usize)], key: K) -> &[(K, usize)] {
    let start = rows.partition_point(|&(k, _)| k < key);
    let rest = &rows[start..];
    &rest[..rest.partition_point(|&(k, _)| k == key)]
}

impl Index {
    fn facility(&mut self, uid: &str) -> &mut Facility {
        if !self.facilities.contains_key(uid) {
            self.facilities.insert(uid.to_owned(), Facility::default());
        }
        self.facilities.get_mut(uid).unwrap()
    }

    fn from_actions<'a>(actions: impl Iterator<Item = &'a Action>, offset: usize) -> Self {
        let mut index = Self::default();
        for (i, a) in actions.enumerate() {
            let pos = offset + i;
            let kind = a.kind.as_str();
            match kind {
                _ if crate::unit_recovery::START_KINDS.contains(&kind) => {
                    index.treatments.insert(a.uid.clone(), pos);
                }
                "start" | "workshop_start" | "research_start" | "upgrade_start"
                | "building_buy" => {
                    let facility = index.facility(&a.uid);
                    facility.times.push((a.at, pos));
                    facility.starts.push((a.recipe, pos));
                    if kind == "workshop_start" {
                        index.workshop.push((a.sequence, pos));
                    }
                }
                "unit_train" | TRAINED => {
                    if let Some(source) = &a.source {
                        index
                            .facility(&source.uid)
                            .times
                            .push((source.started, pos));
                    }
                }
                "upgrade_finish" | "upgrade_buy" => {
                    let seq = index.upgrades.entry(a.recipe).or_default();
                    *seq = (*seq).max(a.sequence);
                    index.facility(&a.uid).terminal.push(a.sequence);
                }
                "collect"
                | "workshop_collect"
                | "research_finish"
                | "research_buy"
                | "entity_sell"
                | "building_finish"
                | "process_cancel"
                | "process_cancel_building" => {
                    let facility = index.facility(&a.uid);
                    facility.terminal.push(a.sequence);
                    if kind == "process_cancel"
                        && let Some(src) = &a.source
                    {
                        facility.times.push((src.started, pos));
                    }
                }
                _ if kind.ends_with("_speedup") || kind.starts_with("gather_") => {
                    let facility = index.facility(&a.uid);
                    facility.terminal.push(a.sequence);
                    if matches!(
                        kind,
                        "workshop_speedup"
                            | "research_speedup"
                            | "upgrade_speedup"
                            | "resource_speedup"
                    ) {
                        let paid = a.source.as_ref().map(|s| s.started);
                        if let Some(t) = paid {
                            facility.times.push((t, pos));
                        }
                        if let Some(t) = a.at.checked_sub(FORCED_OFFSET)
                            && Some(t) != paid
                        {
                            facility.times.push((t, pos));
                        }
                    }
                }
                _ => {}
            }
        }
        // Never assume an imported journal has strictly increasing sequences.
        for f in index.facilities.values_mut() {
            f.times.sort_unstable();
            f.starts.sort_unstable();
            f.terminal.sort_unstable();
        }
        index.workshop.sort_unstable();
        index
    }
}

impl ActionHistory {
    fn order_indexes(&self) -> impl DoubleEndedIterator<Item = &Index> {
        let sealed = std::iter::once_with(|| {
            self.sealed_orders
                .get_or_init(|| Index::from_actions(self.blocks.iter().flat_map(|b| &b.values), 0))
        });
        sealed.chain(std::iter::once_with(|| {
            self.tail_orders.get_or_init(|| {
                Index::from_actions(self.tail.values.iter(), self.blocks.len() * BLOCK_SIZE)
            })
        }))
    }

    pub(crate) fn order_at(
        &self,
        uid: &str,
        time: i64,
    ) -> impl DoubleEndedIterator<Item = &Action> {
        self.order_indexes()
            .filter_map(move |index| index.facilities.get(uid))
            .flat_map(move |f| positions(&f.times, time))
            .map(|&(_, i)| &self[i])
    }

    pub(crate) fn order_start(
        &self,
        uid: &str,
        recipe: u32,
        kind: &str,
        at: Option<i64>,
        before: u64,
    ) -> Option<&Action> {
        let matches = |a: &&Action| a.kind == kind && a.recipe == recipe && a.sequence < before;
        if let Some(t) = at {
            return self.order_at(uid, t).rfind(matches);
        }
        self.order_indexes()
            .filter_map(|index| index.facilities.get(uid))
            .flat_map(|f| positions(&f.starts, recipe))
            .map(|&(_, i)| &self[i])
            .rfind(matches)
    }

    pub(crate) fn workshop_receipts(&self, sequence: u64) -> impl Iterator<Item = &Action> {
        self.order_indexes()
            .flat_map(move |index| positions(&index.workshop, sequence))
            .map(|&(_, i)| &self[i])
    }

    pub(crate) fn training_uses(&self, source: &ProductionSource) -> impl Iterator<Item = &Action> {
        self.order_at(&source.uid, source.started)
            .filter(|a| matches!(a.kind.as_str(), "unit_train" | TRAINED))
    }

    pub(crate) fn ended_before_cancel(
        &self,
        source: &ProductionSource,
        start: u64,
        before: u64,
    ) -> bool {
        self.order_indexes().any(|index| {
            index.facilities.get(&source.uid).is_some_and(|f| {
                let next = f.terminal.partition_point(|&seq| seq <= start);
                f.terminal.get(next).is_some_and(|&seq| seq < before)
            })
        }) || self
            .training_uses(source)
            .any(|a| a.sequence > start && a.sequence < before)
    }

    pub(crate) fn upgrade_applied_since(&self, recipe: u32, sequence: u64) -> bool {
        self.order_indexes().any(|index| {
            index
                .upgrades
                .get(&recipe)
                .is_some_and(|&seq| seq >= sequence)
        })
    }

    pub(crate) fn recovery_start(&self, uid: &str) -> Option<&Action> {
        self.order_indexes()
            .rev()
            .find_map(|index| index.treatments.get(uid))
            .map(|&i| &self[i])
    }
}
