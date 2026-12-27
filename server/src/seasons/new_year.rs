//! A signed Mini App launch or an authenticated web request reserves the gift.
//! The profile transaction pays
//! and stores its notice together, even after a crash or a battle over midnight.
use super::{
    SeasonReward, add_notice,
    events::{EVENT_HASH, NEW_YEAR_2027 as GIFT},
};
use crate::{Error, Result, params};
use postgres::Transaction;
use warzone_shared::{Scene, production::State};

#[derive(Debug, PartialEq)]
pub(crate) enum Reservation {
    Expired,
    Level,
    Queued,
    Received(i64),
}

pub(crate) fn reserve(tx: &mut Transaction<'_>, account: &str, now: i64) -> Result<Reservation> {
    if !GIFT.active(now) {
        return Ok(Reservation::Expired);
    }
    // Both entry points resolve the account from authentication evidence.
    // A missing or low-level profile must reopen the link after reaching the minimum level.
    if tx.execute(
        "INSERT INTO new_year_2027_gifts(account_id,requested_at,banknotes,event_hash)
         SELECT account_id,$2,$4,$5 FROM game_profiles WHERE account_id=$1 AND base_level>=$3
         ON CONFLICT (account_id) DO NOTHING",
        params![account, now, GIFT.min_level, GIFT.banknotes, EVENT_HASH],
    )? == 1
    {
        return Ok(Reservation::Queued);
    }
    let prior = tx.query_opt(
        "SELECT paid_at IS NOT NULL,banknotes FROM new_year_2027_gifts WHERE account_id=$1",
        params![account],
    )?;
    Ok(match prior {
        None => Reservation::Level,
        Some(row) if row.try_get::<_, bool>(0)? => Reservation::Received(row.try_get(1)?),
        Some(_) => Reservation::Queued,
    })
}

pub(crate) fn deliver(
    tx: &mut Transaction<'_>,
    scene: &Scene,
    account: &str,
    state: &mut State,
    now: i64,
) -> Result<bool> {
    if state.mission.is_some() {
        return Ok(false);
    }
    // Preserve the original wallet limit. A full wallet leaves the claim pending.
    let capacity = i64::from(i32::MAX) - state.resources["realMoney"];
    // Every profile writer holds the account lock. The conditional UPDATE
    // also serializes concurrent claims independently of that advisory lock.
    let Some(claim) = tx.query_opt(
        "UPDATE new_year_2027_gifts SET paid_at=$2
         WHERE account_id=$1 AND paid_at IS NULL AND banknotes<$3 RETURNING banknotes",
        params![account, now, capacity],
    )?
    else {
        return Ok(false);
    };
    let prize = SeasonReward {
        banknotes: claim.try_get(0)?,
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
    use Reservation::*;
    const ENDS: i64 = GIFT.ends_at;
    const BANKNOTES: i64 = GIFT.banknotes;
    use crate::{
        profile::write_state,
        seasons::{has_pending, pending_notice},
    };
    use std::path::Path;

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn pending_gift_uses_its_own_amount_after_a_campaign_change() {
        let mut db = crate::db::test_database();
        let scene =
            Scene::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/pack")).unwrap();
        let mut tx = db.transaction().unwrap();
        tx.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES('a','tg:101','a'), ('b','tg:102','b');
             INSERT INTO new_year_2027_gifts(account_id,requested_at) VALUES('a',1);
             INSERT INTO new_year_2027_gifts(account_id,requested_at,event_hash,banknotes)
             VALUES('b',1,'prior',23);"
        ).unwrap();
        for (account, amount) in [("a", 100), ("b", 23)] {
            let mut state = State::seed(&scene, "gift".into()).unwrap();
            let before = state.resources["realMoney"];
            let mut full = state.clone();
            full.resources
                .insert("realMoney".into(), i64::from(i32::MAX) - amount);
            assert!(!deliver(&mut tx, &scene, account, &mut full, ENDS).unwrap());
            assert!(has_pending(&mut tx, account, false).unwrap());
            assert!(deliver(&mut tx, &scene, account, &mut state, ENDS).unwrap());
            assert_eq!(state.resources["realMoney"], before + amount);
            assert_eq!(
                reserve(&mut tx, account, ENDS - 1).unwrap(),
                Received(amount)
            );
            assert!(!deliver(&mut tx, &scene, account, &mut state, ENDS + 1).unwrap());
        }
    }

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
        assert_eq!(reserve(&mut tx, "a", now).unwrap(), Level);
        assert_eq!(reserve(&mut tx, "b", ENDS).unwrap(), Expired);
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
        assert_eq!(reserve(&mut tx, "a", now).unwrap(), Queued);
        assert_eq!(reserve(&mut tx, "a", now).unwrap(), Queued);
        assert!(has_pending(&mut tx, "a", false).unwrap());
        let terms = tx
            .query_one(
                "SELECT event_hash,banknotes FROM new_year_2027_gifts WHERE account_id='a'",
                &[],
            )
            .unwrap();
        assert_eq!(terms.get::<_, String>(0), EVENT_HASH);
        assert_eq!(terms.get::<_, i64>(1), BANKNOTES);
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
        busy.mission = Some(warzone_shared::mission::Session {
            upgrade_classes: None,
            camera_serial: 0,
            camera: scene.camera,
            id: "busy".into(),
            opened: 1,
            reward_eligible: false,
            battle: warzone_shared::battle::Battle::new(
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
        assert_eq!(notice.reward.banknotes, BANKNOTES);
        assert!(!has_pending(&mut db, "a", false).unwrap());
        db.execute("DELETE FROM league_notices WHERE id=$1", params![notice.id])
            .unwrap();
        let mut tx = db.transaction().unwrap();
        assert_eq!(reserve(&mut tx, "a", now).unwrap(), Received(BANKNOTES));
        assert!(!deliver(&mut tx, &scene, "a", &mut restored, ENDS + 10).unwrap());
        assert!(pending_notice(&mut tx, "a").unwrap().is_none());
        assert_eq!(restored.resources["realMoney"], before + BANKNOTES);
    }
}
