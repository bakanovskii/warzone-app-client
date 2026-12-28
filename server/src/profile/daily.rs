//! Daily missions live in the authoritative profile. Use the same transaction
//! for a raid, its replay and its contribution to the mission.
use super::{GameState, Mission, Scene};
use crate::{Error, Result, params, seasons};
use postgres::GenericClient;
use std::hash::{DefaultHasher, Hash, Hasher};
use warzone_shared::{battle::Battle, daily, raid_crate};

pub(super) fn due(state: &GameState, level: i64, now: i64) -> bool {
    level >= warzone_shared::tuning::DAILY_MIN_LEVEL
        && state.systems.is_some()
        && daily::due(state, now)
}

/// Events are written in the transaction that changes the profile. A queued
/// task has no activation date until it actually reaches the front.
#[derive(Clone, Copy)]
pub(super) struct Player<'a> {
    id: &'a str,
    track: bool,
}

impl<'a> Player<'a> {
    pub(super) fn new(id: &'a str, test: bool) -> Self {
        Self { id, track: !test }
    }

    fn issued(
        self,
        db: &mut impl GenericClient,
        before: &[i64],
        state: &GameState,
        now: i64,
    ) -> Result<()> {
        if !self.track || state.test_only {
            return Ok(());
        }
        let after = daily::mission_days(state);
        if after == before {
            return Ok(());
        }
        if let Some(&old) = before.first()
            && Some(&old) != after.first()
        {
            self.paid(db, old, true, state, now)?;
        }
        // Exclude existing saves from the launch cohort. Their true
        // assignment dates were never collected.
        db.execute(
            "INSERT INTO daily_mission_activity(account_id,mission_day,issued_on,queued,active_on)
             SELECT $1, date '1970-01-01'+day::int, stamp, pos>1, CASE WHEN pos=1 THEN stamp END
             FROM unnest($2::bigint[]) WITH ORDINALITY AS q(day,pos)
             CROSS JOIN (SELECT date '1970-01-01'+$3::bigint::int AS stamp) d
             WHERE NOT day=ANY($4::bigint[])
               AND NOT EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=$1)
             ON CONFLICT DO NOTHING",
            params![self.id, after, daily::day(now), before],
        )?;
        Ok(())
    }

    fn paid(
        self,
        db: &mut impl GenericClient,
        day: i64,
        auto: bool,
        state: &GameState,
        now: i64,
    ) -> Result<()> {
        // The new head might have been queued on the very same calendar day.
        let next = daily::current(state).map(|t| t.day);
        db.execute(
            "WITH paid AS (
               UPDATE daily_mission_activity SET claimed_on=date '1970-01-01'+$3::bigint::int,auto_claimed=$4
               WHERE account_id=$1 AND mission_day=date '1970-01-01'+$2::bigint::int AND claimed_on IS NULL
             )
             UPDATE daily_mission_activity SET active_on=date '1970-01-01'+$3::bigint::int
             WHERE account_id=$1 AND mission_day=date '1970-01-01'+$5::bigint::int AND active_on IS NULL",
            params![self.id,day,daily::day(now),auto,next],
        )?;
        Ok(())
    }

    pub(super) fn request(
        self,
        db: &mut impl GenericClient,
        op: &super::Operation,
        state: &GameState,
        now: i64,
    ) -> Result<()> {
        if !self.track || state.test_only {
            return Ok(());
        }
        match *op {
            super::Operation::ReadDaily(day) => {
                db.execute(
                    "UPDATE daily_mission_activity SET opened_on=date '1970-01-01'+$3::bigint::int
                     WHERE account_id=$1 AND mission_day=date '1970-01-01'+$2::bigint::int AND opened_on IS NULL",
                    params![self.id,day,daily::day(now)],
                )?;
            }
            super::Operation::ClaimDaily(day) => self.paid(db, day, false, state, now)?,
            _ => {}
        }
        Ok(())
    }

    fn played(self, db: &mut impl GenericClient, state: &GameState, now: i64) -> Result<()> {
        if !self.track || state.test_only {
            return Ok(());
        }
        if let Some(task) = daily::current(state) {
            db.execute(
                "UPDATE daily_mission_activity SET played_on=coalesce(played_on,stamp),
                    completed_on=CASE WHEN $4 THEN coalesce(completed_on,stamp) ELSE completed_on END
                 FROM (SELECT date '1970-01-01'+$3::bigint::int AS stamp) d
                 WHERE account_id=$1 AND mission_day=date '1970-01-01'+$2::bigint::int
                   AND (played_on IS NULL OR ($4 AND completed_on IS NULL))",
                params![self.id,task.day,daily::day(now),task.ready()],
            )?;
        }
        Ok(())
    }
}

pub(super) fn roll(
    db: &mut impl GenericClient,
    scene: &Scene,
    player: Player<'_>,
    state: &mut GameState,
    now: i64,
) -> Result<bool> {
    if !due(
        state,
        state.resources.get("level").copied().unwrap_or_default(),
        now,
    ) {
        return Ok(false);
    }
    let account = player.id;
    // Read the active week's rules and points together. The status attached
    // to the last browser response can belong to a different league or week.
    let Some(row) = db.query_opt(
        "SELECT r.version, coalesce(s.points,0),r.min_honor,r.top_rank
         FROM league_season l JOIN league_week_rules r ON r.season_end=l.ends
         LEFT JOIN league_week_scores s ON s.season_end=l.ends AND s.account_id=$1
         WHERE l.singleton=1 AND NOT EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=$1)",
        params![account],
    )?
    else {
        return Ok(false);
    };
    let ranked = row.try_get::<_, i64>(1)? >= seasons::Bounds::from_row(&row)?.min_honor[0];
    let mut hasher = DefaultHasher::new();
    account.hash(&mut hasher);
    let before = daily::mission_days(state);
    let changed =
        daily::roll(state, scene, now, ranked, hasher.finish()).map_err(Error::internal)?;
    if changed {
        player.issued(db, &before, state, now)?;
    }
    Ok(changed)
}

fn summary(battle: &Battle, id: i64, turns: i64, higher: bool, revenge: bool) -> daily::Battle {
    let win = battle.result.as_deref() == Some("win");
    let mut result = daily::Battle {
        id,
        win,
        turns,
        higher,
        ..Default::default()
    };
    if win {
        result.stars = battle.pvp_score().map_or(0, |score| i64::from(score.stars));
    }
    if !revenge && let Some(arena) = &battle.pvp {
        let [_, fuel, iron] = arena.stolen();
        result.fuel = i64::from(fuel);
        result.iron = i64::from(iron);
    }
    for unit in &battle.units {
        // Only deployed profile squads count. Death clears own, and raised
        // zombies have no profile, so neither own nor !enemy is sufficient.
        if unit.profile.is_some() {
            result.squads += 1;
            result.vehicles |= unit.heavy;
            result.losses += i64::from(unit.hp <= 0);
        } else if unit.hp <= 0 && (unit.enemy || unit.kind == "building") {
            // Buildings do not have the enemy flag in the battle engine.
            result.destroyed.push(unit.id);
        }
    }
    result
}

fn raid_activity(
    db: &mut impl GenericClient,
    account: &str,
) -> Result<Option<(bool, i64, Option<i64>)>> {
    // Recorder::append has already stored the final command. Don't count
    // placement, dialogue, energy, surrender and finish buttons as turns.
    let Some(row) = db.query_opt(
        r#"SELECT a.revenge_of IS NOT NULL,
           (SELECT count(*) FROM raid_replay_steps s WHERE s.battle_id=a.battle_id AND
             (s.command='"Skip"'::jsonb OR s.command ?| ARRAY['Move','Attack','AttackFrom','AttackAll']))
           , (r.deployment->>'attacker_level')::bigint
           FROM active_raids a JOIN raid_replays r USING (battle_id)
           WHERE a.attacker=$1 AND a.battle_id IS NOT NULL
           AND NOT EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=$1)"#,
        params![account],
    )? else {
        return Ok(None);
    };
    Ok(Some((row.try_get(0)?, row.try_get(1)?, row.try_get(2)?)))
}

pub(super) fn finish(
    db: &mut impl GenericClient,
    scene: &Scene,
    player: Player<'_>,
    state: &mut GameState,
    mission: &Mission,
    result_id: i64,
    now: i64,
) -> Result<()> {
    let Some((revenge, turns, start_level)) = raid_activity(db, player.id)? else {
        return Ok(());
    };
    if turns == 0 {
        return Ok(());
    }
    let rolled = roll(db, scene, player, state, now)?;
    let Some(session) = &state.mission else {
        return Err(Error::internal("Missing finished raid"));
    };
    // XP can promote the attacker during combat. Older replays lack the starting level.
    let attacker_level = start_level.unwrap_or(state.resources["level"]);
    let higher = mission
        .opponent
        .as_ref()
        .is_some_and(|o| o.level > attacker_level);
    let battle = summary(&session.battle, result_id, turns, higher, revenge);
    if daily::record(state, &battle) {
        player.played(db, state, now)?;
    }
    // Only the player settlement path reaches this point, including counterattacks.
    // The crate is granted with the profile in the same transaction, before Return.
    let paid = raid_crate::settle(state, scene, result_id, now, || {
        getrandom::u32().map_err(|e| e.to_string())
    })
    .map_err(Error::internal)?;
    // Recheck balances after any reward paid since terminal command validation.
    if rolled
        || paid
        || mission
            .opponent
            .as_ref()
            .is_some_and(|o| o.recovery.is_some())
    {
        state.validate(scene).map_err(Error::internal)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::Path, sync::OnceLock};
    use warzone_shared::{mission::Command, pvp::Loot};

    fn scene() -> &'static Scene {
        static SCENE: OnceLock<Scene> = OnceLock::new();
        SCENE.get_or_init(|| {
            Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap()
        })
    }

    #[test]
    fn deployed_squads_destroyed_targets_and_recovery() {
        let config = scene().combat.as_ref().unwrap();
        let mut battle = Battle::new(config, "pvptutorial_1", Vec::new()).unwrap();
        battle.initialize_pvp(config, || Ok(17)).unwrap();
        battle.pvp.as_mut().unwrap().loot = vec![Loot {
            uid: "base".into(),
            contents: [0, 0, 0],
            stolen: [45, 27, 12],
        }];
        let mut fallen = battle.units[0].clone();
        fallen.kind = "unit".into();
        fallen.profile = Some("deployed".into());
        fallen.hp = 0;
        fallen.own = false;
        fallen.enemy = false;
        fallen.heavy = true;
        let mut enemy = fallen.clone();
        enemy.profile = None;
        enemy.enemy = true;
        enemy.id = 2001;
        let mut hq = enemy.clone();
        hq.kind = "building".into();
        hq.enemy = false;
        hq.id = 1000;
        let mut raised = fallen.clone();
        raised.profile = None;
        battle.units = vec![fallen, enemy, hq, raised];
        battle.result = Some("win".into());
        let ordinary = summary(&battle, 31, 7, true, false);
        assert_eq!((ordinary.squads, ordinary.losses), (1, 1));
        assert!(ordinary.vehicles && ordinary.win && ordinary.higher);
        assert_eq!(ordinary.destroyed, vec![2001, 1000]);
        assert_eq!((ordinary.fuel, ordinary.iron), (27, 12));
        let revenge = summary(&battle, 32, 8, true, true);
        assert_eq!((revenge.fuel, revenge.iron), (0, 0));
        assert_eq!(revenge.destroyed, ordinary.destroyed);
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn raid_crate_paid_in_finishing_update() {
        use crate::raid;
        use warzone_shared::{battle::SeedEntity, online::RAID, online_delta::StateDelta};
        let mut db = crate::db::test_database();
        db.batch_execute(r#"
            INSERT INTO accounts(id,identity,base_code) VALUES('player','player','p'),('bot','bot','b');
            INSERT INTO pvp_bots(account_id,level,slot,generator_version,generation_seed,style,resource_caps,production_per_hour,updated_ms)
            VALUES('bot',14,0,1,'seed','test','[]','[]',0);
            INSERT INTO league_season VALUES(1,2000000000);
            INSERT INTO active_raids(attacker,defender,mission) VALUES('player','bot','{}');
            INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed) VALUES('bot',1,'{}',14,0,'crate');"#).unwrap();
        crate::seasons::pin_schedule(&mut db, 2_000_000_000, 5).unwrap();
        let mut ctx = scene().clone();
        let mut state = GameState::seed(&ctx, "crate".into()).unwrap();
        crate::bots::fixtures::seed(&mut state, &ctx, "ai-rifles").unwrap();
        let now = super::super::clock() / 1000;
        // A single, in-range HQ lets normal mission commands reach three stars.
        let mut mission = crate::raid::target(&ctx, "bot".into(), &state, 14, now).unwrap();
        mission.entities = vec![SeedEntity {
            uid: "hq".into(),
            id: 1000,
            x: 30.,
            y: 30.,
            d: "se".into(),
            fraction: "enemy".into(),
        }];
        mission.fog = [38, 38, 50, 50];
        mission.map_data.clear();
        mission.obstacles.clear();
        let defender = mission.opponent.as_mut().unwrap();
        // The counterattack rebuilds its landing strip from the saved land.
        // Keep only the plot under the test HQ, with (27, 30) just outside.
        defender.owned_plots = [[5, 5]].into();
        mission.zones = raid::deployment_zones(&defender.owned_plots, mission.fog);
        defender.resources = [0; 3];
        defender.upgraded_guards.clear();
        defender.inactive_buildings.clear();
        defender.unfinished_buildings.clear();
        defender.construction_stages.clear();
        ctx.combat
            .as_mut()
            .unwrap()
            .defs
            .get_mut(&1000)
            .unwrap()
            .health = 1;
        let player = Player::new("player", false);
        for round in 1u8..=4 {
            let mut tx = db.transaction().unwrap();
            // The third win is a counterattack with no loot or glory. Consume
            // the actual revenge attempt and pay the refund before the crate.
            let (arena, revenge_of) = if round == 3 {
                let mut snapshot = mission.clone();
                snapshot.opponent.as_mut().unwrap().honor = [0; 4];
                let prior: i64 = tx.query_one(
                    "INSERT INTO raid_results(attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron,counter_snapshot,revenge_until_ms)
                     VALUES('bot','player','Bot',$1,false,0,45,0,0,$2,$3) RETURNING id",
                    params![now * 1000, serde_json::to_string(&snapshot).unwrap(), now * 1000 + warzone_shared::tuning::REVENGE_WINDOW_MS]
                ).unwrap().get(0);
                let (_, response) =
                    raid::revenge(&mut tx, "player", &state, prior, now * 1000).unwrap();
                (response, Some(prior))
            } else {
                (mission.clone(), None)
            };
            tx.execute(
                "UPDATE active_raids SET revenge_of=$1,mission=$2 WHERE attacker='player'",
                params![revenge_of, serde_json::to_string(&arena).unwrap()],
            )
            .unwrap();
            raid::prepare_rules(&mut ctx, Some(&arena)).unwrap();
            let turn = |s: &GameState, command| {
                s.mission_apply_with_entropy(&ctx, &command, now, || Ok(0))
                    .unwrap()
                    .0
            };
            state = if revenge_of.is_some() {
                state.open_raid_revenge(&ctx, now, || Ok(0)).unwrap().0
            } else {
                turn(&state, Command::Open(RAID.into()))
            };
            state = turn(&state, Command::Place([27, 30], 2001));
            let before = turn(&state, Command::Start);
            raid::use_revenge(&mut tx, "player", now * 1000).unwrap();
            let uid = before
                .mission
                .as_ref()
                .unwrap()
                .battle
                .units
                .iter()
                .find(|u| u.own)
                .unwrap()
                .uid
                .clone();
            state = turn(&before, Command::Attack(uid, "hq".into()));
            let coins = state.resources["playMoney"];
            tx.batch_execute(r#"
            WITH replay AS (
            INSERT INTO raid_replays(attacker,defender,started_ms,format_version,rules_version,scene_seed,mission,deployment)
            VALUES('player','bot',1,1,'test','test','{}','{}') RETURNING battle_id)
            UPDATE active_raids SET battle_id=replay.battle_id FROM replay WHERE attacker='player';
            INSERT INTO raid_replay_steps(battle_id,revision,committed_ms,rules_version,command,events)
            SELECT battle_id,1,1,'test','{"Attack":["attacker","hq"]}','[]' FROM active_raids WHERE attacker='player';"#).unwrap();
            let id = if let Some(refund) = arena.opponent.as_ref().unwrap().recovery {
                assert_eq!(refund, [45, 0, 0]);
                let (result, paid) =
                    raid::settle_recovery(&mut tx, "player", "bot", &mut state, refund, now * 1000)
                        .unwrap();
                assert_eq!(paid, Some(refund));
                assert_eq!(state.resources["playMoney"], coins + 45);
                result
            } else {
                tx.query_one("INSERT INTO raid_results(attacker,defender,attacker_name,finished,won,honor,coins,fuel,iron)
                     VALUES('player','bot','Player',$1,false,0,0,0,0) RETURNING id",params![now*1000]).unwrap().get(0)
            };
            raid::replay::finish(&mut tx, "player", id, 0).unwrap();
            let settled = state.resources["playMoney"];
            finish(&mut tx, &ctx, player, &mut state, &arena, id, now).unwrap();
            let delta = StateDelta::between(&before, &state).unwrap();
            let client = delta.apply(&before).unwrap();
            client.validate(&ctx).unwrap();
            assert_eq!(raid_crate::result_progress(&client), Some(round.min(3)));
            let prize = raid_crate::reward(&client);
            assert_eq!(prize.is_some(), round == 3);
            assert_eq!(
                client.resources["playMoney"],
                settled + prize.map_or(0, |p| p.coins)
            );
            finish(&mut tx, &ctx, player, &mut state, &arena, id, now).unwrap();
            assert_eq!(state.resources, client.resources);
            assert_eq!(state.inventory, client.inventory);
            assert_eq!(raid_crate::reward(&state), prize);
            tx.commit().unwrap();
            state = turn(&state, Command::Return);
            assert_eq!(raid_crate::result_progress(&state), None);
            assert_eq!(raid_crate::reward(&state), None);
        }
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn mission_metrics_follow_the_queue_and_only_explicit_dialog_visits() {
        let mut db = crate::db::test_database();
        db.batch_execute("INSERT INTO accounts(id,identity,base_code) VALUES('player','player','p'),('test','test','t');
            INSERT INTO league_season VALUES(1,2000000000);").unwrap();
        crate::seasons::pin_schedule(&mut db, 2_000_000_000, 5).unwrap();
        let mut state = GameState::seed(scene(), "daily".into()).unwrap();
        state.resources.insert("level".into(), 5);
        let now = 1_780_000_000;
        let day = daily::day(now);
        let player = Player::new("player", false);
        let test = Player::new("test", true);
        assert!(roll(&mut db, scene(), test, &mut state.clone(), now).unwrap());
        assert!(roll(&mut db, scene(), player, &mut state, now).unwrap());
        assert!(roll(&mut db, scene(), player, &mut state, now + 86400).unwrap());
        let row=db.query_one("SELECT count(*), count(active_on),count(*) FILTER(WHERE queued) FROM daily_mission_activity",&[]).unwrap();
        let n = |r: &postgres::Row, i: usize| r.get::<_, i64>(i);
        assert_eq!((n(&row, 0), n(&row, 1), n(&row, 2)), (2, 1, 1));
        let complete = |db: &mut postgres::Client, state: &mut GameState, start: i64| {
            for id in start..start + 3 {
                if daily::record(
                    state,
                    &daily::Battle {
                        id,
                        win: true,
                        stars: 3,
                        turns: 2,
                        squads: 1,
                        higher: true,
                        fuel: 1000,
                        iron: 500,
                        ..Default::default()
                    },
                ) {
                    player.played(db, state, now + 86400).unwrap();
                }
            }
            let task = daily::current(state).unwrap();
            assert!(task.ready() && task.unread);
        };
        complete(&mut db, &mut state, 1);
        let (opened, _) = daily::read(&state, day).unwrap();
        let open = super::super::Operation::ReadDaily(day);
        let mut tx = db.transaction().unwrap();
        player
            .request(&mut tx, &open, &opened, now + 86400)
            .unwrap();
        tx.rollback().unwrap();
        let row=db.query_one("SELECT count(played_on),count(completed_on),count(opened_on) FROM daily_mission_activity",&[]).unwrap();
        assert_eq!((n(&row, 0), n(&row, 1), n(&row, 2)), (1, 1, 0));
        player
            .request(&mut db, &open, &opened, now + 86400)
            .unwrap();
        let (mut paid, _) = daily::claim(&opened, scene(), day, now + 86400).unwrap();
        let claim = super::super::Operation::ClaimDaily(day);
        player.request(&mut db, &claim, &paid, now + 86400).unwrap();
        player
            .request(&mut db, &claim, &paid, now + 2 * 86400)
            .unwrap();
        complete(&mut db, &mut paid, 4);
        assert!(roll(&mut db, scene(), player, &mut paid, now + 2 * 86400).unwrap());
        let row=db.query_one(
            "SELECT count(*), count(*) FILTER(WHERE queued AND active_on=issued_on),
                count(*) FILTER(WHERE NOT auto_claimed AND claimed_on=opened_on),
                count(*) FILTER(WHERE auto_claimed AND opened_on IS NULL AND claimed_on=completed_on+1)
             FROM daily_mission_activity",&[]).unwrap();
        assert_eq!(
            (n(&row, 0), n(&row, 1), n(&row, 2), n(&row, 3)),
            (3, 1, 1, 1)
        );
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn only_players_roll_and_only_combat_turns_count() {
        let mut db = crate::db::test_database();
        db.batch_execute("INSERT INTO accounts(id,identity,base_code) VALUES('player','player','player'),('bot','bot','bot');
            INSERT INTO pvp_bots(account_id,level,slot,generator_version,generation_seed,style,resource_caps,production_per_hour,updated_ms)
            VALUES('bot',5,0,1,'seed','test','[]','[]',0);
            INSERT INTO league_season VALUES(1,2000000000);
            INSERT INTO league_week_scores VALUES(2000000000,'player',2000);
            INSERT INTO active_raids(attacker,defender,mission) VALUES('player','bot','{}')").unwrap();
        crate::seasons::pin_schedule(&mut db, 2_000_000_000, 5).unwrap();
        let mut state = GameState::seed(scene(), "daily".into()).unwrap();
        super::super::seed_raid_fixture(&mut state, scene(), "alpha").unwrap();
        let now = 1_900_000_000;
        assert!(!roll(&mut db, scene(), Player::new("bot", false), &mut state, now).unwrap());
        assert!(
            roll(
                &mut db,
                scene(),
                Player::new("player", false),
                &mut state,
                now
            )
            .unwrap()
        );
        assert!(
            !roll(
                &mut db,
                scene(),
                Player::new("player", false),
                &mut state,
                now
            )
            .unwrap()
        );
        assert_eq!(daily::current(&state).unwrap().day, daily::day(now));
        assert_eq!(raid_activity(&mut db, "player").unwrap(), None);
        db.batch_execute("WITH replay AS (
            INSERT INTO raid_replays(attacker,defender,started_ms,format_version,rules_version,scene_seed,mission,deployment)
            VALUES('player','bot',1,1,'test','test','{}','{}') RETURNING battle_id)
            UPDATE active_raids SET battle_id=replay.battle_id FROM replay WHERE attacker='player'").unwrap();
        for (i, cmd) in [
            Command::Start,
            Command::PvpDialogue,
            Command::RefillEnergy,
            Command::Attack("x".into(), "y".into()),
            Command::AttackAll("y".into()),
            Command::Move("x".into(), [1, 2]),
            Command::AttackFrom("x".into(), "y".into(), [1, 2]),
            Command::Skip,
            Command::FinishPvp,
        ]
        .iter()
        .enumerate()
        {
            db.execute("INSERT INTO raid_replay_steps(battle_id,revision,committed_ms,rules_version,command,events)
            SELECT battle_id,$1,0,'test',$2::text::jsonb,'[]' FROM active_raids WHERE attacker='player'",
            params![i as i64,serde_json::to_string(cmd).unwrap()]).unwrap();
        }
        assert_eq!(
            raid_activity(&mut db, "player").unwrap(),
            Some((false, 5, None))
        );
        db.batch_execute(
            r#"UPDATE raid_replays SET deployment='{"attacker_level":10}' WHERE attacker='player'"#,
        )
        .unwrap();
        assert_eq!(
            raid_activity(&mut db, "player").unwrap(),
            Some((false, 5, Some(10)))
        );
    }
}
