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
            Arc::make_mut(&mut self.blocks).push(std::mem::take(&mut self.tail));
        }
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
            self.tail = blocks[count].clone();
            blocks.truncate(count);
        }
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
    ) -> std::vec::IntoIter<&'a Action> {
        let matches = self
            .blocks()
            .filter_map(|block| find(block.lookup()).map(|indexes| (&block.values, indexes)))
            .flat_map(|(values, indexes)| indexes.iter().map(|&index| &values[index]))
            .collect::<Vec<_>>();
        matches.into_iter()
    }

    pub(crate) fn for_uid<'a>(
        &'a self,
        uid: &str,
    ) -> impl DoubleEndedIterator<Item = &'a Action> + use<'a> {
        self.matching(|index| index.uid.get(uid).map(|group| group.all.as_slice()))
    }

    pub(crate) fn of_kind<'a>(
        &'a self,
        kind: &str,
    ) -> impl DoubleEndedIterator<Item = &'a Action> + use<'a> {
        self.matching(|index| index.kind.get(kind).map(Vec::as_slice))
    }

    pub(crate) fn for_uid_kind<'a>(
        &'a self,
        uid: &str,
        kind: &str,
    ) -> impl DoubleEndedIterator<Item = &'a Action> + use<'a> {
        self.matching(|index| index.uid.get(uid)?.kinds.get(kind).map(Vec::as_slice))
    }

    pub(crate) fn for_uid_kinds<'a>(
        &'a self,
        uid: &str,
        kinds: &[&str],
    ) -> impl DoubleEndedIterator<Item = &'a Action> + use<'a> {
        let mut actions = Vec::new();
        let mut indexes = Vec::new();
        for block in self.blocks() {
            if let Some(group) = block.lookup().uid.get(uid) {
                for kind in kinds {
                    indexes.extend(group.kinds.get(*kind).into_iter().flatten().copied());
                }
                indexes.sort_unstable();
                indexes.dedup();
                actions.extend(indexes.drain(..).map(|i| &block.values[i]));
            }
        }
        actions.into_iter()
    }

    pub(crate) fn for_source<'a>(
        &'a self,
        uid: &str,
    ) -> impl DoubleEndedIterator<Item = &'a Action> + use<'a> {
        self.matching(|index| index.source.get(uid).map(Vec::as_slice))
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
            &mut Arc::make_mut(&mut self.blocks)[index / BLOCK_SIZE]
        } else {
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
    fn receipt(sequence: u64) -> Action {
        Action {
            sequence,
            at: 1,
            at_ms: None,
            uid: "unit".into(),
            recipe: 2001,
            kind: "unit_train".into(),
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
        history[0].kind = "other_kind".into();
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
