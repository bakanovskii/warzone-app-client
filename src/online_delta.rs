//! Revision-bound transport deltas. Game rules and durable save format are unchanged.
use crate::{
    online::Update,
    production::{Action, State},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const PROTOCOL: u32 = 1;

#[derive(Serialize)]
#[serde(untagged)]
pub enum Reply {
    Delta(Box<DeltaReply>),
    Snapshot(Box<Update>),
}
impl<'de> Deserialize<'de> for Reply {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if value.get("protocol").is_some() || value.get("delta").is_some() {
            if value.get("state").is_some() {
                return Err(serde::de::Error::custom("Ambiguous online reply"));
            }
            serde_json::from_value(value)
                .map(|delta| Self::Delta(Box::new(delta)))
                .map_err(serde::de::Error::custom)
        } else {
            serde_json::from_value(value)
                .map(|update| Self::Snapshot(Box::new(update)))
                .map_err(serde::de::Error::custom)
        }
    }
}

// Internally tagged enum decoding buffers JSON keys as strings; decode array
// indices explicitly instead of relying on serde_json's direct map-key adapter.
fn indices<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<BTreeMap<usize, T>, D::Error> {
    let input = BTreeMap::<String, T>::deserialize(d)?;
    let mut out = BTreeMap::new();
    for (key, value) in input {
        let index = key.parse::<usize>().map_err(serde::de::Error::custom)?;
        if key != index.to_string() || out.insert(index, value).is_some() {
            return Err(serde::de::Error::custom("Invalid delta index"));
        }
    }
    Ok(out)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeltaReply {
    pub protocol: u32,
    pub from_revision: u64,
    pub revision: u64,
    pub now_ms: i64,
    pub changed: bool,
    pub delta: StateDelta,
    pub message: String,
    pub visuals: Vec<crate::battle::VisualEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raid: Option<crate::battle::Mission>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub defences: Vec<crate::online::Defence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub standings: Vec<crate::online::Standing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub friends: Option<crate::online::FriendList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visit: Option<crate::online::BaseVisit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub award: Option<crate::online::LeagueNotice>,
}

impl DeltaReply {
    pub fn between(from_revision: u64, before: &State, update: Update) -> Result<Self, String> {
        let delta = StateDelta::between(before, &update.state)?;
        let Update {
            revision,
            now_ms,
            changed,
            state: _,
            message,
            visuals,
            raid,
            defences,
            standings,
            friends,
            visit,
            award,
        } = update;
        Ok(Self {
            protocol: PROTOCOL,
            from_revision,
            revision,
            now_ms,
            changed,
            delta,
            message,
            visuals,
            raid,
            defences,
            standings,
            friends,
            visit,
            award,
        })
    }

    fn expand(self, state: State) -> Update {
        Update {
            revision: self.revision,
            now_ms: self.now_ms,
            changed: self.changed,
            state,
            message: self.message,
            visuals: self.visuals,
            raid: self.raid,
            defences: self.defences,
            standings: self.standings,
            friends: self.friends,
            visit: self.visit,
            award: self.award,
        }
    }

    /// Preserve already committed command results after fetching a matching full
    /// snapshot. Never rerun a command just because its delta could not apply.
    pub fn recover(self, snapshot: Update) -> Update {
        if self.protocol == PROTOCOL && self.revision == snapshot.revision {
            let mut update = self.expand(snapshot.state);
            update.changed = true;
            update.now_ms = snapshot.now_ms;
            update.raid = update.raid.or(snapshot.raid);
            update
        } else {
            snapshot
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct MapDelta<T> {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, T>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<String>,
}
impl<T> Default for MapDelta<T> {
    fn default() -> Self {
        Self {
            set: BTreeMap::new(),
            remove: vec![],
        }
    }
}
impl<T> MapDelta<T> {
    fn is_empty(&self) -> bool {
        self.set.is_empty() && self.remove.is_empty()
    }
    fn remove_from(&self, map: &mut BTreeMap<String, impl Sized>) -> Result<(), String> {
        for key in &self.remove {
            if self.set.contains_key(key) || map.remove(key).is_none() {
                return Err("Invalid map delta removal".into());
            }
        }
        Ok(())
    }
}
impl<T: PartialEq + Clone> MapDelta<T> {
    fn between(before: &BTreeMap<String, T>, after: &BTreeMap<String, T>) -> Self {
        Self {
            set: after
                .iter()
                .filter(|(k, v)| before.get(*k) != Some(*v))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            remove: before
                .keys()
                .filter(|k| !after.contains_key(*k))
                .cloned()
                .collect(),
        }
    }
}

/// Objects use field names, entities use UIDs. Arrays are patched against their
/// exact original length and applied atomically, preserving simulation order.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum JsonDelta {
    Set {
        value: Value,
    },
    Object {
        set: BTreeMap<String, JsonDelta>,
        remove: Vec<String>,
    },
    Array {
        before: usize,
        length: usize,
        #[serde(deserialize_with = "indices")]
        set: BTreeMap<usize, JsonDelta>,
    },
}
impl JsonDelta {
    pub fn between(before: &Value, after: &Value) -> Option<Self> {
        if same_value(before, after) {
            return None;
        }
        Some(match (before, after) {
            (Value::Object(a), Value::Object(b)) => Self::Object {
                set: b
                    .iter()
                    .filter_map(|(k, v)| {
                        let patch = a.get(k).map_or_else(
                            || Some(Self::Set { value: v.clone() }),
                            |old| Self::between(old, v),
                        )?;
                        Some((k.clone(), patch))
                    })
                    .collect(),
                remove: a.keys().filter(|k| !b.contains_key(*k)).cloned().collect(),
            },
            (Value::Array(a), Value::Array(b)) => Self::Array {
                before: a.len(),
                length: b.len(),
                set: b
                    .iter()
                    .enumerate()
                    .filter_map(|(i, v)| {
                        let patch = a.get(i).map_or_else(
                            || Some(Self::Set { value: v.clone() }),
                            |old| Self::between(old, v),
                        )?;
                        Some((i, patch))
                    })
                    .collect(),
            },
            _ => Self::Set {
                value: after.clone(),
            },
        })
    }

    fn apply(&self, target: &mut Value) -> Result<(), String> {
        match self {
            Self::Set { value } => *target = value.clone(),
            Self::Object { set, remove } => {
                let map = target.as_object_mut().ok_or("Delta expected object")?;
                for key in remove {
                    if set.contains_key(key) || map.remove(key).is_none() {
                        return Err("Invalid JSON removal".into());
                    }
                }
                for (key, patch) in set {
                    if !map.contains_key(key) && !matches!(patch, Self::Set { .. }) {
                        return Err("Delta expected existing key".into());
                    }
                    patch.apply(map.entry(key).or_insert(Value::Null))?;
                }
            }
            Self::Array {
                before,
                length,
                set,
            } => {
                let values = target.as_array_mut().ok_or("Delta expected array")?;
                if values.len() != *before
                    || length.saturating_sub(*before) > set.len()
                    || set.keys().any(|i| i >= length)
                {
                    return Err("Invalid array delta bounds".into());
                }
                if (*before..*length).any(|i| !matches!(set.get(&i), Some(Self::Set { .. }))) {
                    return Err("Incomplete array delta append".into());
                }
                values.resize(*length, Value::Null);
                for (index, patch) in set {
                    patch.apply(&mut values[*index])?;
                }
            }
        }
        Ok(())
    }
}

// Save checksums distinguish -0.0 and 0.0; Value's numeric equality does not.
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) if a.is_f64() && b.is_f64() => {
            a.as_f64().unwrap().to_bits() == b.as_f64().unwrap().to_bits()
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_value(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, a)| b.get(k).is_some_and(|b| same_value(a, b)))
        }
        _ => a == b,
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionsDelta {
    pub before: usize,
    pub length: usize,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "indices"
    )]
    pub set: BTreeMap<usize, Action>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub append: Vec<Action>,
}
impl ActionsDelta {
    fn between(a: &[Action], b: &[Action]) -> Option<Self> {
        (a != b).then(|| Self {
            before: a.len(),
            length: b.len(),
            set: a
                .iter()
                .zip(b)
                .enumerate()
                .filter(|(_, (old, new))| old != new)
                .map(|(i, (_, new))| (i, new.clone()))
                .collect(),
            append: b.get(a.len()..).unwrap_or_default().to_vec(),
        })
    }
    fn apply(&self, actions: &mut Vec<Action>) -> Result<(), String> {
        if actions.len() != self.before
            || self.append.len() != self.length.saturating_sub(self.before)
            || self.set.keys().any(|i| *i >= self.length.min(self.before))
        {
            return Err("Invalid action history delta".into());
        }
        actions.truncate(self.length);
        for (i, action) in &self.set {
            actions[*i] = action.clone();
        }
        actions.extend(self.append.iter().cloned());
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateDelta {
    pub seed_sha256: String,
    pub revision: u64,
    pub camera: [f64; 3],
    pub selected: Option<String>,
    pub last_action_time: i64,
    #[serde(default, skip_serializing_if = "MapDelta::is_empty")]
    pub resources: MapDelta<i64>,
    #[serde(default, skip_serializing_if = "MapDelta::is_empty")]
    pub inventory: MapDelta<i64>,
    #[serde(default, skip_serializing_if = "MapDelta::is_empty")]
    pub entities: MapDelta<JsonDelta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<ActionsDelta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub systems: Option<JsonDelta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission: Option<JsonDelta>,
}
impl StateDelta {
    pub fn between(before: &State, after: &State) -> Result<Self, String> {
        if before.seed_sha256 != after.seed_sha256
            || before.format != after.format
            || before.test_only != after.test_only
        {
            return Err("Delta cannot replace profile identity".into());
        }
        let mut systems_before =
            serde_json::to_value(&before.systems).map_err(|e| e.to_string())?;
        let systems_after = serde_json::to_value(&after.systems).map_err(|e| e.to_string())?;
        // Response metadata and passive defence adjustments can change without
        // a saved command revision. Always overlay their authoritative values.
        if let Some(prefs) = systems_before
            .get_mut("preferences")
            .and_then(Value::as_object_mut)
        {
            for key in [
                "playerName",
                "pvpUnreadDefences",
                "pvpSeasonEnd",
                "pvpWeeklyHonor",
                "pvpRewardVersion",
                "league",
                "bronzeLimit",
                "silverLimit",
                "goldLimit",
                "honorLvL",
                "remainingMatches",
                "pvpPassiveWins",
                "pvpPassiveLosts",
            ] {
                if systems_after["preferences"].get(key).is_some() {
                    prefs.remove(key);
                }
            }
            // Send just the passive achievement counter, preserving normal
            // deltas for claimed tiers and all other achievement families.
            if systems_after["preferences"]["achievements"]["defend_base"]
                .get("progress")
                .is_some()
                && let Some(achievement) = prefs
                    .get_mut("achievements")
                    .and_then(|a| a.get_mut("defend_base"))
                    .and_then(Value::as_object_mut)
            {
                achievement.remove("progress");
            }
        }
        Ok(Self {
            seed_sha256: after.seed_sha256.clone(),
            revision: after.revision,
            camera: after.camera,
            selected: after.selected.clone(),
            last_action_time: after.last_action_time,
            resources: MapDelta::between(&before.resources, &after.resources),
            inventory: MapDelta::between(&before.inventory, &after.inventory),
            entities: MapDelta {
                set: after
                    .entities
                    .iter()
                    .filter_map(|(uid, value)| {
                        let patch = before.entities.get(uid).map_or_else(
                            || {
                                Some(JsonDelta::Set {
                                    value: value.clone(),
                                })
                            },
                            |old| JsonDelta::between(old, value),
                        )?;
                        Some((uid.clone(), patch))
                    })
                    .collect(),
                remove: before
                    .entities
                    .keys()
                    .filter(|uid| !after.entities.contains_key(*uid))
                    .cloned()
                    .collect(),
            },
            actions: ActionsDelta::between(&before.actions, &after.actions),
            systems: JsonDelta::between(&systems_before, &systems_after),
            mission: JsonDelta::between(
                &serde_json::to_value(&before.mission).map_err(|e| e.to_string())?,
                &serde_json::to_value(&after.mission).map_err(|e| e.to_string())?,
            ),
        })
    }

    pub fn apply(&self, before: &State) -> Result<State, String> {
        if self.seed_sha256 != before.seed_sha256 {
            return Err("Delta seed mismatch".into());
        }
        let mut next = before.clone();
        // Patch a candidate only; one bad path must not partially alter the live replica.
        self.resources.clone_apply(&mut next.resources)?;
        self.inventory.clone_apply(&mut next.inventory)?;
        self.entities.remove_from(&mut next.entities)?;
        for (uid, patch) in &self.entities.set {
            if !next.entities.contains_key(uid) && !matches!(patch, JsonDelta::Set { .. }) {
                return Err("Delta expected existing entity".into());
            }
            patch.apply(next.entities.entry(uid.clone()).or_insert(Value::Null))?;
        }
        if let Some(actions) = &self.actions {
            actions.apply(&mut next.actions)?;
        }
        if let Some(patch) = &self.systems {
            let mut value = serde_json::to_value(&next.systems).map_err(|e| e.to_string())?;
            patch.apply(&mut value)?;
            next.systems = serde_json::from_value(value).map_err(|e| e.to_string())?;
        }
        if let Some(patch) = &self.mission {
            let mut value = serde_json::to_value(&next.mission).map_err(|e| e.to_string())?;
            patch.apply(&mut value)?;
            next.mission = serde_json::from_value(value).map_err(|e| e.to_string())?;
        }
        next.revision = self.revision;
        next.camera = self.camera;
        next.selected.clone_from(&self.selected);
        next.last_action_time = self.last_action_time;
        Ok(next)
    }
}
impl<T: PartialEq + Clone> MapDelta<T> {
    fn clone_apply(&self, map: &mut BTreeMap<String, T>) -> Result<(), String> {
        self.remove_from(map)?;
        map.extend(self.set.clone());
        Ok(())
    }
}

/// Kept separately from local camera, selection and animation overlays.
pub struct Replica {
    pub revision: u64,
    pub state: State,
}
impl Replica {
    pub fn receive(&mut self, reply: Reply) -> Result<Update, String> {
        let update = match reply {
            Reply::Snapshot(update) => *update,
            Reply::Delta(delta) => {
                if delta.protocol != PROTOCOL
                    || delta.from_revision != self.revision
                    || delta.revision < self.revision
                    || delta.revision > self.revision.saturating_add(1)
                {
                    return Err("Online delta revision mismatch".into());
                }
                let state = delta.delta.apply(&self.state)?;
                delta.expand(state)
            }
        };
        if update.revision < self.revision
            || update.state.seed_sha256 != self.state.seed_sha256
            || update.state.format != self.state.format
            || update.state.test_only != self.state.test_only
        {
            return Err("Online snapshot identity/revision mismatch".into());
        }
        self.revision = update.revision;
        self.state = update.state.clone();
        Ok(update)
    }
}
