//! The saved journal keeps its JSON array format. Derived lookups are local to
//! an immutable journal and discarded before any mutable access.
use crate::production::Action;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::{Arc, OnceLock},
};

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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ActionHistory {
    values: Arc<Vec<Action>>,
    #[serde(skip)]
    lookup: OnceLock<Arc<Lookup>>,
}
impl ActionHistory {
    fn lookup(&self) -> &Lookup {
        self.lookup.get_or_init(|| {
            let mut lookup = Lookup::default();
            // Borrow IDs during the scan. The finished index owns one key per distinct ID.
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
    pub(crate) fn for_uid(&self, uid: &str) -> impl DoubleEndedIterator<Item = &Action> {
        self.lookup()
            .uid
            .get(uid)
            .map(|group| group.all.as_slice())
            .unwrap_or(&[])
            .iter()
            .map(|&i| &self.values[i])
    }
    pub(crate) fn of_kind(&self, kind: &str) -> impl DoubleEndedIterator<Item = &Action> {
        self.lookup()
            .kind
            .get(kind)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|&i| &self.values[i])
    }
    pub(crate) fn for_uid_kind(
        &self,
        uid: &str,
        kind: &str,
    ) -> impl DoubleEndedIterator<Item = &Action> {
        self.lookup()
            .uid
            .get(uid)
            .and_then(|group| group.kinds.get(kind))
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|&i| &self.values[i])
    }
    pub(crate) fn for_uid_kinds<'a>(
        &'a self,
        uid: &str,
        kinds: &[&str],
    ) -> impl DoubleEndedIterator<Item = &'a Action> + use<'a> {
        let mut indexes: Vec<_> = kinds
            .iter()
            .flat_map(|kind| {
                self.lookup()
                    .uid
                    .get(uid)
                    .and_then(|group| group.kinds.get(*kind))
                    .into_iter()
                    .flatten()
                    .copied()
            })
            .collect();
        indexes.sort_unstable();
        indexes.dedup();
        indexes.into_iter().map(|i| &self.values[i])
    }
    pub(crate) fn for_source(&self, uid: &str) -> impl DoubleEndedIterator<Item = &Action> {
        self.lookup()
            .source
            .get(uid)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|&i| &self.values[i])
    }
}
impl From<Vec<Action>> for ActionHistory {
    fn from(values: Vec<Action>) -> Self {
        Self {
            values: Arc::new(values),
            lookup: OnceLock::new(),
        }
    }
}
impl FromIterator<Action> for ActionHistory {
    fn from_iter<T: IntoIterator<Item = Action>>(values: T) -> Self {
        Vec::from_iter(values).into()
    }
}
impl PartialEq for ActionHistory {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}
impl Deref for ActionHistory {
    type Target = Vec<Action>;
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}
impl DerefMut for ActionHistory {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.lookup.take();
        Arc::make_mut(&mut self.values)
    }
}
impl<'a> IntoIterator for &'a ActionHistory {
    type Item = &'a Action;
    type IntoIter = std::slice::Iter<'a, Action>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.iter()
    }
}
impl<'a> IntoIterator for &'a mut ActionHistory {
    type Item = &'a mut Action;
    type IntoIter = std::slice::IterMut<'a, Action>;
    fn into_iter(self) -> Self::IntoIter {
        self.deref_mut().iter_mut()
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
        history.retain(|a| a.sequence != 2);
        assert_eq!(history.for_uid("unit").next().unwrap().sequence, 3);
        for a in &mut history {
            a.uid = "changed".into();
        }
        assert_eq!(history.for_uid("unit").count(), 0);
        assert_eq!(history.for_uid("changed").count(), 2);
        assert_eq!(before.len(), 2);
    }
}
