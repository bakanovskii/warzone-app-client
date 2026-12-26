//! A signed Mini App launch reserves the gift. The profile transaction pays
//! and stores its notice together, even after a crash or a battle over midnight.
use super::{SeasonReward, add_notice};
use crate::{Error, Result, params};
use postgres::Transaction;
use warzone_app_client::{Scene, production::State};

pub(crate) const START_PARAM: &str = "newyear2027";
const ENDS: i64 = 1_800_046_800; // 2027-01-16 00:00:00 Europe/Moscow (exclusive)
const BANKNOTES: i64 = 100;

pub(crate) fn reserve(tx: &mut Transaction<'_>, account: &str, now: i64) -> Result<&'static str> {
    if now >= ENDS {
        return Ok("expired");
    }
    // Only the account selected by Telegram authentication can be enrolled.
    // A missing or low-level profile must reopen the link after reaching level 10.
    if tx.execute(
        "INSERT INTO new_year_2027_gifts(account_id,requested_at)
         SELECT account_id,$2 FROM game_profiles WHERE account_id=$1 AND base_level>=10
         ON CONFLICT (account_id) DO NOTHING",
        params![account, now],
    )? == 1
    {
        return Ok("queued");
    }
    let prior = tx.query_opt(
        "SELECT paid_at IS NOT NULL FROM new_year_2027_gifts WHERE account_id=$1",
        params![account],
    )?;
    Ok(match prior {
        None => "level",
        Some(row) if row.try_get::<_, bool>(0)? => "received",
        Some(_) => "queued",
    })
}

pub(crate) fn deliver(
    tx: &mut Transaction<'_>,
    scene: &Scene,
    account: &str,
    state: &mut State,
    now: i64,
) -> Result<bool> {
    if state.mission.is_some() || state.resources["realMoney"] >= i64::from(i32::MAX) - BANKNOTES {
        return Ok(false);
    }
    // Every profile writer holds the account lock. The conditional UPDATE
    // also serializes concurrent claims independently of that advisory lock.
    if tx.execute(
        "UPDATE new_year_2027_gifts SET paid_at=$2 WHERE account_id=$1 AND paid_at IS NULL",
        params![account, now],
    )? == 0
    {
        return Ok(false);
    }
    let prize = SeasonReward {
        banknotes: BANKNOTES,
        ..Default::default()
    };
    let given = state
        .grant_league_prize(scene, now, prize)
        .map_err(Error::internal)?;
    if given != prize {
        return Err(Error::internal("Incomplete New Year grant"));
    }
    add_notice(tx, account, 0, 0, given, true)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        profile::write_state,
        seasons::{has_pending, pending_notice},
    };
    use std::path::Path;

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn new_year_link_checks_level_and_moscow_deadline_and_pays_once() {
        let mut db = crate::db::test_database();
        db.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES('a','tg:101','a'), ('b','tg:102','b');
             INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed) VALUES('a',1,'{}',9,0,'gift'), ('b',1,'{}',40,0,'gift');"
        ).unwrap();
        let scene =
            Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
        let mut state = State::seed(&scene, "gift".into()).unwrap();
        let now = ENDS - 1;
        let mut tx = db.transaction().unwrap();
        assert_eq!(reserve(&mut tx, "a", now).unwrap(), "level");
        assert_eq!(reserve(&mut tx, "b", ENDS).unwrap(), "expired");
        assert!(!has_pending(&mut tx, "a", false).unwrap());
        assert!(!has_pending(&mut tx, "b", false).unwrap());
        let exp = scene
            .progression
            .as_ref()
            .unwrap()
            .levels
            .iter()
            .find(|l| l.id == 10)
            .unwrap()
            .experience;
        state
            .resources
            .extend([("level".into(), 10), ("exp".into(), exp)]);
        state.sync_preferences();
        write_state(&mut tx, "a", 2, &state).unwrap();
        let before = state.resources["realMoney"];
        let free = state.systems.as_ref().unwrap().integer("realMoneyFree");
        assert!(!deliver(&mut tx, &scene, "a", &mut state, now).unwrap());
        assert_eq!(reserve(&mut tx, "a", now).unwrap(), "queued");
        assert_eq!(reserve(&mut tx, "a", now).unwrap(), "queued");
        assert!(has_pending(&mut tx, "a", false).unwrap());
        tx.commit().unwrap();

        // A failed profile write must roll back both the payment and its notice.
        let mut tx = db.transaction().unwrap();
        assert!(deliver(&mut tx, &scene, "a", &mut state.clone(), now).unwrap());
        tx.rollback().unwrap();
        assert!(has_pending(&mut db, "a", false).unwrap());
        assert!(pending_notice(&mut db, "a").unwrap().is_none());

        // The player can finish a mission after the cutoff without losing an
        // earlier reservation. Use only the persisted profile on the next visit.
        let mut tx = db.transaction().unwrap();
        let mut busy = state.clone();
        busy.mission = Some(warzone_app_client::mission::Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: scene.camera,
            id: "busy".into(),
            opened: 1,
            reward_eligible: false,
            battle: warzone_app_client::battle::Battle::new(
                scene.combat.as_ref().unwrap(),
                "mission_1",
                vec![],
            )
            .unwrap(),
        });
        assert!(!deliver(&mut tx, &scene, "a", &mut busy, ENDS).unwrap());
        assert!(deliver(&mut tx, &scene, "a", &mut state, ENDS).unwrap());
        state.validate(&scene).unwrap();
        write_state(&mut tx, "a", 3, &state).unwrap();
        tx.commit().unwrap();
        let saved: String = db
            .query_one("SELECT state FROM game_profiles WHERE account_id='a'", &[])
            .unwrap()
            .get(0);
        let mut restored: State = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.resources["realMoney"], before + BANKNOTES);
        assert_eq!(
            restored.systems.as_ref().unwrap().integer("realMoneyFree"),
            free + BANKNOTES
        );
        let notice = pending_notice(&mut db, "a").unwrap().unwrap();
        assert!(notice.new_year);
        assert_eq!(notice.reward.banknotes, 100);
        assert!(!has_pending(&mut db, "a", false).unwrap());
        db.execute("DELETE FROM league_notices WHERE id=$1", params![notice.id])
            .unwrap();
        let mut tx = db.transaction().unwrap();
        assert_eq!(reserve(&mut tx, "a", now).unwrap(), "received");
        assert!(!deliver(&mut tx, &scene, "a", &mut restored, ENDS + 10).unwrap());
        assert!(pending_notice(&mut tx, "a").unwrap().is_none());
        assert_eq!(restored.resources["realMoney"], before + BANKNOTES);
    }
}
