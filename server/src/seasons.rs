pub(crate) mod events;
pub(crate) mod new_year;

use crate::{Error, Result, raid};
use crate::{db::QueryRows, params};
use postgres::GenericClient;
use warzone_shared::{
    Scene,
    online::{
        ACTIVE_REWARD_VERSION, LeagueNotice, SEASON_SECONDS, SeasonReward, SeasonSchedule,
        TOP_PRIZE_RANK, league_limits, reward_schedule,
    },
    production::State,
    tuning::LEAGUE_DUPLICATE_SKALOV_CASH,
};

/// Settle expired weeks under their pinned rules before updating energy cans for the
/// open week. Keep the original payouts, rotation, points and deadline.
pub fn initialize(db: &mut impl GenericClient, seed: &str, now: i64) -> Result<i64> {
    let ends = current(db, seed, now)?;
    let (version, mut schedule, _) = pinned_schedule(db, ends)?;
    if (1..ACTIVE_REWARD_VERSION).contains(&version) {
        // Preserve the original migration to the top-50 rules for open
        // pre-v8 weeks, independently of settings for newly created weeks.
        let bounds = Bounds::configured(4)?;
        let upgraded = rotation_version(version, 0);
        let with_cans =
            reward_schedule(upgraded).ok_or_else(|| Error::internal("Unknown reward schedule"))?;
        for (prize, new) in schedule
            .iter_mut()
            .flatten()
            .zip(with_cans.iter().flatten())
        {
            prize.small_cans = new.small_cans;
            prize.full_cans = new.full_cans;
        }
        db.execute(
            "UPDATE league_week_rules SET version=$1,schedule=$2,min_honor=$5,top_rank=$6 WHERE season_end=$3 AND version=$4",
            params![upgraded, serde_json::to_string(&schedule)?, ends, version, &bounds.min_honor[..], bounds.top_rank],
        )?;
    }
    Ok(ends)
}

fn rotation_version(previous: i64, weeks: i64) -> i64 {
    let skalov = matches!(previous, 2 | 4 | 6 | 8) ^ (weeks % 2 == 1);
    if skalov { 8 } else { 9 }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Bounds {
    pub min_honor: [i64; 3],
    pub top_rank: i64,
}

impl Bounds {
    pub(crate) fn configured(version: i64) -> Result<Self> {
        Ok(Self {
            min_honor: limits(version)?.map(|(_, minimum)| minimum),
            top_rank: match version {
                1..=3 => 10,
                4..=7 => 50,
                _ => TOP_PRIZE_RANK as i64,
            },
        })
    }

    pub(crate) fn from_row(row: &postgres::Row) -> Result<Self> {
        let version = row.try_get::<_, i64>("version")?;
        // Older binaries wrote only the schedule. Their v8/v9 boundaries
        // were identical to v4; never substitute today's YAML for those.
        let prior = Self::configured(if matches!(version, 8 | 9) { 4 } else { version })?;
        let Some(values) = row.try_get::<_, Option<Vec<i64>>>("min_honor")? else {
            return Ok(prior);
        };
        let min_honor: [i64; 3] = values
            .try_into()
            .map_err(|_| Error::internal("Invalid league boundaries"))?;
        let top_rank: i64 = row.try_get("top_rank")?;
        if min_honor[0] <= 0 || !min_honor.windows(2).all(|p| p[0] < p[1]) || top_rank <= 0 {
            return Err(Error::internal("Invalid pinned league thresholds"));
        }
        Ok(Self {
            min_honor,
            top_rank,
        })
    }
}

pub(crate) fn bounds(db: &mut impl GenericClient, ends: i64) -> Result<Bounds> {
    Bounds::from_row(&db.query_one(
        "SELECT version,min_honor,top_rank FROM league_week_rules WHERE season_end=$1",
        params![ends],
    )?)
}

fn pinned_schedule(
    db: &mut impl GenericClient,
    ends: i64,
) -> Result<(i64, SeasonSchedule, Bounds)> {
    let row = db.query_one(
        "SELECT version,schedule,min_honor,top_rank FROM league_week_rules WHERE season_end=$1",
        params![ends],
    )?;
    Ok((
        row.try_get(0)?,
        serde_json::from_str(row.try_get(1)?)?,
        Bounds::from_row(&row)?,
    ))
}

pub(crate) fn pin_schedule(
    db: &mut impl GenericClient,
    season_end: i64,
    version: i64,
) -> Result<()> {
    let schedule =
        reward_schedule(version).ok_or_else(|| Error::internal("Unknown reward schedule"))?;
    let bounds = Bounds::configured(version)?;
    db.execute(
        "INSERT INTO league_week_rules(season_end,version,schedule,min_honor,top_rank,duplicate_skalov_cash)
         VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",
        params![
            season_end,
            version,
            serde_json::to_string(schedule)?,
            &bounds.min_honor[..],
            bounds.top_rank,
            LEAGUE_DUPLICATE_SKALOV_CASH
        ],
    )?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn version(db: &mut impl GenericClient, season_end: i64) -> Result<i64> {
    Ok(db.query_row(
        "SELECT version FROM league_week_rules WHERE season_end=$1",
        params![season_end],
        |r| r.try_get(0),
    )?)
}

pub(crate) fn limits(version: i64) -> Result<&'static [(&'static str, i64); 3]> {
    league_limits(version).ok_or_else(|| Error::internal("Unknown league rules"))
}

fn deadline(db: &mut impl GenericClient) -> Result<Option<i64>> {
    Ok(db.query_optional(
        "SELECT ends FROM league_season WHERE singleton=1",
        &[],
        |r| r.try_get(0),
    )?)
}

pub fn active(db: &mut impl GenericClient) -> Result<i64> {
    deadline(db)?.ok_or_else(|| Error::internal("Missing active season"))
}

/// Keep the season stable only while awarding points.
pub fn for_points(db: &mut impl GenericClient, now: i64) -> Result<i64> {
    db.query_one("SELECT pg_advisory_xact_lock_shared(57241803)", &[])?;
    deadline(db)?
        .filter(|end| now < *end)
        .ok_or_else(Error::retry)
}

pub fn spawn(app: crate::App) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let app = app.clone();
            if let Err(error) = crate::blocking(move || {
                let mut db = app.db()?;
                let now = crate::now();
                if active(&mut *db)? <= now {
                    let mut tx = db.transaction()?;
                    current(&mut tx, &app.seed, now)?;
                    tx.commit()?;
                }
                Ok(())
            })
            .await
            {
                eprintln!("League rollover: {}", error.1);
            }
        }
    });
}

/// Initialize or advance the season inside a transaction.
pub fn current(db: &mut impl GenericClient, seed: &str, now: i64) -> Result<i64> {
    if deadline(db)?.is_some_and(|end| now < end) {
        db.query_one("SELECT pg_advisory_xact_lock_shared(57241803)", &[])?;
        return deadline(db)?
            .filter(|end| now < *end)
            .ok_or_else(Error::retry);
    }
    db.query_one("SELECT pg_advisory_xact_lock(57241803)", &[])?;
    let Some(ends) = deadline(db)? else {
        let ends = now + SEASON_SECONDS;
        db.execute(
            "INSERT INTO league_season(singleton,ends) VALUES(1,$1)",
            params![ends],
        )?;
        pin_schedule(db, ends, ACTIVE_REWARD_VERSION)?;
        return Ok(ends);
    };
    if now < ends {
        return Ok(ends);
    }
    let next = ends + ((now - ends) / SEASON_SECONDS + 1) * SEASON_SECONDS;
    db.execute(
        "UPDATE league_season SET ends=$1 WHERE singleton=1",
        params![next],
    )?;
    let (version, schedule, bounds) = pinned_schedule(db, ends)?;
    // Use the ending week's pinned schedule for every row. Write both tables
    // in one statement while holding the season lock.
    let [bronze, silver, gold] = bounds.min_honor;
    let rewards = serde_json::to_string(&schedule)?;
    db.execute(
        &format!(
            "{}, awarded AS (
                INSERT INTO league_award_history(season_end,account_id,league,rank,points,reward)
                SELECT $5,account_id,league,rank,honor,
                       (($6::text::jsonb -> league::int) -> (rank>$7::bigint)::int)::text
                FROM ranks WHERE league>0
                RETURNING account_id,season_end,reward
             ), prizes AS (
                SELECT account_id,season_end,reward::jsonb AS data FROM awarded
             )
             INSERT INTO league_prizes(account_id,season_end,banknotes,zombie,scout,skalov,mercenary,small_cans,full_cans)
             SELECT account_id,season_end,(data->>'banknotes')::bigint,
                    (data->>'zombie')::boolean,(data->>'scout')::boolean,
                    coalesce((data->>'skalov')::boolean,false),
                    coalesce((data->>'mercenary')::boolean,false),
                    coalesce((data->>'small_cans')::bigint,0),
                    coalesce((data->>'full_cans')::bigint,0)
             FROM prizes
             WHERE (data->>'banknotes')::bigint <> 0
                OR (data->>'zombie')::boolean OR (data->>'scout')::boolean
                OR (data->>'skalov')::boolean OR (data->>'mercenary')::boolean
                OR (data->>'small_cans')::bigint>0 OR (data->>'full_cans')::bigint>0",
            raid::ranks()
        ),
        params![seed, bronze,silver,gold, ends, rewards, bounds.top_rank],
    )?;
    // Scores are keyed by season, so the new week starts at zero while the old
    // standings and awards remain available for an audit or future rotation.
    let elapsed_weeks = (next - ends) / SEASON_SECONDS;
    pin_schedule(db, next, rotation_version(version, elapsed_weeks))?;
    Ok(next)
}

/// Preview the new rules on a test server while preserving the deadline and points.
pub fn activate_test_rules(tx: &mut impl GenericClient, seed: &str, now: i64) -> Result<i64> {
    tx.query_one("SELECT pg_advisory_xact_lock(57241803)", &[])?;
    let ends = current(tx, seed, now)?;
    let schedule = reward_schedule(ACTIVE_REWARD_VERSION)
        .ok_or_else(|| Error::internal("Unknown reward schedule"))?;
    let bounds = Bounds::configured(ACTIVE_REWARD_VERSION)?;
    tx.execute(
        "UPDATE league_week_rules SET version=$1,schedule=$2,min_honor=$4,top_rank=$5,duplicate_skalov_cash=$6 WHERE season_end=$3",
        params![
            ACTIVE_REWARD_VERSION,
            serde_json::to_string(schedule)?,
            ends,
            &bounds.min_honor[..],
            bounds.top_rank,
            LEAGUE_DUPLICATE_SKALOV_CASH
        ],
    )?;
    Ok(ends)
}

/// Move the active season's deadline and the records keyed by that deadline.
pub fn reset_timer(tx: &mut impl GenericClient, seed: &str, now: i64) -> Result<i64> {
    tx.query_one("SELECT pg_advisory_xact_lock(57241803)", &[])?;
    let previous = current(tx, seed, now)?;
    let ends = now + SEASON_SECONDS;
    if previous != ends {
        tx.execute(
            "UPDATE league_week_rules SET season_end=$1 WHERE season_end=$2",
            params![ends, previous],
        )?;
        tx.execute(
            "UPDATE league_week_scores SET season_end=$1 WHERE season_end=$2",
            params![ends, previous],
        )?;
        tx.execute(
            "UPDATE league_season SET ends=$1 WHERE singleton=1",
            params![ends],
        )?;
    }
    Ok(ends)
}

#[cfg(test)]
pub fn points(db: &mut impl GenericClient, account: &str, season_end: i64) -> Result<i64> {
    Ok(db.query_row(
        "SELECT coalesce((SELECT points FROM league_week_scores WHERE season_end=$1 AND account_id=$2),0)",
        params![season_end, account], |r| r.try_get(0),
    )?)
}

pub fn score(
    db: &mut impl GenericClient,
    account: &str,
    season_end: i64,
    delta: i64,
) -> Result<i64> {
    Ok(db.query_optional(
        "INSERT INTO league_week_scores(season_end,account_id,points)
         SELECT $1,$2,greatest($3::bigint,0) WHERE NOT EXISTS(SELECT 1 FROM pvp_bots WHERE account_id=$2)
         ON CONFLICT(season_end,account_id) DO UPDATE SET points=greatest(0,league_week_scores.points+$3)
         RETURNING points",
        params![season_end, account, delta],
        |r| r.try_get(0),
    )?.unwrap_or(0))
}

pub fn deliver(
    db: &mut impl GenericClient,
    scene: &Scene,
    account: &str,
    state: &mut State,
    now: i64,
) -> Result<bool> {
    if state.mission.is_some() {
        return Ok(false);
    }
    // The earliest unclaimed prizes predate league_week_rules entirely.
    let pending = db.query_rows(
        "SELECT p.season_end,p.banknotes,p.zombie,p.scout,p.skalov,p.mercenary,
                p.small_cans,p.full_cans,coalesce(a.league,0),coalesce(a.rank,0),
                coalesce(w.duplicate_skalov_cash,25)
         FROM league_prizes p LEFT JOIN league_award_history a USING (account_id,season_end)
         LEFT JOIN league_week_rules w ON w.season_end=p.season_end
         WHERE p.account_id=$1 AND (p.banknotes>0 OR p.zombie OR p.scout OR p.skalov OR p.mercenary
                                    OR p.small_cans>0 OR p.full_cans>0)
         ORDER BY p.season_end FOR UPDATE OF p",
        params![account],
        |r| {
            Ok((
                r.try_get::<_, i64>(0)?,
                SeasonReward {
                    banknotes: r.try_get(1)?,
                    zombie: r.try_get(2)?,
                    scout: r.try_get(3)?,
                    skalov: r.try_get(4)?,
                    mercenary: r.try_get(5)?,
                    small_cans: r.try_get(6)?,
                    full_cans: r.try_get(7)?,
                },
                r.try_get::<_, i64>(8)? as usize,
                r.try_get::<_, i64>(9)? as usize,
                r.try_get::<_, i64>(10)?,
            ))
        },
    )?;
    let mut changed = false;
    for (season, scheduled, league, rank, duplicate_cash) in pending {
        let prize = state.resolve_league_prize_with_cash(scheduled, duplicate_cash);
        let given = state
            .grant_league_prize(scene, now, prize)
            .map_err(Error::internal)?;
        if given == SeasonReward::default() && prize == scheduled {
            continue;
        }
        db.execute(
            "UPDATE league_prizes SET banknotes=$1,zombie=$2,scout=$3,skalov=$4,mercenary=$5,
                                     small_cans=$6,full_cans=$7
             WHERE account_id=$8 AND season_end=$9",
            params![
                prize.banknotes - given.banknotes,
                prize.zombie && !given.zombie,
                prize.scout && !given.scout,
                prize.skalov && !given.skalov,
                prize.mercenary && !given.mercenary,
                prize.small_cans - given.small_cans,
                prize.full_cans - given.full_cans,
                account,
                season
            ],
        )?;
        if given != SeasonReward::default() {
            add_notice(db, account, league, rank, given, false)?;
            changed = true;
        }
    }
    Ok(changed)
}

pub(crate) fn has_pending(db: &mut impl GenericClient, account: &str, test: bool) -> Result<bool> {
    let pending: bool = db
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM league_prizes WHERE account_id=$1
                      AND (banknotes>0 OR zombie OR scout OR skalov OR mercenary
                           OR small_cans>0 OR full_cans>0))
             OR EXISTS(SELECT 1 FROM new_year_2027_gifts WHERE account_id=$1 AND paid_at IS NULL)",
            params![account],
        )?
        .try_get(0)?;
    if pending || !test {
        return Ok(pending);
    }
    Ok(db
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM local_test_grants WHERE account_id=$1)",
            params![account],
        )?
        .try_get(0)?)
}

/// The caller holds the account lock. The gift stays outstanding across the
/// transition from a queued grant to a paid, unacknowledged notice.
pub(crate) fn queue_test_gift(db: &mut impl GenericClient, account: &str) -> Result<bool> {
    Ok(db.execute(
        r#"INSERT INTO local_test_grants(account_id,league,rank,banknotes,new_year)
           SELECT $1,0,0,$2,true
           WHERE NOT EXISTS (SELECT 1 FROM local_test_grants WHERE account_id=$1 AND new_year)
             AND NOT EXISTS (SELECT 1 FROM league_notices WHERE account_id=$1
                             AND reward::jsonb @> '{"new_year":true}')"#,
        params![account, events::NEW_YEAR_2027.banknotes],
    )? == 1)
}

pub fn deliver_test(
    db: &mut impl GenericClient,
    scene: &Scene,
    account: &str,
    state: &mut State,
    now: i64,
) -> Result<bool> {
    if state.mission.is_some() {
        return Ok(false);
    }
    let pending = db.query_rows(
        "SELECT id,league,rank,banknotes,unit_id,land_plots,new_year FROM local_test_grants WHERE account_id=$1 ORDER BY id",
        params![account],
        |r| {
            Ok((
                r.try_get::<_, i64>(0)?,
                r.try_get::<_, i64>(1)? as usize,
                r.try_get::<_, i64>(2)? as usize,
                r.try_get::<_, i64>(3)?,
                r.try_get::<_, i64>(4)?,
                r.try_get::<_, i64>(5)?,
                r.try_get::<_, bool>(6)?,
            ))
        },
    )?;
    let mut changed = false;
    for (id, league, rank, banknotes, unit_id, land_plots, new_year) in pending {
        if land_plots != 0 {
            let plots = u32::try_from(land_plots).map_err(Error::internal)?;
            let grant = warzone_shared::expansions::LandCompensation { plots };
            if state
                .grant_land_compensation(scene, now, grant)
                .map_err(Error::internal)?
            {
                db.execute(
                    "INSERT INTO league_notices(account_id,league,rank,reward,land_plots)
                     VALUES($1,0,0,$2,$3)",
                    params![
                        account,
                        serde_json::to_string(&SeasonReward::default())?,
                        land_plots
                    ],
                )?;
                db.execute("DELETE FROM local_test_grants WHERE id=$1", params![id])?;
                changed = true;
            }
            continue;
        }
        // A single queue entry reserves both zombie types. Leave it pending
        // when there isn't space to deliver the entire pair.
        if unit_id == i64::from(warzone_shared::online::ZOMBIE) {
            if let Some(next) = state
                .grant_test_zombie_pair(scene, now, || {
                    getrandom::u32().map_err(|error| error.to_string())
                })
                .map_err(Error::internal)?
            {
                *state = next;
                changed = true;
                db.execute("DELETE FROM local_test_grants WHERE id=$1", params![id])?;
            }
            continue;
        }
        if unit_id == i64::from(warzone_shared::online::SKALOV) {
            use warzone_shared::zombies::SkalovGrant;
            match state
                .prepare_test_skalov(scene, now, || {
                    getrandom::u32().map_err(|error| error.to_string())
                })
                .map_err(Error::internal)?
            {
                SkalovGrant::Granted(next) => {
                    *state = *next;
                    changed = true;
                }
                SkalovGrant::AlreadyGranted => {}
                SkalovGrant::NoRoom => continue,
            }
            db.execute("DELETE FROM local_test_grants WHERE id=$1", params![id])?;
            continue;
        }
        if unit_id != 0 {
            return Err(Error::internal("Unknown local test unit"));
        }
        let prize = if league == 0 {
            SeasonReward {
                banknotes,
                ..Default::default()
            }
        } else {
            let ends = active(db)?;
            let (_, schedule, bounds) = pinned_schedule(db, ends)?;
            let prize = schedule
                .get(league)
                .ok_or_else(|| Error::internal("Unknown test league"))?
                [usize::from(rank > bounds.top_rank as usize)];
            state.resolve_league_prize(prize)
        };
        let mut next = state.clone();
        let given = next
            .grant_league_prize(scene, now, prize)
            .map_err(Error::internal)?;
        if given != prize {
            // Leave the test grant pending if the balance cap blocked payment.
            continue;
        }
        *state = next;
        db.execute("DELETE FROM local_test_grants WHERE id=$1", params![id])?;
        add_notice(db, account, league, rank, given, new_year)?;
        changed = true;
    }
    Ok(changed)
}

// Keep presentation metadata in the notice JSON only. Season schedules,
// payment receipts and existing league notices keep their old format.
#[derive(serde::Serialize, serde::Deserialize)]
struct NoticeReward {
    #[serde(flatten)]
    reward: SeasonReward,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    new_year: bool,
}

fn add_notice(
    db: &mut impl GenericClient,
    account: &str,
    league: usize,
    rank: usize,
    reward: SeasonReward,
    new_year: bool,
) -> Result<()> {
    db.execute(
        "INSERT INTO league_notices(account_id,league,rank,reward) VALUES($1,$2,$3,$4)",
        params![
            account,
            league as i64,
            rank as i64,
            serde_json::to_string(&NoticeReward { reward, new_year })?
        ],
    )?;
    Ok(())
}

pub fn pending_notice(db: &mut impl GenericClient, account: &str) -> Result<Option<LeagueNotice>> {
    let row = db.query_optional(
        "SELECT id,league,rank,reward,land_plots FROM league_notices WHERE account_id=$1 ORDER BY id LIMIT 1",
        params![account],
        |r| {
            Ok((
                r.try_get(0)?,
                r.try_get::<_, i64>(1)? as usize,
                r.try_get::<_, i64>(2)? as usize,
                r.try_get::<_, String>(3)?,
                r.try_get::<_, i64>(4)?,
            ))
        },
    )?;
    row.map(|(id, league, rank, reward, land_plots)| {
        let NoticeReward { reward, new_year } = serde_json::from_str(&reward)?;
        Ok(LeagueNotice {
            id,
            league,
            rank,
            reward,
            new_year,
            land_compensation: (land_plots > 0).then_some(
                warzone_shared::expansions::LandCompensation {
                    plots: u32::try_from(land_plots).map_err(Error::internal)?,
                },
            ),
        })
    })
    .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn yaml_season_pins_boundaries_and_preserves_pre_yaml_weeks_across_restarts() {
        let mut db = crate::db::test_database();
        let now = 1_800_000_000;
        let seed = "pinned";
        let ends = initialize(&mut db, seed, now).unwrap();
        let (version, mut schedule, initial) = pinned_schedule(&mut db, ends).unwrap();
        assert_eq!(initial, Bounds::configured(version).unwrap());

        // Reinstall the schema with one legacy week (no columns populated)
        // and a current week with a custom cut-off and first-place award.
        db.execute(
            "INSERT INTO league_week_rules(season_end, version, schedule)
             SELECT 1,version,schedule FROM league_week_rules WHERE season_end=$1",
            params![ends],
        )
        .unwrap();
        schedule[3][0].banknotes = 123;
        db.execute(
            "UPDATE league_week_rules SET min_honor=ARRAY[100,200,300]::bigint[],top_rank=1,schedule=$2 WHERE season_end=$1",
            params![ends,serde_json::to_string(&schedule).unwrap()],
        ).unwrap();
        db.batch_execute(&crate::db::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
            .unwrap();
        assert_eq!(bounds(&mut db, 1).unwrap(), Bounds::configured(4).unwrap());
        assert_eq!(initialize(&mut db, seed, now + 1).unwrap(), ends);
        let pinned = Bounds {
            min_honor: [100, 200, 300],
            top_rank: 1,
        };
        assert_eq!(
            pinned_schedule(&mut db, ends).unwrap(),
            (version, schedule, pinned)
        );

        db.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES('a','a','a'),('b','b','b');
             INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
             SELECT id,0,'{}',40,0,'pinned' FROM accounts;",
        )
        .unwrap();
        score(&mut db, "a", ends, 301).unwrap();
        score(&mut db, "b", ends, 300).unwrap();
        let next = current(&mut db, seed, ends).unwrap();
        assert_eq!(bounds(&mut db, next).unwrap(), initial);
        let rewards = db
            .query_rows(
                "SELECT reward FROM league_award_history WHERE season_end=$1 ORDER BY rank",
                params![ends],
                |r| r.try_get::<_, String>(0),
            )
            .unwrap();
        assert_eq!(rewards.len(), 2);
        for (raw, expected) in rewards.iter().zip(schedule[3]) {
            assert_eq!(serde_json::from_str::<SeasonReward>(raw).unwrap(), expected);
        }
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn duplicate_skalov_uses_the_earned_week_for_preview_and_delivery_after_restart() {
        let mut db = crate::db::test_database();
        let scene =
            Scene::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack"))
                .unwrap();
        let now = 1_800_000_000;
        let earned = now - 1;
        pin_schedule(&mut db, earned, 8).unwrap();
        db.batch_execute(
            "ALTER TABLE pg_temp.league_week_rules DROP COLUMN duplicate_skalov_cash;
             INSERT INTO accounts(id,identity,base_code) VALUES('gold','gold','gold');
             INSERT INTO league_prizes(account_id,season_end,banknotes,zombie,scout,skalov)
             VALUES ('gold',1799999999,100,false,false,true);",
        )
        .unwrap();
        let migrate = crate::db::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE");
        db.batch_execute(&migrate).unwrap();
        let cash = |db: &mut postgres::Client, week: i64| {
            db.query_one(
                "SELECT duplicate_skalov_cash FROM league_week_rules WHERE season_end=$1",
                params![week],
            )
            .unwrap()
            .get::<_, i64>(0)
        };
        assert_eq!(cash(&mut db, earned), 25);
        db.execute(
            "UPDATE league_week_rules SET duplicate_skalov_cash=7,top_rank=3 WHERE season_end=$1",
            params![earned],
        )
        .unwrap();
        db.batch_execute(&migrate).unwrap();
        pin_schedule(&mut db, earned, 8).unwrap();
        pin_schedule(&mut db, now, 9).unwrap();
        assert_eq!(cash(&mut db, earned), 7);
        assert_eq!(cash(&mut db, now), LEAGUE_DUPLICATE_SKALOV_CASH);

        let mut state = State::seed(&scene, "duplicate-hero".into()).unwrap();
        state
            .inventory
            .insert(warzone_shared::online::SKALOV.to_string(), 1);
        let scheduled = SeasonReward {
            banknotes: 100,
            skalov: true,
            ..Default::default()
        };
        let preview = raid::with_status(&mut db, "gold", state.clone(), earned).unwrap();
        assert_eq!(preview.resolve_league_prize(scheduled).banknotes, 107);
        let current = raid::with_status(&mut db, "gold", state.clone(), now).unwrap();
        let mut state = warzone_shared::online_delta::StateDelta::between(&state, &current)
            .unwrap()
            .apply(&preview)
            .unwrap();
        assert!(state.systems.as_ref().unwrap().preferences["pvpTopPrizeRank"].is_null());
        assert_eq!(
            state.resolve_league_prize(scheduled).banknotes,
            100 + LEAGUE_DUPLICATE_SKALOV_CASH
        );
        let banknotes = state.resources["realMoney"];
        assert!(deliver(&mut db, &scene, "gold", &mut state, now).unwrap());
        assert!(!deliver(&mut db, &scene, "gold", &mut state, now + 1).unwrap());
        assert_eq!(state.resources["realMoney"], banknotes + 107);
        assert_eq!(state.inventory["2028"], 1);
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn a_second_skalov_prize_delivers_a_mercenary_and_25_extra_banknotes_once() {
        let mut db = crate::db::test_database();
        let scene =
            Scene::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack"))
                .unwrap();
        let now = 1_800_000_000;
        db.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES('gold','gold','gold');
             INSERT INTO league_prizes(account_id,season_end,banknotes,zombie,scout,skalov)
             VALUES ('gold',1799999998,100,true,false,true), ('gold',1799999999,100,true,false,true);",
        ).unwrap();
        let mut state = State::seed(&scene, "duplicate-hero".into()).unwrap();
        let banknotes = state.resources["realMoney"];
        assert!(deliver(&mut db, &scene, "gold", &mut state, now).unwrap());
        assert_eq!(state.resources["realMoney"], banknotes + 100 + 125);
        assert_eq!(state.building_count(warzone_shared::online::SKALOV), 0);
        assert_eq!(state.inventory["2100"], 1);
        assert_eq!(state.inventory["2028"], 1);
        assert_eq!(state.inventory["2112"], 2);
        state.validate(&scene).unwrap();
        let notices = db
            .query_rows(
                "SELECT reward FROM league_notices WHERE account_id='gold' ORDER BY id",
                &[],
                |row| row.try_get::<_, String>(0),
            )
            .unwrap();
        let replacement: SeasonReward = serde_json::from_str(&notices[1]).unwrap();
        assert_eq!(
            replacement,
            SeasonReward {
                banknotes: 125,
                zombie: true,
                mercenary: true,
                ..Default::default()
            }
        );
        assert!(!has_pending(&mut db, "gold", false).unwrap());
        assert!(!deliver(&mut db, &scene, "gold", &mut state, now + 1).unwrap());
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn test_gift_can_only_repeat_after_acknowledgement() {
        let mut db = crate::db::test_database();
        db.batch_execute(&crate::db::TEST_GRANTS.replace("CREATE TABLE", "CREATE TEMP TABLE"))
            .unwrap();
        db.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES('gift','tg:900000006','gift');
             INSERT INTO local_test_grants(account_id,league,rank,banknotes) VALUES('gift',0,0,100);",
        ).unwrap();
        let scene =
            Scene::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "gift".into()).unwrap();
        let now = 1_800_000_000;
        let before = state.resources["realMoney"];
        assert!(queue_test_gift(&mut db, "gift").unwrap());
        assert!(!queue_test_gift(&mut db, "gift").unwrap());
        assert!(deliver_test(&mut db, &scene, "gift", &mut state, now).unwrap());
        // A cash grant with the same amount keeps the usual notification.
        let regular = pending_notice(&mut db, "gift").unwrap().unwrap();
        assert!(!regular.new_year);
        assert!(!queue_test_gift(&mut db, "gift").unwrap());
        db.execute(
            "DELETE FROM league_notices WHERE id=$1",
            params![regular.id],
        )
        .unwrap();
        let gift = pending_notice(&mut db, "gift").unwrap().unwrap();
        assert!(gift.new_year);
        assert_eq!(gift.reward.banknotes, 100);
        assert!(!queue_test_gift(&mut db, "gift").unwrap());
        assert!(!deliver_test(&mut db, &scene, "gift", &mut state, now + 1).unwrap());
        assert_eq!(state.resources["realMoney"], before + 200);
        db.execute("DELETE FROM league_notices WHERE id=$1", params![gift.id])
            .unwrap();
        assert!(queue_test_gift(&mut db, "gift").unwrap());
        assert!(deliver_test(&mut db, &scene, "gift", &mut state, now + 2).unwrap());
        assert_eq!(state.resources["realMoney"], before + 300);
        state.validate(&scene).unwrap();
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn skalov_test_delivery_is_atomic_waits_for_the_battle_and_does_not_repeat() {
        let mut db = crate::db::test_database();
        db.batch_execute(&crate::db::TEST_GRANTS.replace("CREATE TABLE", "CREATE TEMP TABLE"))
            .unwrap();
        db.batch_execute("INSERT INTO accounts(id,identity,base_code) VALUES('hero','tg:900000006','hero');
            INSERT INTO local_test_grants(account_id,league,rank,banknotes,unit_id) VALUES('hero',0,0,0,2100);").unwrap();
        let scene =
            Scene::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack"))
                .unwrap();
        let mut state = State::seed(&scene, "hero-grant".into()).unwrap();
        let battle = warzone_shared::battle::Battle::new(
            scene.combat.as_ref().unwrap(),
            "mission_1",
            vec![],
        )
        .unwrap();
        state.mission = Some(warzone_shared::mission::Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: scene.camera,
            id: "busy".into(),
            opened: 1,
            reward_eligible: false,
            battle,
        });
        assert!(!deliver_test(&mut db, &scene, "hero", &mut state, 2_000_000_000).unwrap());
        assert_eq!(
            db.query_one("SELECT count(*) FROM local_test_grants", &[])
                .unwrap()
                .get::<_, i64>(0),
            1
        );
        state.mission = None;
        let original = state.clone();
        {
            let mut tx = db.transaction().unwrap();
            assert!(deliver_test(&mut tx, &scene, "hero", &mut state, 2_000_000_000).unwrap());
            tx.rollback().unwrap();
        }
        assert_eq!(
            db.query_one("SELECT count(*) FROM local_test_grants", &[])
                .unwrap()
                .get::<_, i64>(0),
            1
        );
        state = original;
        assert!(deliver_test(&mut db, &scene, "hero", &mut state, 2_000_000_000).unwrap());
        state.validate(&scene).unwrap();
        assert_eq!(state.building_count(2100), 1);
        db.batch_execute("INSERT INTO local_test_grants(account_id,league,rank,banknotes,unit_id) VALUES('hero',0,0,0,2100)").unwrap();
        assert!(!deliver_test(&mut db, &scene, "hero", &mut state, 2_000_000_000).unwrap());
        assert_eq!(state.building_count(2100), 1);
        assert!(pending_notice(&mut db, "hero").unwrap().is_none());
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn open_week_keeps_its_points_and_pays_top_fifty_after_upgrade() {
        let mut db = crate::db::test_database();
        let seed = "test-expanded-season";
        let ends = 1_800_000_000;
        db.execute("INSERT INTO league_season VALUES(1,$1)", params![ends])
            .unwrap();
        pin_schedule(&mut db, ends, 3).unwrap();
        db.execute(
            "INSERT INTO accounts(id,identity,base_code)
            SELECT n::text,n::text,n::text FROM generate_series(1,51) n",
            &[],
        )
        .unwrap();
        db.execute(
            "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
            SELECT n::text,0,'{}',5,0,$1 FROM generate_series(1,51) n",
            params![seed],
        )
        .unwrap();
        for n in 1..=51 {
            score(&mut db, &n.to_string(), ends, 11000 - n).unwrap();
        }
        for _ in 0..2 {
            assert_eq!(initialize(&mut db, seed, ends - 1).unwrap(), ends);
            assert_eq!(version(&mut db, ends).unwrap(), 9);
            assert_eq!(points(&mut db, "50", ends).unwrap(), 10950);
        }
        current(&mut db, seed, ends).unwrap();
        let awards = db.query_rows(
            "SELECT rank,reward FROM league_award_history WHERE season_end=$1 AND rank>=50 ORDER BY rank",
            params![ends], |r| Ok((r.try_get::<_,i64>(0)?,r.try_get::<_,String>(1)?)),
        ).unwrap();
        assert_eq!(awards.len(), 2);
        for (rank, raw) in awards {
            let reward: SeasonReward = serde_json::from_str(&raw).unwrap();
            assert_eq!(reward.banknotes, if rank == 50 { 100 } else { 50 });
            assert_eq!(reward.scout, rank == 50);
            assert_eq!(reward.full_cans, 3);
        }
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn energy_cans_survive_rollover_and_deliver_once_at_both_sides_of_the_cutoff() {
        let mut db = crate::db::test_database();
        let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let seed = "season-cans";
        let ends = 1_800_000_000;
        db.execute("INSERT INTO league_season VALUES(1,$1)", params![ends])
            .unwrap();
        pin_schedule(&mut db, ends, 6).unwrap();
        db.batch_execute(
            "INSERT INTO accounts(id,identity,base_code)
             SELECT n::text,n::text,n::text FROM generate_series(1,153) n",
        )
        .unwrap();
        db.execute(
            "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
             SELECT id,0,'{}',5,0,$1 FROM accounts",
            params![seed],
        )
        .unwrap();
        db.execute(
            "INSERT INTO league_week_scores(season_end,account_id,points)
             SELECT $1,id,2100 + 4000*((id::int-1)/51) - ((id::int-1)%51) FROM accounts",
            params![ends],
        )
        .unwrap();
        assert_eq!(initialize(&mut db, seed, ends - 1).unwrap(), ends);
        assert_eq!(version(&mut db, ends).unwrap(), 8);
        assert_eq!(current(&mut db, seed, ends).unwrap(), ends + SEASON_SECONDS);
        assert_eq!(version(&mut db, ends + SEASON_SECONDS).unwrap(), 9);
        // The account may log in after the next reward rotation.
        let now = ends + SEASON_SECONDS;
        current(&mut db, seed, now).unwrap();
        for (league, rank, small, full) in [
            (1, 50, 1, 0),
            (1, 51, 0, 0),
            (2, 50, 0, 1),
            (2, 51, 0, 1),
            (3, 50, 0, 3),
            (3, 51, 0, 3),
        ] {
            let id = ((league - 1) * 51 + rank).to_string();
            let mut player = State::seed(&scene, seed.into()).unwrap();
            let has_prize = small + full > 0;
            assert_eq!(has_pending(&mut db, &id, false).unwrap(), has_prize);
            assert_eq!(
                deliver(&mut db, &scene, &id, &mut player, now).unwrap(),
                has_prize
            );
            assert!(!has_pending(&mut db, &id, false).unwrap());
            assert!(!deliver(&mut db, &scene, &id, &mut player, now + 1).unwrap());
            assert_eq!(player.inventory.get("4008").copied().unwrap_or(0), small);
            assert_eq!(player.inventory.get("4000").copied().unwrap_or(0), full);
            player.validate(&scene).unwrap();
            let notice = pending_notice(&mut db, &id).unwrap();
            assert_eq!(notice.is_some(), has_prize);
            if let Some(notice) = notice {
                assert_eq!((notice.league, notice.rank), (league, rank));
                assert_eq!(
                    (notice.reward.small_cans, notice.reward.full_cans),
                    (small, full)
                );
                assert_eq!(notice.reward.skalov, league == 3 && rank == 50);
            }
        }
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn a_week_pays_ranked_rewards_once_and_keeps_honor() {
        let mut db = crate::db::test_database();
        let pack = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack");
        let scene = Scene::load(&pack).unwrap();
        let seed = "test-season";
        let start = 1_800_000_000;
        let ends = start + SEASON_SECONDS;
        db.execute("INSERT INTO league_season VALUES(1,$1)", params![ends])
            .unwrap();
        pin_schedule(&mut db, ends, 1).unwrap();
        for league in 0..=3 {
            for index in 0..11 {
                let id = format!("{league:01}-{index:02}");
                let honor = [0, 300, 1000, 2000][league] + 10 - index;
                db.execute(
                    "INSERT INTO accounts(id,identity,base_code) VALUES($1,$1,$1)",
                    params![&id],
                )
                .unwrap();
                let state = serde_json::json!({
                    "resources": { "level": 5 },
                    "seed_sha256": seed,
                    "systems": {"preferences": {"honor":6000}},
                });
                db.execute(
                    "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed)
                     VALUES($1,0,$2,5,6000,$3)",
                    params![id, state.to_string(), seed],
                )
                .unwrap();
                assert_eq!(score(&mut db, &id, ends, honor).unwrap(), honor);
            }
        }
        assert_eq!(current(&mut db, seed, ends - 1).unwrap(), ends);
        assert_eq!(version(&mut db, ends).unwrap(), 1);
        assert_eq!(
            initialize(&mut db, seed, ends).unwrap(),
            ends + SEASON_SECONDS
        );
        assert_eq!(
            current(&mut db, seed, ends + 1).unwrap(),
            ends + SEASON_SECONDS
        );
        let expected = [
            ("3-00", Some((100, true, true))),
            ("3-10", Some((50, true, false))),
            ("2-00", Some((50, true, false))),
            ("2-10", Some((25, false, false))),
            ("1-00", Some((25, false, false))),
            ("1-10", None),
            ("0-00", None),
        ];
        for (id, reward) in expected {
            let received = db.query_optional("SELECT banknotes,zombie,scout FROM league_prizes WHERE account_id=$1 AND season_end=$2", params![id,ends], |r| {
                Ok((r.try_get::<_,i64>(0)?, r.try_get::<_,bool>(1)?, r.try_get::<_,bool>(2)?))
            }).unwrap();
            assert_eq!(received, reward);
        }
        let mut player = State::seed(&scene, seed.into()).unwrap();
        player.systems.as_mut().unwrap().set("honor".into(), 2010);
        let banknotes = player.resources["realMoney"];
        assert!(deliver(&mut db, &scene, "3-00", &mut player, ends).unwrap());
        assert!(!deliver(&mut db, &scene, "3-00", &mut player, ends + 1).unwrap());
        assert_eq!(player.resources["realMoney"], banknotes + 100);
        assert_eq!(player.inventory.get("4000").copied().unwrap_or(0), 0);
        assert_eq!(player.systems.as_ref().unwrap().integer("honor"), 2010);
        for id in [
            warzone_shared::online::ZOMBIE,
            warzone_shared::online::SCOUT_ZOMBIE,
        ] {
            assert_eq!(player.building_count(id), 0);
            assert_eq!(player.inventory[&id.to_string()], 1);
        }
        assert_eq!(points(&mut db, "3-00", ends).unwrap(), 2010);
        let next = ends + SEASON_SECONDS;
        assert_eq!(version(&mut db, next).unwrap(), 8);
        assert_eq!(points(&mut db, "3-00", next).unwrap(), 0);
        assert_eq!(score(&mut db, "3-00", next, -32).unwrap(), 0);
        for (account, honor, league) in [
            ("0-00", 1999, 0),
            ("1-00", 2000, 1),
            ("1-10", 5999, 1),
            ("2-00", 6000, 2),
            ("2-10", 9999, 2),
            ("3-00", 10000, 3),
        ] {
            assert_eq!(score(&mut db, account, next, honor).unwrap(), honor);
            let standings = raid::standings(&mut db, account, seed, next).unwrap();
            assert_eq!(standings.iter().find(|row| row.own).unwrap().league, league);
        }
        assert_eq!(current(&mut db, seed, next).unwrap(), next + SEASON_SECONDS);
        assert!(deliver(&mut db, &scene, "3-00", &mut player, next).unwrap());
        assert!(!deliver(&mut db, &scene, "3-00", &mut player, next + 1).unwrap());
        assert_eq!(player.resources["realMoney"], banknotes + 200);
        assert_eq!(player.inventory["2112"], 2);
        assert_eq!(player.inventory["2113"], 1);
        assert_eq!(player.inventory["2100"], 1);
        assert_eq!(player.inventory["4000"], 3);
        player.validate(&scene).unwrap();
        let notices = db
            .query_rows(
                "SELECT reward FROM league_notices WHERE account_id='3-00' ORDER BY id",
                &[],
                |r| r.try_get::<_, String>(0),
            )
            .unwrap()
            .into_iter()
            .map(|raw| serde_json::from_str::<SeasonReward>(&raw).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            notices,
            vec![
                reward_schedule(1).unwrap()[3][0],
                reward_schedule(8).unwrap()[3][0]
            ]
        );
        let active_end = next + SEASON_SECONDS;
        assert_eq!(score(&mut db, "3-00", active_end, 1200).unwrap(), 1200);
        let reset_at = next + 120;
        let mut tx = db.transaction().unwrap();
        let new_end = reset_timer(&mut tx, seed, reset_at).unwrap();
        assert_eq!(new_end, reset_at + SEASON_SECONDS);
        assert_eq!(reset_timer(&mut tx, seed, reset_at).unwrap(), new_end);
        tx.commit().unwrap();
        assert_eq!(current(&mut db, seed, active_end).unwrap(), new_end);
        assert_eq!(points(&mut db, "3-00", active_end).unwrap(), 0);
        assert_eq!(points(&mut db, "3-00", new_end).unwrap(), 1200);
        assert_eq!(version(&mut db, new_end).unwrap(), 9);
        assert_eq!(limits(9).unwrap(), limits(4).unwrap());
        assert!(reward_schedule(9).unwrap()[3][0].scout);
        assert_eq!(player.systems.as_ref().unwrap().integer("honor"), 2010);
        let archived: Vec<(i64, i64, i64)> = db.query_rows(
            "SELECT version,rank,points FROM league_award_history a JOIN league_week_rules r USING(season_end)
             WHERE account_id='3-00' ORDER BY season_end",
            &[], |r| Ok((r.try_get(0)?,r.try_get(1)?,r.try_get(2)?)),
        ).unwrap();
        assert_eq!(archived, vec![(1, 1, 2010), (8, 1, 10000)]);
        let following = current(&mut db, seed, new_end).unwrap();
        assert_eq!(version(&mut db, following).unwrap(), 8);
        player.validate(&scene).unwrap();
    }
}
