//! Revision-bound transport deltas. Game rules and durable save format are unchanged.
use crate::{
    action_history::ActionHistory,
    online::Update,
    production::{Action, State},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const PROTOCOL: u32 = 2;

#[derive(Serialize)]
#[serde(untagged)]
pub enum Reply {
    Delta(Box<DeltaReply>),
    Snapshot(Box<Update>),
}

/// A profile GET always describes the current state. Only a matching reply
/// from the original POST can additionally confirm the requested transition.
pub enum Recovery {
    Confirmed(Update),
    Unconfirmed(Update),
}

impl Recovery {
    pub fn from_snapshot(previous: u64, reply: Option<Reply>, snapshot: Update) -> Self {
        if let Some(Reply::Delta(delta)) = reply
            && delta.follows(previous)
            && delta.changed
            && delta.revision > previous
            && delta.revision == snapshot.revision
        {
            let mut update = delta.expand(snapshot.state);
            update.now_ms = snapshot.now_ms;
            update.raid = update.raid.or(snapshot.raid);
            return Self::Confirmed(update);
        }
        Self::Unconfirmed(snapshot)
    }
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
    pub replay: Option<crate::online::replay::Recording>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub award: Option<crate::online::LeagueNotice>,
}

impl DeltaReply {
    pub fn between(from_revision: u64, before: &State, update: Update) -> Result<Self, String> {
        Self::with_mission(from_revision, before, update, None, true)
    }

    pub fn with_mission(
        from_revision: u64,
        before: &State,
        update: Update,
        mission: Option<MissionPatch>,
        passive_status: bool,
    ) -> Result<Self, String> {
        let delta = StateDelta::with_mission(before, &update.state, mission, passive_status)?;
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
            replay,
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
            replay,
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
            replay: self.replay,
            award: self.award,
        }
    }

    fn follows(&self, revision: u64) -> bool {
        self.protocol == PROTOCOL
            && self.from_revision == revision
            && (revision..=revision.saturating_add(1)).contains(&self.revision)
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
fn apply_mission_delta(
    mission: &mut Option<crate::mission::Session>,
    patch: &JsonDelta,
) -> Result<(), String> {
    let mut units = None;
    let mut shell = None;
    if let Some(session) = mission
        && let JsonDelta::Object { set, remove } = patch
        && !remove.iter().any(|key| key == "battle")
        && let Some(JsonDelta::Object {
            set: battle,
            remove: battle_remove,
        }) = set.get("battle")
        && !battle_remove.iter().any(|key| key == "units")
        && let Some(unit_patch @ JsonDelta::Array { .. }) = battle.get("units")
    {
        let mut current = std::mem::take(&mut session.battle.units);
        unit_patch.apply_unit_array(&mut current)?;
        units = Some(current);
        let mut fields = set.clone();
        let JsonDelta::Object { set: battle, .. } = fields.get_mut("battle").unwrap() else {
            unreachable!()
        };
        battle.remove("units");
        shell = Some(JsonDelta::Object {
            set: fields,
            remove: remove.clone(),
        });
    }
    let mut value = serde_json::to_value(&*mission).map_err(|e| e.to_string())?;
    shell.as_ref().unwrap_or(patch).apply(&mut value)?;
    *mission = serde_json::from_value(value).map_err(|e| e.to_string())?;
    if let Some(units) = units {
        mission
            .as_mut()
            .ok_or("Delta expected mission")?
            .battle
            .units = units;
    }
    Ok(())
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
#[derive(Clone, Debug, Serialize, Deserialize)]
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

    fn check_array(
        actual: usize,
        before: usize,
        length: usize,
        set: &BTreeMap<usize, JsonDelta>,
    ) -> Result<(), String> {
        if actual != before
            || length.saturating_sub(before) > set.len()
            || set.keys().any(|&i| i >= length)
        {
            return Err("Invalid array delta bounds".into());
        }
        if (before..length).any(|i| !matches!(set.get(&i), Some(Self::Set { .. }))) {
            return Err("Incomplete array delta append".into());
        }
        Ok(())
    }

    pub(crate) fn apply_unit_array(
        &self,
        units: &mut Vec<crate::battle::Unit>,
    ) -> Result<(), String> {
        let Self::Array {
            before,
            length,
            set,
        } = self
        else {
            unreachable!()
        };
        Self::check_array(units.len(), *before, *length, set)?;
        units.truncate(*length);
        for (&index, patch) in set {
            let mut value = if index < units.len() {
                serde_json::to_value(&units[index]).map_err(|e| e.to_string())?
            } else {
                Value::Null
            };
            patch.apply(&mut value)?;
            let unit = serde_json::from_value(value).map_err(|e| e.to_string())?;
            if index < units.len() {
                units[index] = unit;
            } else {
                units.push(unit);
            }
        }
        Ok(())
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
                Self::check_array(values.len(), *before, *length, set)?;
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
    /// Original zero-based positions and receipt IDs, before any append.
    /// A checkpoint can omit thousands of old rows without resending the survivors.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archived: Vec<(usize, u64)>,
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
    fn between(a: &ActionHistory, b: &ActionHistory) -> Option<Self> {
        let common = a.common_prefix(b);
        // An ordinary append, edit or truncate needs no scan of the prefix.
        // For a checkpoint, prove that all survivors are byte-for-byte equal
        // and in their original order. Other changes use the ordinary patch.
        if common < a.len()
            && common < b.len()
            && a[common].sequence < b[common].sequence
            && let Some(delta) = Self::checkpoint(a, b, common)
        {
            return Some(delta);
        }
        (common != a.len() || common != b.len()).then(|| Self {
            archived: Vec::new(),
            before: a.len(),
            length: b.len(),
            set: a
                .since(common)
                .zip(b.since(common))
                .enumerate()
                .filter(|(_, (old, new))| old != new)
                .map(|(i, (_, new))| (common + i, new.clone()))
                .collect(),
            append: b.since(a.len()).cloned().collect(),
        })
    }

    fn checkpoint(a: &ActionHistory, b: &ActionHistory, common: usize) -> Option<Self> {
        let mut archived = Vec::new();
        let mut retained = common;
        for (i, old) in a.since(common).enumerate() {
            let new = b.get(retained)?;
            if old.sequence < new.sequence {
                archived.push((common + i, old.sequence));
            } else if old == new {
                retained += 1;
            } else {
                return None;
            }
        }
        Some(Self {
            before: a.len(),
            length: b.len(),
            archived,
            set: BTreeMap::new(),
            append: b.since(retained).cloned().collect(),
        })
    }

    fn apply(&self, actions: &mut ActionHistory) -> Result<(), String> {
        if actions.len() != self.before {
            return Err("Invalid action history length".into());
        }
        if let Some(&(first, _)) = self.archived.first() {
            if !self.set.is_empty()
                || self.before.checked_sub(self.archived.len())
                    != self.length.checked_sub(self.append.len())
                || self.archived.windows(2).any(|p| p[0].0 >= p[1].0)
                || self
                    .archived
                    .iter()
                    .any(|&(i, seq)| actions.get(i).is_none_or(|a| a.sequence != seq))
            {
                return Err("Invalid archived action references".into());
            }
            let old = actions.clone();
            actions.truncate(first);
            let mut archived = self.archived.iter().peekable();
            actions.extend(old.since(first).enumerate().filter_map(|(i, a)| {
                if archived.next_if(|item| item.0 == first + i).is_some() {
                    None
                } else {
                    Some(a.clone())
                }
            }));
            actions.extend(self.append.iter().cloned());
            return Ok(());
        }
        if self.append.len() != self.length.saturating_sub(self.before)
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
/// The same live battle transition can feed the replay and the wire delta.
pub struct MissionPatch(Option<JsonDelta>);

impl MissionPatch {
    pub fn between(
        before: &crate::mission::Session,
        after: &crate::mission::Session,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self(JsonDelta::between(
            &serde_json::to_value(before)?,
            &serde_json::to_value(after)?,
        )))
    }

    pub fn battle(&self) -> Option<&JsonDelta> {
        if let Some(JsonDelta::Object { set, .. }) = &self.0 {
            set.get("battle")
        } else {
            None
        }
    }

    fn public(mut self) -> Option<JsonDelta> {
        if let Some(JsonDelta::Object { set, .. }) = &mut self.0
            && let Some(JsonDelta::Object {
                set: fields,
                remove,
            }) = set.get_mut("battle")
        {
            fields.remove("lab_played");
            remove.retain(|key| key != "lab_played");
            if fields.is_empty() && remove.is_empty() {
                set.remove("battle");
            }
        }
        match self.0 {
            Some(JsonDelta::Object {
                ref set,
                ref remove,
            }) if set.is_empty() && remove.is_empty() => None,
            result => result,
        }
    }
}

impl StateDelta {
    pub fn between(before: &State, after: &State) -> Result<Self, String> {
        Self::with_mission(before, after, None, true)
    }

    fn with_mission(
        before: &State,
        after: &State,
        mission: Option<MissionPatch>,
        passive_status: bool,
    ) -> Result<Self, String> {
        if before.seed_sha256 != after.seed_sha256
            || before.format != after.format
            || before.facts != after.facts
            || before.test_only != after.test_only
        {
            return Err("Delta cannot replace profile identity".into());
        }
        let mut systems_before =
            serde_json::to_value(&before.systems).map_err(|e| e.to_string())?;
        let mut systems_after = serde_json::to_value(&after.systems).map_err(|e| e.to_string())?;
        // A passive overlay can have changed in the client without a revision.
        // On regular combat turns, leave those client values untouched.
        fn strip_status(systems: &mut Value, overlay: Option<&Value>) {
            if let Some(prefs) = systems
                .get_mut("preferences")
                .and_then(Value::as_object_mut)
            {
                for key in [
                    "playerName",
                    "pvpUnreadDefences",
                    "pvpSeasonEnd",
                    "pvpWeeklyHonor",
                    "pvpRewardVersion",
                    "pvpLeagueLimits",
                    "pvpTopPrizeRank",
                    "pvpRewardSchedule",
                    "pvpDuplicateSkalovCash",
                    "league",
                    "bronzeLimit",
                    "silverLimit",
                    "goldLimit",
                    "honorLvL",
                    "remainingMatches",
                    "pvpPassiveWins",
                    "pvpPassiveLosts",
                ] {
                    if overlay.is_none_or(|value| value["preferences"].get(key).is_some()) {
                        prefs.remove(key);
                    }
                }
                if overlay.is_none_or(|v| {
                    v["preferences"]["achievements"]["defend_base"]
                        .get("progress")
                        .is_some()
                }) && let Some(achievement) = prefs
                    .get_mut("achievements")
                    .and_then(|a| a.get_mut("defend_base"))
                    .and_then(Value::as_object_mut)
                {
                    achievement.remove("progress");
                }
            }
        }
        strip_status(
            &mut systems_before,
            passive_status.then_some(&systems_after),
        );
        if !passive_status {
            strip_status(&mut systems_after, None);
        }
        Ok(Self {
            seed_sha256: after.seed_sha256.clone(),
            revision: after.revision,
            camera: after.camera,
            selected: after.selected.clone(),
            last_action_time: after.last_action_time,
            resources: MapDelta::between(&before.resources, &after.resources),
            inventory: MapDelta::between(&before.inventory, &after.inventory),
            entities: if before.entities.same_allocation(&after.entities) {
                MapDelta::default()
            } else {
                MapDelta {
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
                }
            },
            actions: ActionsDelta::between(&before.actions, &after.actions),
            systems: JsonDelta::between(&systems_before, &systems_after),
            mission: if let Some(mission) = mission {
                mission.public()
            } else {
                JsonDelta::between(
                    &serde_json::to_value(&before.mission).map_err(|e| e.to_string())?,
                    &serde_json::to_value(&after.mission).map_err(|e| e.to_string())?,
                )
            },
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
        if !self.entities.is_empty() {
            self.entities.remove_from(&mut next.entities)?;
            for (uid, patch) in &self.entities.set {
                if !next.entities.contains_key(uid) && !matches!(patch, JsonDelta::Set { .. }) {
                    return Err("Delta expected existing entity".into());
                }
                patch.apply(next.entities.entry(uid.clone()).or_insert(Value::Null))?;
            }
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
            apply_mission_delta(&mut next.mission, patch)?;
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
                if !delta.follows(self.revision) {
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
