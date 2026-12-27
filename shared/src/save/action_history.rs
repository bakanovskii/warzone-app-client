//! A journal keeps its legacy JSON array on the wire and in exported saves.
//! Sealed blocks and their indexes are shared between successive states.
use crate::production::Action;
use serde::{Deserialize, Deserializer, Serialize, Serializer, ser::SerializeSeq};
use std::{
    collections::HashMap,
    ops::{Index, IndexMut},
    sync::{Arc, OnceLock},
};

const BLOCK_SIZE: usize = 256;
mod orders;

#[derive(Debug, Default)]
struct UidIndex {
    all: Vec<usize>,
    kinds: HashMap<String, Vec<usize>>,
}

#[derive(Debug, Default)]
struct Lookup {
    uid: HashMap<String, UidIndex>,
    kind: HashMap<String, Vec<usize>>,
    source: HashMap<String, Vec<usize>>,
}

fn push_index(map: &mut HashMap<String, Vec<usize>>, key: &str, position: usize) {
    if let Some(positions) = map.get_mut(key) {
        positions.push(position);
    } else {
        map.insert(key.to_owned(), vec![position]);
    }
}

#[derive(Clone, Debug, Default)]
struct Block {
    values: Vec<Action>,
    lookup: OnceLock<Arc<Lookup>>,
}

impl Block {
    fn lookup(&self) -> &Lookup {
        self.lookup.get_or_init(|| {
            let mut lookup = Lookup::default();
            let mut by_uid = HashMap::<&str, UidIndex>::new();
            for (i, a) in self.values.iter().enumerate() {
                let group = by_uid.entry(&a.uid).or_default();
                group.all.push(i);
                push_index(&mut group.kinds, &a.kind, i);
                push_index(&mut lookup.kind, &a.kind, i);
                if let Some(source) = &a.source {
                    push_index(&mut lookup.source, &source.uid, i);
                }
            }
            lookup.uid = by_uid
                .into_iter()
                .map(|(uid, group)| (uid.to_owned(), group))
                .collect();
            Arc::new(lookup)
        })
    }

    fn edit(&mut self) -> &mut Vec<Action> {
        self.lookup.take();
        &mut self.values
    }
}

#[derive(Clone, Debug, Default)]
pub struct ActionHistory {
    blocks: Arc<Vec<Arc<Block>>>,
    tail: Arc<Block>,
    // Both are derived, never serialized or trusted as input. Appending a
    // command leaves all previously sealed order facts available to clones.
    sealed_orders: Arc<OnceLock<orders::Index>>,
    tail_orders: Arc<OnceLock<orders::Index>>,
}

// Even snapshots cloned before the first lookup share the lazy result.
// Detach before mutation: the other owner can still populate its own cell.
fn invalidate(index: &mut Arc<OnceLock<orders::Index>>) {
    if let Some(unique) = Arc::get_mut(index) {
        unique.take();
    } else {
        *index = Arc::default();
    }
}

impl ActionHistory {
    pub fn len(&self) -> usize {
        self.blocks.len() * BLOCK_SIZE + self.tail.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn blocks(&self) -> impl DoubleEndedIterator<Item = &Arc<Block>> {
        self.blocks.iter().chain(std::iter::once(&self.tail))
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Action> {
        self.blocks().flat_map(|block| block.values.iter())
    }

    pub fn since(&self, start: usize) -> impl DoubleEndedIterator<Item = &Action> {
        let index = (start.min(self.len()) / BLOCK_SIZE).min(self.blocks.len());
        let offset = start.min(self.len()) - index * BLOCK_SIZE;
        let first = self.blocks.get(index).unwrap_or(&self.tail);
        first.values[offset..].iter().chain(
            self.blocks[index.saturating_add(1).min(self.blocks.len())..]
                .iter()
                .flat_map(|block| block.values.iter())
                .chain(self.tail.values.iter().skip(if index == self.blocks.len() {
                    self.tail.values.len()
                } else {
                    0
                })),
        )
    }

    pub fn get(&self, index: usize) -> Option<&Action> {
        self.block(index)
            .values
            .get(index % BLOCK_SIZE)
            .filter(|_| index < self.len())
    }

    fn block(&self, index: usize) -> &Arc<Block> {
        self.blocks.get(index / BLOCK_SIZE).unwrap_or(&self.tail)
    }

    pub fn last(&self) -> Option<&Action> {
        self.iter().next_back()
    }

    pub fn last_mut(&mut self) -> Option<&mut Action> {
        self.len().checked_sub(1).map(|index| &mut self[index])
    }

    pub fn push(&mut self, action: Action) {
        if self.tail.values.len() == BLOCK_SIZE {
            invalidate(&mut self.sealed_orders);
            Arc::make_mut(&mut self.blocks).push(std::mem::take(&mut self.tail));
        }
        invalidate(&mut self.tail_orders);
        Arc::make_mut(&mut self.tail).edit().push(action);
    }

    pub fn truncate(&mut self, length: usize) {
        if length >= self.len() {
            return;
        }
        let count = length / BLOCK_SIZE;
        let offset = length % BLOCK_SIZE;
        let blocks = Arc::make_mut(&mut self.blocks);
        if count < blocks.len() {
            invalidate(&mut self.sealed_orders);
            self.tail = blocks[count].clone();
            blocks.truncate(count);
        }
        invalidate(&mut self.tail_orders);
        Arc::make_mut(&mut self.tail).edit().truncate(offset);
    }

    /// Skips identical blocks when a transition only appends or edits its tail.
    pub fn common_prefix(&self, other: &Self) -> usize {
        let mut length = 0;
        for (left, right) in self.blocks().zip(other.blocks()) {
            if Arc::ptr_eq(left, right) {
                length += left.values.len();
            } else {
                let equal = left
                    .values
                    .iter()
                    .zip(&right.values)
                    .take_while(|(a, b)| a == b)
                    .count();
                length += equal;
                if equal != BLOCK_SIZE {
                    break;
                }
            }
        }
        length
    }

    fn matching<'a>(
        &'a self,
        find: impl Fn(&'a Lookup) -> Option<&'a [usize]>,
    ) -> impl DoubleEndedIterator<Item = &'a Action> {
        // Stop at the first matching block for next(), next_back() and any().
        // This also avoids building indexes for unrelated parts of old saves.
        self.blocks()
            .filter_map(move |block| find(block.lookup()).map(|indexes| (&block.values, indexes)))
            .flat_map(|(values, indexes)| indexes.iter().map(|&index| &values[index]))
    }

    pub(crate) fn for_uid<'a>(&'a self, uid: &str) -> impl DoubleEndedIterator<Item = &'a Action> {
        self.matching(move |index| index.uid.get(uid).map(|group| group.all.as_slice()))
    }

    pub(crate) fn of_kind<'a>(&'a self, kind: &str) -> impl DoubleEndedIterator<Item = &'a Action> {
        self.matching(move |index| index.kind.get(kind).map(Vec::as_slice))
    }

    pub(crate) fn for_uid_kind<'a>(
        &'a self,
        uid: &str,
        kind: &str,
    ) -> impl DoubleEndedIterator<Item = &'a Action> {
        self.matching(move |index| index.uid.get(uid)?.kinds.get(kind).map(Vec::as_slice))
    }

    pub(crate) fn for_uid_kinds<'a>(
        &'a self,
        uid: &str,
        kinds: &[&str],
    ) -> impl DoubleEndedIterator<Item = &'a Action> {
        // Skip blocks with no requested kind before visiting a busy object's
        // actions. Its positions are ordered and unique even for repeated kinds.
        self.matching(move |index| {
            let group = index.uid.get(uid)?;
            group
                .kinds
                .keys()
                .any(|k| kinds.contains(&k.as_str()))
                .then_some(group.all.as_slice())
        })
        .filter(move |a| kinds.contains(&a.kind.as_str()))
    }

    pub(crate) fn for_source<'a>(
        &'a self,
        uid: &str,
    ) -> impl DoubleEndedIterator<Item = &'a Action> {
        self.matching(move |index| index.source.get(uid).map(Vec::as_slice))
    }
}

impl Serialize for ActionHistory {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.len()))?;
        for entry in self {
            seq.serialize_element(entry)?;
        }
        seq.end()
    }
}

impl<'de> Deserialize<'de> for ActionHistory {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Decode into the shared blocks directly. A temporary Vec<Action>
        // used to stay live while a second copy of the entire journal grew.
        struct Actions;
        impl<'de> serde::de::Visitor<'de> for Actions {
            type Value = ActionHistory;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an array of profile actions")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut history = ActionHistory::default();
                while let Some(action) = seq.next_element()? {
                    history.push(action);
                }
                Ok(history)
            }
        }
        deserializer.deserialize_seq(Actions)
    }
}

impl From<Vec<Action>> for ActionHistory {
    fn from(values: Vec<Action>) -> Self {
        values.into_iter().collect()
    }
}
impl FromIterator<Action> for ActionHistory {
    fn from_iter<T: IntoIterator<Item = Action>>(values: T) -> Self {
        let mut history = Self::default();
        history.extend(values);
        history
    }
}
impl Extend<Action> for ActionHistory {
    fn extend<T: IntoIterator<Item = Action>>(&mut self, values: T) {
        for action in values {
            self.push(action);
        }
    }
}
impl PartialEq for ActionHistory {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.common_prefix(other) == self.len()
    }
}
impl Index<usize> for ActionHistory {
    type Output = Action;
    fn index(&self, index: usize) -> &Self::Output {
        self.get(index).expect("journal index")
    }
}
impl IndexMut<usize> for ActionHistory {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        assert!(index < self.len(), "journal index");
        let block = if index / BLOCK_SIZE < self.blocks.len() {
            invalidate(&mut self.sealed_orders);
            &mut Arc::make_mut(&mut self.blocks)[index / BLOCK_SIZE]
        } else {
            invalidate(&mut self.tail_orders);
            &mut self.tail
        };
        &mut Arc::make_mut(block).edit()[index % BLOCK_SIZE]
    }
}
impl<'a> IntoIterator for &'a ActionHistory {
    type Item = &'a Action;
    type IntoIter = Box<dyn DoubleEndedIterator<Item = &'a Action> + 'a>;
    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}
impl<'a> IntoIterator for &'a mut ActionHistory {
    type Item = &'a mut Action;
    type IntoIter = Box<dyn DoubleEndedIterator<Item = &'a mut Action> + 'a>;
    fn into_iter(self) -> Self::IntoIter {
        invalidate(&mut self.sealed_orders);
        invalidate(&mut self.tail_orders);
        Box::new(
            Arc::make_mut(&mut self.blocks)
                .iter_mut()
                .chain(std::iter::once(&mut self.tail))
                .flat_map(|block| Arc::make_mut(block).edit().iter_mut()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::production::ProductionSource;
    use std::collections::BTreeMap;
    fn saved_kind(name: &str) -> crate::production::ReceiptKind {
        serde_json::from_value(name.into()).unwrap()
    }

    fn receipt(sequence: u64) -> Action {
        Action {
            rules: None,
            sequence,
            at: 1,
            at_ms: None,
            uid: "unit".into(),
            recipe: 2001,
            kind: crate::production::EventKind::UnitTrain.into(),
            source: Some(ProductionSource {
                uid: "factory".into(),
                started: 1,
            }),
            shop: None,
            gains: BTreeMap::new(),
            entropy: vec![],
            quest_events_pending: vec![],
        }
    }
    #[test]
    fn orders_use_the_paid_sequence_across_cancellation_speedup_and_recovery() {
        use crate::{production_speedup::FORCED_OFFSET, unit_recovery::TRAINED};
        let paid = 1_000_000;
        let effective = paid + 3 - FORCED_OFFSET;
        let event = |seq, kind: &str, at, source: Option<i64>| {
            let mut a = receipt(seq);
            a.uid = "factory".into();
            a.kind = saved_kind(kind);
            a.at = at;
            a.source = source.map(|started| ProductionSource {
                uid: a.uid.clone(),
                started,
            });
            a
        };
        let mut history: ActionHistory = (1..=253).map(|i| event(i, "other", paid, None)).collect();
        history.push(event(254, "workshop_start", paid, None));
        history.push(event(255, "process_cancel", paid, Some(paid)));
        history.push(event(256, "workshop_start", paid, None));
        history.push(event(257, "workshop_speedup", paid + 3, Some(paid)));
        for (limit, expected) in [(254, None), (256, Some(254)), (257, Some(256))] {
            for time in [Some(paid), None] {
                assert_eq!(
                    history
                        .order_start("factory", 2001, "workshop_start", time, limit)
                        .map(|a| a.sequence),
                    expected
                );
            }
        }
        let source = ProductionSource {
            uid: "factory".into(),
            started: paid,
        };
        assert!(history.ended_before_cancel(&source, 254, 256));
        assert!(!history.ended_before_cancel(&source, 256, 257));
        assert!(history.ended_before_cancel(&source, 256, 258));
        assert_eq!(history.workshop_receipts(256).count(), 1);
        assert_eq!(
            history
                .order_at("factory", effective)
                .next()
                .unwrap()
                .sequence,
            257
        );
        let used = ProductionSource {
            started: effective,
            ..source
        };
        for (i, kind) in [(258, "unit_train"), (259, TRAINED)] {
            let mut a = event(i, kind, paid + 4, None);
            a.uid = format!("unit-{i}");
            a.recipe = i as u32;
            history.push(a);
            assert_eq!(history.training_uses(&used).count(), (i - 258) as usize);
            history.last_mut().unwrap().source = Some(used.clone());
            assert_eq!(history.training_uses(&used).count(), (i - 257) as usize);
        }
        let original = serde_json::to_string(&history).unwrap();
        let restored: ActionHistory = serde_json::from_str(&original).unwrap();
        assert_eq!(restored.training_uses(&used).count(), 2);
        assert_eq!(serde_json::to_string(&restored).unwrap(), original);
    }

    #[test]
    fn treatment_reads_the_latest_paid_start_across_all_save_generations() {
        let mut history: ActionHistory = (1..=255).map(receipt).collect();
        assert!(history.recovery_start("unit").is_none());
        for &kind in crate::unit_recovery::START_KINDS.iter().rev() {
            let mut start = receipt(history.len() as u64 + 1);
            start.kind = saved_kind(kind);
            history.push(start);
            assert_eq!(history.recovery_start("unit").unwrap().kind, kind);
        }
        let snapshot = history.clone();
        history.truncate(256);
        assert_eq!(history.recovery_start("unit").unwrap().sequence, 256);
        assert_eq!(snapshot.recovery_start("unit").unwrap().sequence, 259);
    }

    #[test]
    fn cold_profile_clones_share_order_facts_until_either_changes() {
        let mut h: ActionHistory = (1..=513).map(receipt).collect();
        h[0].kind = crate::production::EventKind::UpgradeFinish.into();
        let mut cached = h.clone();
        assert!(cached.sealed_orders.get().is_none());
        assert!(h.upgrade_applied_since(2001, 1));
        assert!(cached.sealed_orders.get().is_some());
        cached[0].kind = saved_kind("other");
        assert!(!cached.upgrade_applied_since(2001, 1));
        assert!(h.upgrade_applied_since(2001, 1));
        let mut unread = h.clone();
        unread.push(receipt(514));
        assert!(!Arc::ptr_eq(&unread.tail_orders, &h.tail_orders));
        assert!(Arc::ptr_eq(&unread.sealed_orders, &h.sealed_orders));
    }

    #[test]
    fn order_indexes_follow_their_snapshot_through_block_rollover_and_edits() {
        let mut h: ActionHistory = (1..=512).map(receipt).collect();
        h[0].kind = crate::production::EventKind::UpgradeFinish.into();
        h[511].kind = crate::production::EventKind::UpgradeBuy.into();
        assert!(h.upgrade_applied_since(2001, 512));
        let original = h.clone();
        h.push(receipt(513));
        assert!(h.upgrade_applied_since(2001, 512));
        h.push(receipt(514));
        assert!(h.upgrade_applied_since(2001, 512));
        let snapshot = h.clone();
        assert!(Arc::ptr_eq(&h.sealed_orders, &snapshot.sealed_orders));
        h[511].kind = saved_kind("other");
        assert!(!h.upgrade_applied_since(2001, 2));
        assert!(h.upgrade_applied_since(2001, 1));
        h.truncate(128);
        for a in &mut h {
            a.kind = saved_kind("other");
        }
        assert!(!h.upgrade_applied_since(2001, 1));
        assert!(original.upgrade_applied_since(2001, 512));
        assert!(snapshot.upgrade_applied_since(2001, 512));
    }

    #[test]
    fn indexed_lookups_stop_at_the_requested_end_of_the_history() {
        let last = (BLOCK_SIZE * 3 + 1) as u64;
        let mut history: ActionHistory = (1..=last).map(receipt).collect();
        history[BLOCK_SIZE].kind = saved_kind("unit_recover");
        let mut matches =
            history.for_uid_kinds("unit", &["unit_train", "unit_recover", "unit_train"]);
        assert_eq!(matches.next_back().unwrap().sequence, last);
        assert!(
            history
                .blocks
                .iter()
                .all(|block| block.lookup.get().is_none())
        );
        assert_eq!(matches.next().unwrap().sequence, 1);
        assert_eq!(
            history.for_source("factory").next_back().unwrap().sequence,
            last
        );
        assert_eq!(history.of_kind("unit_train").next().unwrap().sequence, 1);
        assert_eq!(
            history
                .for_uid_kind("unit", "unit_train")
                .next_back()
                .unwrap()
                .sequence,
            last
        );
        assert!(
            history.blocks[1..]
                .iter()
                .all(|block| block.lookup.get().is_none())
        );
        assert!(matches.map(|a| a.sequence).eq(2..last));
    }

    #[test]
    fn multi_kind_lookup_skips_unrelated_blocks_and_keeps_interleaved_order() {
        let mut history: ActionHistory = (1..=800).map(receipt).collect();
        for i in [3, 5, 789] {
            history[i].kind = saved_kind("unit_recover");
        }
        history[4].kind = saved_kind("unit_place");
        let kinds = ["unit_recover", "unit_place", "unit_recover"];
        let mut matches = history.for_uid_kinds("unit", &kinds);
        assert_eq!(matches.next_back().unwrap().sequence, 790);
        assert_eq!(matches.next().unwrap().sequence, 4);
        assert!(matches.map(|a| a.sequence).eq([5, 6]));
        assert!(history.for_uid_kinds("unit", &[]).next().is_none());
    }

    #[test]
    fn journal_bytes_match_legacy_arrays_and_indexes_do_not_enter_saves() {
        let original = vec![receipt(1), receipt(2)];
        let history: ActionHistory = original.clone().into();
        assert_eq!(history.for_uid("unit").count(), 2);
        assert_eq!(history.of_kind("unit_train").count(), 2);
        assert_eq!(history.for_source("factory").count(), 2);
        assert_eq!(history.for_uid_kind("unit", "unit_train").count(), 2);
        assert_eq!(
            history
                .for_uid_kinds("unit", &["unit_train", "unit_train"])
                .count(),
            2
        );
        let bytes = serde_json::to_vec(&history).unwrap();
        assert_eq!(bytes, serde_json::to_vec(&original).unwrap());
        let loaded: ActionHistory = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(loaded, history);
        assert_eq!(
            loaded
                .for_uid("unit")
                .rev()
                .map(|a| a.sequence)
                .collect::<Vec<_>>(),
            vec![2, 1]
        );
    }
    #[test]
    fn history_blocks_preserve_order_across_append_edit_and_truncation() {
        let count = BLOCK_SIZE * 3;
        let original: ActionHistory = (0..count as u64).map(receipt).collect();
        let mut edited = original.clone();
        edited.push(receipt(count as u64));
        assert_eq!(original.common_prefix(&edited), count);
        edited[BLOCK_SIZE + 1].uid = "changed".into();
        assert_eq!(original.common_prefix(&edited), BLOCK_SIZE + 1);
        assert_eq!(
            edited.for_uid("changed").next_back().unwrap().sequence,
            (BLOCK_SIZE + 1) as u64
        );
        edited.truncate(BLOCK_SIZE * 2);
        edited.push(receipt((BLOCK_SIZE * 2) as u64));
        assert_eq!(
            edited
                .since(BLOCK_SIZE * 2 - 1)
                .map(|a| a.sequence)
                .collect::<Vec<_>>(),
            [(BLOCK_SIZE * 2 - 1) as u64, (BLOCK_SIZE * 2) as u64]
        );
        assert!(edited.since(count).next().is_none());
        let serialized = serde_json::to_string(&edited).unwrap();
        assert_eq!(
            serde_json::from_str::<ActionHistory>(&serialized).unwrap(),
            edited
        );
    }

    #[test]
    fn every_mutable_access_invalidates_indexes_without_changing_clones() {
        let mut history: ActionHistory = vec![receipt(1), receipt(2)].into();
        assert_eq!(history.for_uid("unit").count(), 2);
        let before = history.clone();
        history[0].uid = "other".into();
        history[0].kind = saved_kind("other_kind");
        history[0].source.as_mut().unwrap().uid = "other_factory".into();
        assert_eq!(history.for_uid("unit").count(), 1);
        assert_eq!(history.of_kind("unit_train").count(), 1);
        assert_eq!(history.for_source("factory").count(), 1);
        assert_eq!(history.for_uid_kind("unit", "unit_train").count(), 1);
        assert_eq!(before.for_uid("unit").count(), 2);
        history.push(receipt(3));
        assert_eq!(history.for_uid("unit").count(), 2);
        history = history
            .iter()
            .filter(|a| a.sequence != 2)
            .cloned()
            .collect();
        assert_eq!(history.for_uid("unit").next().unwrap().sequence, 3);
        for a in &mut history {
            a.uid = "changed".into();
        }
        assert_eq!(history.for_uid("unit").count(), 0);
        assert_eq!(history.for_uid("changed").count(), 2);
        assert_eq!(before.len(), 2);
    }
}
