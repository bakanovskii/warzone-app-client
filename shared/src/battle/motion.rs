//! Bounded, cosmetic playback of an already committed turn. Never changes rules,
//! RNG, saves or receipts. New commands append object-local queue rows while
//! existing movement, attacks and enemy responses finish playing.
use crate::{
    Entity, Scene, Track,
    battle::{Config, VisualEvent},
};
use std::collections::{BTreeMap, btree_map::Entry};

include!(concat!(env!("OUT_DIR"), "/asset_motion.rs"));
const ZOMBIE_REVEAL_SECONDS: f64 = 0.25;
// DeadEntityTask starts fading two seconds after the death pose begins.
// The extra time is visual only, never a queue barrier or an AI delay.
const DEATH_HOLD: f64 = 2.;
const DEATH_FADE: f64 = 2.;
#[derive(Clone, Debug)]
enum Kind {
    Move(Vec<[i32; 2]>),
    Attack {
        facing: String,
        clip_duration: f64,
        wait: f64,
        impact: f64,
    },
    Health {
        from: f64,
        to: i32,
        dim_until: f64,
    },
    Death,
}
#[derive(Clone, Debug)]
struct Stage {
    start: f64,
    duration: f64,
    kind: Kind,
}
#[derive(Clone, Debug)]
struct Actor {
    seed: Entity,
    visible_at: f64,
    fade_end: Option<f64>,
    converts: bool,
    stages: Vec<Stage>,
}

fn replaced(uid: &str, scene: &Scene) -> bool {
    let raised = crate::zombies::infected_uid(uid);
    scene
        .entities
        .iter()
        .any(|e| e.uid == uid || e.uid == raised)
}
#[derive(Clone, Debug, PartialEq)]
pub struct SoundCue {
    pub at: f64,
    pub type_id: u32,
    pub event: &'static str,
}
#[derive(Clone, Debug)]
pub struct Hit {
    pub target: String,
    pub clip: String,
    pub start: f64,
    pub end: f64,
    pub attack_end: f64,
    pub priority: u32,
}
#[derive(Clone, Copy, Debug)]
pub struct PvpDrop {
    pub at: f64,
    pub position: [f64; 2],
    pub loot: [i32; 3],
    pub stars: [u32; 2],
}
/// One signed change in visible HP for a simultaneous volley on a target.
#[derive(Clone, Debug)]
pub struct HealthChange {
    pub target: String,
    pub at: f64,
    pub position: [f64; 2],
    pub unit: bool,
    pub delta: i32,
}
#[derive(Default)]
struct Volley {
    impact: f64,
    delta: i32,
    end: f64,
}
pub struct Playback {
    actors: BTreeMap<String, Actor>,
    pub duration: f64,
    pub ghosts: Vec<Entity>,
    pub sounds: Vec<SoundCue>,
    pub hits: Vec<Hit>,
    aligned_hits: Vec<Hit>,
    health_changes: Vec<HealthChange>,
    pvp_drops: Vec<PvpDrop>,
    barriers: Vec<Barrier>,
}
#[derive(Clone)]
struct Barrier {
    kind: u8,
    unit: Option<String>,
    target: Option<String>,
    start: f64,
    end: f64,
}
pub struct Pose<'a> {
    pub x: f64,
    pub y: f64,
    pub hp: f64,
    pub facing: String,
    pub pose: &'static str,
    pub time: f64,
    pub original: &'a Entity,
    pub finished_death: bool,
    /// Render opacity. A dead squad may still fade after its tooltip and
    /// hit testing have ended, so only the renderer uses this instead of hidden().
    pub opacity: u8,
    pub target_dimmed: bool,
    pub converts: bool,
    /// Only a squad with no pending actions can turn for a new preview.
    pub can_aim: bool,
    waiting: bool,
}

impl Pose<'_> {
    pub fn hidden(&self) -> bool {
        self.waiting || self.finished_death
    }
}

// SceneBattle.queueUpdate0x553f1 examines every queued row on each frame.
// Its four previous-action predicates are object-local, not a global barrier.
// Death rows store the killer in pUnit and the victim in pFireTarget
// (queueAddDeath:from:0x5473d); treating the victim as pUnit serializes unrelated
// squads and also changes when friendly kill/death voices are admitted.
struct QueueRow<'a> {
    index: usize,
    kind: u8,
    unit: Option<&'a str>,
    target: Option<&'a str>,
    start: f64,
    end: f64,
}
impl QueueRow<'_> {
    fn blocks_unit(&self, unit: &str) -> bool {
        matches!(self.kind, 1 | 2) && self.unit == Some(unit)
            || matches!(self.kind, 2 | 3) && self.target == Some(unit)
    }
    fn blocks_target(&self, target: &str) -> bool {
        matches!(self.kind, 1 | 2) && self.unit == Some(target)
            || self.kind == 3 && self.target == Some(target)
    }
}

fn killer<'a>(events: &'a [VisualEvent], index: usize, victim: &str) -> Option<&'a str> {
    events[..index].iter().rev().find_map(|event| match event {
        VisualEvent::Attack {
            uid,
            target,
            damage,
            ..
        } if target == victim && *damage > 0 => Some(uid.as_str()),
        _ => None,
    })
}
fn facing(a: [i32; 2], b: [i32; 2], old: &str) -> String {
    match ((b[0] - a[0]).signum(), (b[1] - a[1]).signum()) {
        (1, 0) => "se",
        (0, 1) => "sw",
        (0, -1) => "ne",
        (-1, 0) => "nw",
        (-1, -1) => "n",
        (1, 1) => "s",
        (1, -1) => "e",
        (-1, 1) => "w",
        _ => old,
    }
    .into()
}
fn direction(e: &Entity) -> String {
    crate::entity_state::direction_name(e.direction as i32).into()
}

// A replacement killed by the garrison in the same turn is absent from both
// render scenes. Its death event identifies the conversion, and its victim
// supplies the original position and facing.
fn replacement<'a>(
    victim: &Entity,
    after: &'a Scene,
    events: &'a [VisualEvent],
    c: &Config,
) -> Option<(&'a str, Entity)> {
    let raised = crate::zombies::infected_uid(&victim.uid);
    if let Some(unit) = after.entities.iter().find(|e| e.uid == raised) {
        let mut seed = unit.clone();
        // A surviving replacement can already be wounded in the final scene.
        seed.archived["hp"] = unit.archived["hp_max"].clone();
        return Some((&unit.uid, seed));
    }
    let uid = events.iter().find_map(|event| match event {
        VisualEvent::Death { uid } if uid == &raised => Some(uid),
        _ => None,
    })?;
    let id = crate::zombies::infected_type(victim.type_id);
    let def = c.defs.get(&id)?;
    let enemy = victim.archived["enemy"] != true;
    let mut seed = victim.clone();
    seed.uid.clone_from(uid);
    seed.type_id = id;
    seed.name.clone_from(&def.alias);
    seed.tracks = c
        .unit_tracks(id, None, enemy, &direction(victim), "idle")?
        .clone();
    seed.archived["uid"] = uid.as_str().into();
    seed.archived["type"] = id.into();
    seed.archived["hp"] = def.health.into();
    seed.archived["hp_max"] = def.health.into();
    seed.archived["enemy"] = enemy.into();
    seed.archived["visual_model"] = serde_json::Value::Null;
    Some((uid, seed))
}

fn building_palette(e: &Entity) -> &'static str {
    if e.archived["black_building"] == true {
        "black/"
    } else {
        ""
    }
}

fn building_clip(e: &Entity, facing: &str, pose: &str) -> String {
    // Machine guns share a muzzle flash. The cannon includes the entire
    // building and recoil, so its two palettes have distinct attack clips.
    let color = if e.type_id == 1022 {
        building_palette(e)
    } else {
        ""
    };
    format!("building/{}/{color}{facing}/{pose}", e.type_id)
}
fn pose_tracks<'a>(c: &'a Config, e: &Entity, d: &str, pose: &str) -> Option<&'a [Track]> {
    if e.kind == "unit" {
        c.unit_tracks(
            e.type_id,
            e.archived["visual_model"].as_str(),
            e.archived["enemy"] == true,
            d,
            pose,
        )
    } else {
        c.animations.get(&building_clip(e, d, pose))
    }
    .map(Vec::as_slice)
}

fn duration(c: &Config, e: &Entity, d: &str, pose: &str) -> f64 {
    pose_tracks(c, e, d, pose)
        .map(|ts| {
            ts.iter()
                .map(|t| t.frames.len() as f64 / t.fps.max(1.))
                .fold(0., f64::max)
        })
        .unwrap_or(0.35)
        .max(0.05)
}
// AttackBattleAction and AttackEntityTask line up the firing frames of units
// attacking the same target. Use the actual muzzle frames of the mobile poses:
// e.g. the 34th Flash frame of artillery does not exist in the 7-frame IPA pose.
fn muzzle_frame(model: &str, building: Option<u32>) -> Option<usize> {
    if let Some(id) = building {
        BUILDING_MUZZLES
            .iter()
            .find_map(|&(key, n)| (key == id).then_some(n))
    } else {
        UNIT_MUZZLES
            .iter()
            .find_map(|&(prefix, n)| model.starts_with(prefix).then_some(n))
    }
}

fn flash_delay(tracks: &[Track], frame: usize) -> Option<f64> {
    // The cannon's first layer is a single static shadow.
    let track = tracks.iter().max_by_key(|t| t.frames.len())?;
    if frame >= track.frames.len() || !track.fps.is_finite() || track.fps <= 0. {
        return None;
    }
    Some(frame as f64 / track.fps)
}

pub(super) fn validate_muzzles(c: &Config) -> Result<(), String> {
    for (name, tracks) in c.animations.iter().filter(|(k, _)| k.ends_with("/attack")) {
        let building = name
            .strip_prefix("building/")
            .and_then(|k| k.split('/').next()?.parse().ok());
        if let Some(frame) = muzzle_frame(name, building)
            && flash_delay(tracks, frame).is_none()
        {
            return Err(format!("Invalid muzzle frame {frame} or FPS for {name}"));
        }
    }
    Ok(())
}

fn windup(c: &Config, e: &Entity, facing: &str) -> f64 {
    let model = e.archived["visual_model"]
        .as_str()
        .or_else(|| c.defs.get(&e.type_id).map(|d| d.model.as_str()))
        .unwrap_or_default();
    let building = (e.kind != "unit").then_some(e.type_id);
    let Some(frame) = muzzle_frame(model, building) else {
        return 0.; // The BMP and tank already fire on frame one.
    };
    pose_tracks(c, e, facing, "attack")
        .and_then(|tracks| flash_delay(tracks, frame))
        .unwrap_or(0.)
}

impl Playback {
    pub fn display_hits(&self, new_interface: bool) -> &[Hit] {
        if new_interface {
            &self.aligned_hits
        } else {
            &self.hits
        }
    }

    pub fn take_health_changes(&mut self) -> Vec<HealthChange> {
        std::mem::take(&mut self.health_changes)
    }

    pub fn snapshot(&self, elapsed: f64) -> serde_json::Value {
        serde_json::json!({"elapsed":elapsed,"duration":self.duration,"hits":self.display_hits(true).iter().filter(|h|h.start<=elapsed && elapsed<h.end).map(|h|serde_json::json!({"target":h.target,"clip":h.clip,"time":elapsed-h.start})).collect::<Vec<_>>(),"actors":self.actors.keys().filter_map(|uid|self.sample(uid,elapsed).map(|p|serde_json::json!({"uid":uid,"x":p.x,"y":p.y,"hp":p.hp,"pose":p.pose,"facing":p.facing,"finished_death":p.finished_death}))).collect::<Vec<_>>()})
    }
    pub fn new(before: &Scene, after: &Scene, c: &Config, events: &[VisualEvent]) -> Self {
        Self::scheduled(before, after, c, events, &[], 0.)
    }
    /// Keep cosmetic poses alive independently of turn and replay timing.
    pub fn visual_duration(&self) -> f64 {
        self.actors
            .values()
            .filter_map(|a| a.fade_end)
            .fold(self.duration, f64::max)
    }

    /// Sequential replay steps use a fresh clock. Carry only the remaining
    /// death poses across that boundary, never sounds, hits or queue barriers.
    pub fn inherit_fades(&mut self, previous: Self, elapsed: f64, after: &Scene) {
        for (uid, mut actor) in previous.actors {
            let Some(end) = actor.fade_end.filter(|&t| t > elapsed) else {
                continue;
            };
            if self.actors.contains_key(&uid) || replaced(&uid, after) {
                continue;
            }
            actor.fade_end = Some(end - elapsed);
            actor.visible_at = 0.;
            for stage in &mut actor.stages {
                stage.start -= elapsed;
            }
            self.ghosts.push(actor.seed.clone());
            self.actors.insert(uid, actor);
        }
    }
    /// Keep active object-local rows when a different squad receives an order.
    /// Reusing the durable scene alone would drop its queued fire/death/audio.
    pub fn append(
        &mut self,
        before: &Scene,
        after: &Scene,
        c: &Config,
        events: &[VisualEvent],
        elapsed: f64,
    ) {
        let next = Self::scheduled(before, after, c, events, &self.barriers, elapsed);
        // A new order can arrive while only fades are playing. Do not retain
        // all the previous actors indefinitely or obscure a reused uid.
        self.actors.retain(|uid, actor| match actor.fade_end {
            Some(end) => end > elapsed && !next.actors.contains_key(uid) && !replaced(uid, after),
            None => elapsed < self.duration,
        });
        for (uid, actor) in next.actors {
            match self.actors.entry(uid) {
                Entry::Occupied(mut entry) => {
                    let old = entry.get_mut();
                    old.fade_end = actor.fade_end;
                    for mut stage in actor.stages {
                        // Start a later health tween from the currently visible HP.
                        if let Kind::Health { from, .. } = &mut stage.kind {
                            *from = Self::sample_actor(old, stage.start).hp;
                        }
                        old.stages.push(stage);
                        old.stages.sort_by(|a, b| a.start.total_cmp(&b.start));
                    }
                }
                Entry::Vacant(entry) => {
                    entry.insert(actor);
                }
            }
        }
        self.hits.extend(next.hits);
        self.aligned_hits.extend(next.aligned_hits);
        self.health_changes.extend(next.health_changes);
        self.health_changes.sort_by(|a, b| a.at.total_cmp(&b.at));
        self.pvp_drops.extend(next.pvp_drops);
        self.sounds.extend(next.sounds);
        self.sounds.sort_by(|a, b| a.at.total_cmp(&b.at));
        self.barriers = next.barriers;
        self.duration = self.duration.max(next.duration);
        self.ghosts = self
            .actors
            .values()
            .filter(|a| !after.entities.iter().any(|e| e.uid == a.seed.uid))
            .map(|a| a.seed.clone())
            .collect();
    }
    fn scheduled(
        before: &Scene,
        after: &Scene,
        c: &Config,
        events: &[VisualEvent],
        previous: &[Barrier],
        offset: f64,
    ) -> Self {
        let mut out = Self {
            actors: BTreeMap::new(),
            duration: 0.,
            ghosts: vec![],
            sounds: vec![],
            hits: vec![],
            aligned_hits: vec![],
            health_changes: vec![],
            pvp_drops: vec![],
            barriers: vec![],
        };
        let mut queue: Vec<QueueRow<'_>> = previous
            .iter()
            .filter(|r| r.end > offset)
            .map(|r| QueueRow {
                index: usize::MAX,
                kind: r.kind,
                unit: r.unit.as_deref(),
                target: r.target.as_deref(),
                start: r.start,
                end: r.end,
            })
            .collect();
        for (event_index, event) in events.iter().take(4096).enumerate() {
            let (uid, target) = match event {
                VisualEvent::Move { uid, .. } | VisualEvent::Death { uid } => (uid, None),
                VisualEvent::Attack { uid, target, .. } => (uid, Some(target)),
            };
            for id in std::iter::once(uid).chain(target) {
                if !out.actors.contains_key(id)
                    && let Some(e) = before
                        .entities
                        .iter()
                        .chain(&after.entities)
                        .find(|e| &e.uid == id)
                {
                    out.actors.insert(
                        id.clone(),
                        Actor {
                            seed: e.clone(),
                            visible_at: 0.,
                            fade_end: None,
                            converts: false,
                            stages: vec![],
                        },
                    );
                }
            }
            let Some(actor) = out.actors.get(uid) else {
                continue;
            };
            let (kind, unit, queue_target, time) = match event {
                VisualEvent::Move { uid, route } => (
                    1,
                    Some(uid.as_str()),
                    None,
                    route.len().saturating_sub(1) as f64 * TILE_SECONDS,
                ),
                VisualEvent::Attack {
                    uid,
                    target,
                    facing,
                    ..
                } => (
                    2,
                    Some(uid.as_str()),
                    Some(target.as_str()),
                    if [2000, 2001, 2018, 1021].contains(&actor.seed.type_id) {
                        2.
                    } else {
                        duration(c, &actor.seed, facing, "attack")
                    },
                ),
                VisualEvent::Death { uid } => (
                    3,
                    killer(events, event_index, uid),
                    Some(uid.as_str()),
                    duration(c, &actor.seed, &direction(&actor.seed), "death"),
                ),
            };
            // A piercing shot records both hits for loot and replay. Share
            // the first hit's timeline instead of firing the tank a second time.
            let paired = kind == 2
                && actor.seed.type_id == super::TANK
                && queue.last().is_some_and(|r| {
                    r.index != usize::MAX
                        && r.kind == 2
                        && r.unit == unit
                        && r.target != queue_target
                });
            let start = if paired {
                queue.last().unwrap().start
            } else {
                queue
                    .iter()
                    .filter(|row| {
                        // A corpse keeps its own cosmetic row, but must never
                        // postpone a new movement command, including the killer's.
                        if matches!(event, VisualEvent::Move { .. }) && row.kind == 3 {
                            return false;
                        }
                        unit.is_some_and(|unit| row.blocks_unit(unit))
                            || queue_target.is_some_and(|target| row.blocks_target(target))
                    })
                    .map(|row| row.end)
                    .fold(offset, f64::max)
            };
            queue.push(QueueRow {
                index: event_index,
                kind,
                unit,
                target: queue_target,
                start,
                end: start + time,
            });
            // The replacement occupies the casualty's tile. Keep it hidden
            // until the death animation ends and delay orders involving it.
            if matches!(event, VisualEvent::Death { .. })
                && actor.seed.kind == "unit"
                && let Some((id, seed)) =
                    replacement(&actor.seed, after, &events[event_index + 1..], c)
            {
                // Only an actual replacement carries the preview into the attack.
                // Replays have the same replacement events without a selection.
                out.actors.get_mut(uid).unwrap().converts = true;
                let visible_at = start + time;
                out.actors.insert(
                    id.to_owned(),
                    Actor {
                        seed,
                        visible_at,
                        fade_end: None,
                        converts: false,
                        stages: vec![],
                    },
                );
                queue.push(QueueRow {
                    index: usize::MAX,
                    kind: 1,
                    unit: Some(id),
                    target: None,
                    start,
                    end: visible_at + ZOMBIE_REVEAL_SECONDS,
                });
            } else if matches!(event, VisualEvent::Death { .. })
                && actor.seed.kind == "unit"
                && !after.entities.iter().any(|e| &e.uid == uid)
                && c.unit_tracks(
                    actor.seed.type_id,
                    actor.seed.archived["visual_model"].as_str(),
                    actor.seed.archived["enemy"] == true,
                    &direction(&actor.seed),
                    "death",
                )
                .is_some()
            {
                out.actors.get_mut(uid).unwrap().fade_end =
                    Some(start + time.max(DEATH_HOLD) + DEATH_FADE);
            }
        }
        // Queue insertion order and start-time order need not agree: a later
        // independent actor can start before an earlier blocked row. Build
        // health tweens and hit-priority replacement in actual playback order.
        queue.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.index.cmp(&b.index)));
        out.barriers = queue
            .iter()
            .map(|r| Barrier {
                kind: r.kind,
                unit: r.unit.map(str::to_owned),
                target: r.target.map(str::to_owned),
                start: r.start,
                end: r.end,
            })
            .collect();
        // The same target can be attacked more than once in a single turn.
        // Match only shots starting on the same queue tick, never separate turns.
        let mut volleys = BTreeMap::new();
        for row in &queue {
            if let Some(VisualEvent::Attack {
                uid,
                target,
                facing,
                ..
            }) = events.get(row.index)
            {
                let volley = volleys
                    .entry((row.start.to_bits(), target.as_str()))
                    .or_insert_with(Volley::default);
                let prepare = windup(c, &out.actors[uid].seed, facing);
                volley.impact = volley.impact.max(prepare);
                volley.end = volley.end.max(row.end);
            }
        }
        for row in queue {
            if row.index == usize::MAX {
                continue;
            }
            let event_index = row.index;
            let event = &events[event_index];
            let uid = match event {
                VisualEvent::Move { uid, .. }
                | VisualEvent::Attack { uid, .. }
                | VisualEvent::Death { uid } => uid,
            };
            let actor = &out.actors[uid];
            let (kind, time) = match event {
                VisualEvent::Move { route, .. } => (
                    Kind::Move(route.clone()),
                    route.len().saturating_sub(1) as f64 * TILE_SECONDS,
                ),
                VisualEvent::Attack { target, facing, .. } => {
                    let impact = volleys[&(row.start.to_bits(), target.as_str())].impact;
                    (
                        Kind::Attack {
                            facing: facing.clone(),
                            clip_duration: duration(c, &actor.seed, facing, "attack"),
                            wait: impact - windup(c, &actor.seed, facing),
                            impact,
                        },
                        row.end - row.start,
                    )
                }
                VisualEvent::Death { .. } => (
                    Kind::Death,
                    duration(c, &actor.seed, &direction(&actor.seed), "death"),
                ),
            };
            let start = row.start;
            let entity = &actor.seed;
            let secondary = entity.type_id == super::TANK
                && row.kind == 2
                && event_index > 0
                && matches!(&events[event_index-1],VisualEvent::Attack{uid:other,target,..} if other==uid && Some(target.as_str())!=row.target);
            let friendly = entity.archived["enemy"] != true;
            let unit = (2000..3000).contains(&entity.type_id);
            let mut cue = |at, e: &Entity, event| {
                out.sounds.push(SoundCue {
                    at,
                    type_id: e.type_id,
                    event,
                })
            };
            match event {
                VisualEvent::Move { .. } if friendly && unit => cue(start, entity, "order"),
                VisualEvent::Attack { .. } if !secondary => {
                    if friendly && unit {
                        cue(start, entity, "fire");
                    }
                    cue(start, entity, "shoot");
                }
                VisualEvent::Death { uid } => {
                    // Death is a voice line, like fire and damage. Only weapon
                    // effects are shared by both armies.
                    if friendly && unit {
                        cue(start, entity, "death");
                    }
                    // queueRunDeath voices the surviving attacker after the shot.
                    if let Some(attacker) = events[..event_index]
                        .iter()
                        .rev()
                        .find_map(|e| {
                            if let VisualEvent::Attack {
                                uid: attacker,
                                target,
                                ..
                            } = e
                            {
                                (target == uid).then_some(attacker)
                            } else {
                                None
                            }
                        })
                        .and_then(|uid| before.entities.iter().find(|e| &e.uid == uid))
                        && (2000..3000).contains(&attacker.type_id)
                        && attacker.archived["enemy"] != true
                    {
                        cue(start, attacker, "kill");
                    }
                }
                _ => {}
            }
            // SceneBattle.queueRunAttack0x52e8d starts the victim's hit clip
            // at the start of the attack, using the attacker's endamageAnim.
            if let VisualEvent::Attack { target, .. } = event
                && let Some(clip) = c.hit_types.get(&entity.type_id)
                && let Some(asset) = c.hit_clips.get(clip)
            {
                let duration = asset
                    .tracks
                    .iter()
                    .map(|t| {
                        if t.fps > 0. {
                            t.frames.len() as f64 / t.fps
                        } else {
                            0.
                        }
                    })
                    .fold(0., f64::max);
                let active = out
                    .hits
                    .iter_mut()
                    .rev()
                    .find(|h| h.target == *target && h.start <= start && start < h.end);
                // Unit0xc77cd / Building0xc2ccd: equal or lower priority
                // does not restart a playing clip. A stronger hit replaces it.
                let blocked = active
                    .as_ref()
                    .is_some_and(|h| h.priority >= asset.priority);
                if !blocked && duration > 0. {
                    if let Some(h) = active {
                        h.end = start;
                    }
                    out.hits.push(Hit {
                        target: target.clone(),
                        clip: clip.clone(),
                        start,
                        end: (start + duration).min(start + time),
                        attack_end: start + time,
                        priority: asset.priority,
                    });
                }
            }
            if !secondary {
                out.actors.get_mut(uid).unwrap().stages.push(Stage {
                    start,
                    duration: time,
                    kind,
                });
            }
            out.duration = out.duration.max(start + time);
            if let VisualEvent::Attack {
                target,
                damage,
                loot,
                stars,
                ..
            } = event
            {
                if (*stars != [0; 2] || *loot != [0; 3])
                    && let Some(target) = out.actors.get(target)
                {
                    out.pvp_drops.push(PvpDrop {
                        at: start,
                        position: [target.seed.x, target.seed.y],
                        loot: *loot,
                        stars: *stars,
                    });
                    if stars[1] == 3 {
                        out.duration = out
                            .duration
                            .max(start + 1.25 + f64::from(3_u32.saturating_sub(stars[0])) * 0.12);
                    }
                }
                if *damage == 0 {
                    continue;
                } // Firing still plays; no second health tween.
                if let Some(a) = out.actors.get_mut(target) {
                    let hp = a
                        .stages
                        .iter()
                        .rev()
                        .find_map(|s| {
                            if let Kind::Health { to, .. } = s.kind {
                                Some(to)
                            } else {
                                None
                            }
                        })
                        .unwrap_or_else(|| a.seed.archived["hp"].as_i64().unwrap_or(0) as i32);
                    // A finishing shot can overkill. Never float more than the
                    // remaining HP or more healing than the missing HP.
                    let max = a.seed.archived["hp_max"]
                        .as_i64()
                        .unwrap_or(i32::MAX as i64)
                        .clamp(0, i32::MAX as i64) as i32;
                    let delta = hp.saturating_sub(*damage).clamp(0, max) - hp.clamp(0, max);
                    let volley = volleys
                        .get_mut(&(start.to_bits(), target.as_str()))
                        .unwrap();
                    volley.delta += delta;
                    // Keep the victim dark through the last shooter's follow-through.
                    // The HP tween, muzzle frame and hit effect have separate clocks.
                    let dim_until = if delta < 0 { volley.end } else { start };
                    // Speak once for the hit. A fatal hit has its own death cue,
                    // sometimes using the exact same recording as damage.
                    if *damage > 0
                        && *damage < hp
                        && (2000..3000).contains(&a.seed.type_id)
                        && a.seed.archived["enemy"] != true
                    {
                        cue(start, &a.seed, "damage");
                    }
                    // Unit.updateProgressHealth:usingJuggler: uses a 1.5s
                    // linear width tween, starting with battleDoAttack.
                    let from = out.sample(target, start).map_or(hp as f64, |p| p.hp);
                    out.actors.get_mut(target).unwrap().stages.push(Stage {
                        start,
                        duration: 1.5,
                        kind: Kind::Health {
                            from,
                            to: hp - damage,
                            dim_until,
                        },
                    });
                }
            }
        }
        // Keep the IPA priority decision and classic hit clock intact.
        // The aligned track starts at contact and never prolongs an attack.
        for hit in &out.hits {
            let volley = &volleys[&(hit.start.to_bits(), hit.target.as_str())];
            let mut aligned = hit.clone();
            aligned.start += volley.impact;
            // Shift the same visible interval, including truncation by a
            // higher-priority hit. Never loop a short clip for a longer partner.
            aligned.end = (hit.end + volley.impact).min(volley.end);
            aligned.attack_end = volley.end;
            if aligned.start < aligned.end {
                out.aligned_hits.push(aligned);
            }
        }
        for ((start, target), volley) in volleys {
            let at = f64::from_bits(start) + volley.impact;
            if volley.delta != 0
                && let Some(pose) = out.sample(target, at)
            {
                let change = HealthChange {
                    target: target.to_owned(),
                    at,
                    position: [pose.x, pose.y],
                    unit: pose.original.kind == "unit",
                    delta: volley.delta,
                };
                out.health_changes.push(change);
            }
        }
        out.health_changes.sort_by(|a, b| a.at.total_cmp(&b.at));
        out.sounds.sort_by(|a, b| a.at.total_cmp(&b.at));
        out.duration = out.hits.iter().map(|h| h.end).fold(out.duration, f64::max);
        out.ghosts = out
            .actors
            .values()
            .filter(|a| !after.entities.iter().any(|e| e.uid == a.seed.uid))
            .map(|a| a.seed.clone())
            .collect();
        out
    }
    pub fn take_pvp_drops(&mut self) -> Vec<PvpDrop> {
        std::mem::take(&mut self.pvp_drops)
    }
    pub fn sample(&self, uid: &str, elapsed: f64) -> Option<Pose<'_>> {
        Some(Self::sample_actor(self.actors.get(uid)?, elapsed))
    }
    /// Camera cues follow the animated position, including movement queued
    /// before the lethal hit. The committed scene already omits the casualty.
    pub fn death_at(&self, uid: &str) -> Option<(f64, [f64; 2])> {
        let actor = self.actors.get(uid)?;
        let death = actor
            .stages
            .iter()
            .find(|s| matches!(s.kind, Kind::Death))?;
        let pose = Self::sample_actor(actor, death.start);
        Some((death.start, [pose.x, pose.y]))
    }
    fn sample_actor(a: &Actor, elapsed: f64) -> Pose<'_> {
        let mut p = Pose {
            x: a.seed.x,
            y: a.seed.y,
            hp: a.seed.archived["hp"].as_f64().unwrap_or(0.),
            facing: direction(&a.seed),
            pose: "idle",
            time: elapsed,
            original: &a.seed,
            finished_death: false,
            opacity: if elapsed < a.visible_at { 0 } else { 255 },
            target_dimmed: false,
            converts: a.converts,
            can_aim: elapsed >= a.visible_at,
            waiting: elapsed < a.visible_at,
        };
        for s in &a.stages {
            // An attack's wind-up can still use the idle sprite. Other actors'
            // unfinished animations must not block this one from taking aim.
            if elapsed < s.start + s.duration {
                p.can_aim = false;
            }
            if elapsed < s.start {
                break;
            }
            let local = (elapsed - s.start).max(0.);
            match &s.kind {
                Kind::Move(route) if route.len() > 1 => {
                    let t = (local / TILE_SECONDS).min((route.len() - 1) as f64);
                    let i = (t.floor() as usize).min(route.len() - 2);
                    let f = (t - i as f64).min(1.);
                    p.x = route[i][0] as f64 + (route[i + 1][0] - route[i][0]) as f64 * f - 16.;
                    p.y = route[i][1] as f64 + (route[i + 1][1] - route[i][1]) as f64 * f - 16.;
                    p.facing = facing(route[i], route[i + 1], &p.facing);
                    p.pose = if local < s.duration { "run" } else { "idle" };
                    p.time = local;
                }
                Kind::Attack {
                    facing,
                    clip_duration,
                    wait,
                    impact,
                } => {
                    p.facing = facing.clone();
                    let delay = if *wait > 0. && local < s.duration {
                        *wait
                    } else {
                        0.
                    };
                    if local < delay || local >= s.duration {
                        p.pose = "idle";
                        p.time = local;
                    } else {
                        p.pose = "attack";
                        // Only shorten the follow-through, never the wind-up or queue row.
                        let catch_up = if local > *impact {
                            delay * (local - impact) / (s.duration - impact)
                        } else {
                            0.
                        };
                        p.time = (local - delay + catch_up).min((clip_duration - 0.00001).max(0.));
                    }
                }
                Kind::Health {
                    from,
                    to,
                    dim_until,
                } => {
                    p.target_dimmed |= elapsed < *dim_until;
                    p.hp = from + (*to as f64 - from) * (local / s.duration).clamp(0., 1.);
                }
                Kind::Death => {
                    p.pose = "death";
                    p.time = local.min((s.duration - 0.00001).max(0.));
                    p.hp = 0.;
                    p.finished_death = local >= s.duration;
                    if p.finished_death {
                        p.opacity = a.fade_end.map_or(0, |end| {
                            (255. * ((end - elapsed) / DEATH_FADE).clamp(0., 1.)).round() as u8
                        });
                    }
                    // Unlike a squad, a structure keeps its intact tracks until
                    // the ruin replaces it. Do not light up that last frame.
                    p.target_dimmed = a.seed.kind != "unit" && !p.finished_death;
                }
                _ => {}
            }
        }
        p.can_aim &= p.pose == "idle" && p.hp > 0.;
        p
    }
    pub fn aim_tracks<'a>(c: &'a Config, current: &'a Entity, facing: &str) -> &'a [Track] {
        c.unit_tracks(
            current.type_id,
            current.archived["visual_model"].as_str(),
            current.archived["enemy"] == true,
            facing,
            "idle",
        )
        .map(Vec::as_slice)
        .unwrap_or(&current.tracks)
    }
    pub fn tracks<'a>(c: &'a Config, p: &Pose<'a>, current: &'a Entity) -> &'a [Track] {
        if current.kind != "unit" {
            if p.finished_death {
                return &current.tracks;
            }
            if matches!(current.type_id, 1021 | 1022 | 1036)
                && p.original.archived["state"] != 0
                && (p.pose == "attack"
                    || p.facing != crate::entity_state::direction_name(p.original.direction as i32))
            {
                if current.type_id == 1022
                    && p.pose == "attack"
                    && let Some(tracks) = c
                        .animations
                        .get(&building_clip(p.original, &p.facing, "attack"))
                {
                    return tracks;
                }
                let color = building_palette(p.original);
                let id = if current.type_id == 1036 {
                    1021
                } else {
                    current.type_id
                };
                if let Some(tracks) = c.sprites.get(&format!("{id}/{color}{}/done", p.facing)) {
                    return tracks;
                }
            }
            return &p.original.tracks;
        }
        // A hit-only health tween must keep the exact idle art already shown
        // by the committed scene, including its model, palette and mirroring.
        if p.pose == "idle" && p.facing == direction(current) {
            return &current.tracks;
        }
        if p.pose != "idle"
            && let Some(t) = c.unit_tracks(
                current.type_id,
                current.archived["visual_model"].as_str(),
                current.archived["enemy"] == true,
                &p.facing,
                p.pose,
            )
        {
            return t;
        }
        Self::aim_tracks(c, current, &p.facing)
    }
}

pub fn building_attack_sprite(
    type_id: u32,
    facing: &str,
    mut sprite: crate::Sprite,
) -> Option<crate::Sprite> {
    if !matches!(type_id, 1021 | 1036) {
        return Some(sprite);
    }
    // The turret attack atlas includes a second barrel and black camouflage.
    // Keep the flash beyond the muzzle in the original building coordinates.
    let (edge, right) = match facing {
        "ne" | "se" => (31., true),
        "nw" | "sw" => (-35., false),
        _ => return None,
    };
    let pixels = f64::from(sprite.src[2]);
    let step = sprite.rect[2] / pixels;
    let cut = ((edge - sprite.rect[0]) / step).clamp(0., pixels);
    if right {
        let skip = cut.ceil() as u32;
        sprite.src[0] += skip;
        sprite.src[2] -= skip;
        sprite.rect[0] += f64::from(skip) * step;
    } else {
        sprite.src[2] = cut.floor() as u32;
    }
    sprite.rect[2] = f64::from(sprite.src[2]) * step;
    (sprite.src[2] > 0).then_some(sprite)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muzzle_delay_uses_the_firing_direction_and_the_animated_layer() {
        let mut scene =
            Scene::load(&std::path::Path::new(env!("WARZONE_REPO_ROOT")).join("assets/pack"))
                .unwrap();
        let mut actor = scene.entities[0].clone();
        actor.kind = "unit".into();
        actor.type_id = 2001;
        actor.archived = serde_json::json!({});
        let c = scene.combat.as_mut().unwrap();
        assert_eq!(windup(c, &actor, "se"), 3. / 8.);
        let key = format!("{}/yellow/se/attack", c.defs[&2001].model);
        c.animations.get_mut(&key).unwrap()[0].fps = 16.;
        assert_eq!(windup(c, &actor, "se"), 3. / 16.);
        assert_eq!(windup(c, &actor, "nw"), 3. / 8.);
        actor.type_id = 2009;
        assert_eq!(windup(c, &actor, "se"), 0.);

        actor.kind = "building".into();
        actor.type_id = 1022;
        let key = "building/1022/se/attack";
        let layers = c.animations.get_mut(key).unwrap();
        assert_eq!(layers[0].frames.len(), 1);
        layers[0].fps = 0.;
        assert_eq!(windup(c, &actor, "se"), 1. / 30.);
        validate_muzzles(c).unwrap();
        let layers = c.animations.get_mut(key).unwrap();
        layers[1].frames = layers[0].frames.clone();
        assert!(validate_muzzles(c).unwrap_err().contains(key));
    }
}
