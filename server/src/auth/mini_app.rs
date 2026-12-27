use super::{CookieHeaders, new_session, session_token, telegram_account};
use crate::seasons::{events::NEW_YEAR_2027 as GIFT, new_year};
use crate::telegram::RU;
use crate::{App, Error, Result, blocking, db::QueryRows, now, params};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use hmac_sha256::HMAC;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt::Write};
use subtle::ConstantTimeEq;

const LOGIN_SECONDS: i64 = 300;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Launch {
    init_data: String,
    #[serde(default)]
    link_legacy: bool,
    // Existing 0.7.4 tabs send this field before checking the build version.
    #[serde(default, rename = "check_existing")]
    _check_existing: bool,
}

#[derive(Deserialize)]
struct User {
    id: i64,
}

#[derive(Debug, PartialEq)]
struct VerifiedLaunch {
    id: i64,
    new_year: bool,
}

impl VerifiedLaunch {
    fn apply(
        &self,
        tx: &mut postgres::Transaction<'_>,
        account: &str,
        clock: i64,
        body: &mut Value,
    ) -> Result<()> {
        if self.new_year {
            super::gift_status(body, new_year::reserve(tx, account, clock)?);
        }
        Ok(())
    }
}

fn telegram_user(data: &str, token: &str, clock: i64) -> Option<VerifiedLaunch> {
    if data.is_empty() || data.len() > 8192 {
        return None;
    }
    let mut fields = BTreeMap::new();
    for (name, value) in form_urlencoded::parse(data.as_bytes()) {
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            || value.contains(['\n', '\r'])
            || fields.insert(name, value).is_some()
        {
            return None;
        }
    }
    let hash = fields.remove("hash")?;
    let mut check = String::new();
    for (name, value) in &fields {
        if !check.is_empty() {
            check.push('\n');
        }
        write!(check, "{name}={value}").unwrap();
    }
    let key = HMAC::mac(token, "WebAppData");
    let mut expected = String::with_capacity(64);
    for byte in HMAC::mac(check, key) {
        write!(expected, "{byte:02x}").unwrap();
    }
    if !bool::from(expected.as_bytes().ct_eq(hash.as_bytes())) {
        return None;
    }
    let timestamp = fields.get("auth_date")?.parse::<i64>().ok()?;
    if !(clock - LOGIN_SECONDS..=clock + 30).contains(&timestamp) {
        return None;
    }
    let user: User = serde_json::from_str(fields.get("user")?).ok()?;
    (1..(1_i64 << 52))
        .contains(&user.id)
        .then_some(VerifiedLaunch {
            id: user.id,
            // Consult only signed fields from the authenticated launch.
            new_year: fields
                .get("start_param")
                .is_some_and(|s| s == GIFT.start_param),
        })
}

pub(crate) async fn login(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Launch>,
) -> Result<Response> {
    blocking(move || {
        let token = app
            .telegram_token
            .as_deref()
            .ok_or_else(|| Error(StatusCode::SERVICE_UNAVAILABLE, RU.login_unavailable.into()))?;
        let clock = now();
        let launch = telegram_user(&input.init_data, token, clock)
            .ok_or_else(|| Error(StatusCode::UNAUTHORIZED, RU.login_reopen.into()))?;
        let id = launch.id;
        let mut db = app.db()?;
        let mut tx = db.transaction()?;
        let mut link = None;
        if let Some(previous) = session_token(&headers)
            && let Some((account, identity)) = tx.query_optional(
                "SELECT a.id,a.identity FROM sessions s JOIN accounts a ON a.id=s.account_id
                 WHERE s.digest=$1 AND s.expires>$2",
                params![super::digest(&app, previous).as_slice(), clock],
                |r| Ok((r.try_get::<_, String>(0)?, r.try_get::<_, String>(1)?)),
            )?
        {
            if identity == format!("tg:{id}") {
                let mut body = json!({"signed_in":true});
                launch.apply(&mut tx, &account, clock, &mut body)?;
                tx.commit()?;
                return Ok(Json(body).into_response());
            }
            if identity.starts_with("legacy:") {
                if !input.link_legacy {
                    return Err(Error(StatusCode::CONFLICT, RU.login_connect.into()));
                }
                link = Some(account);
            }
        }
        if input.link_legacy && link.is_none() {
            return Err(Error(StatusCode::CONFLICT, RU.login_same_tab.into()));
        }
        let account = telegram_account(&mut tx, id, link)?;
        tx.execute("DELETE FROM sessions WHERE expires<=$1", params![clock])?;
        let (cookies, Json(mut body)): (CookieHeaders, Json<Value>) =
            new_session(&app, &mut tx, &headers, &account, clock)?;
        launch.apply(&mut tx, &account, clock, &mut body)?;
        tx.commit()?;
        Ok((cookies, Json(body)).into_response())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mini_app_checks_bot_signature_age_user_and_duplicate_fields() {
        // Fixed HMAC vector computed independently with Python hashlib.
        let token = "123456:example-token";
        let body = concat!(
            "user=%7B%22id%22%3A1234567890123%2C%22first_name%22%3A%22A%2BB%22%7D",
            "&signature=Example_signature&auth_date=1700000000",
            "&hash=04f2cedaed027c10763b7974d1c7c839b0466a5de8c831a38848c5b8a2916651"
        );
        assert_eq!(
            telegram_user(body, token, 1_700_000_100),
            Some(VerifiedLaunch {
                id: 1_234_567_890_123,
                new_year: false
            })
        );
        assert_eq!(telegram_user(body, token, 1_700_000_301), None);
        assert_eq!(telegram_user(body, token, 1_699_999_969), None);
        assert_eq!(
            telegram_user(body, "123456:another-token", 1_700_000_100),
            None
        );
        assert_eq!(
            telegram_user(
                &body.replace("1234567890123", "1234567890124"),
                token,
                1_700_000_100
            ),
            None
        );
        assert_eq!(
            telegram_user(
                &format!("{body}&auth_date=1700000000"),
                token,
                1_700_000_100
            ),
            None
        );
    }

    #[test]
    fn only_a_signed_campaign_parameter_enables_the_gift() {
        let token = "123456:example-token";
        let body = concat!(
            "user=%7B%22id%22%3A1234567890123%7D&start_param=newyear2027&auth_date=1800046700",
            "&hash=84b995663ebd8b1195d98c52c98e523450e2e30a7de577679a6b18ba034f672c"
        );
        let parse = |s: &str| telegram_user(s, token, 1_800_046_710);
        assert_eq!(
            parse(body),
            Some(VerifiedLaunch {
                id: 1_234_567_890_123,
                new_year: true
            })
        );
        assert_eq!(parse(&body.replace("newyear2027", "wrong")), None);
        assert_eq!(parse(&format!("{body}&start_param=newyear2027")), None);
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn telegram_and_web_gift_links_share_a_reservation_for_the_signed_in_account() {
        let mut db = crate::db::test_database();
        db.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES('player','tg:101','p');
             INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed) VALUES('player',1,'{}',10,0,'gift');"
        ).unwrap();
        let mut tx = db.transaction().unwrap();
        let account = telegram_account(&mut tx, 101, None).unwrap();
        let mut body = json!({"signed_in":true});
        let mut launch = VerifiedLaunch {
            id: 101,
            new_year: false,
        };
        launch
            .apply(&mut tx, &account, 1_800_000_000, &mut body)
            .unwrap();
        assert_eq!(body, json!({"signed_in":true}));
        assert!(!crate::seasons::has_pending(&mut tx, &account, false).unwrap());
        let mut profile = crate::auth::SessionProfile {
            id: account.clone(),
            identity: "legacy:101".into(),
            base_code: "p".into(),
            nickname: None,
        };
        let mut input = crate::auth::GiftLink {
            gift: GIFT.start_param.into(),
            base_code: profile.base_code.clone(),
        };
        let web = |tx: &mut postgres::Transaction<'_>, profile: &_, input: &_| {
            crate::auth::reserve_web_gift(tx, profile, input, 1_800_000_000)
        };
        assert!(web(&mut tx, &profile, &input).is_err());
        profile.identity = "tg:101".into();
        input.base_code = "other".into();
        assert!(web(&mut tx, &profile, &input).is_err());
        input.base_code.clone_from(&profile.base_code);
        input.gift = "wrong".into();
        assert_eq!(
            web(&mut tx, &profile, &input).unwrap(),
            new_year::Reservation::Expired
        );
        assert!(!crate::seasons::has_pending(&mut tx, &account, false).unwrap());
        input.gift = GIFT.start_param.into();
        launch.new_year = true;
        tx.execute(
            "UPDATE game_profiles SET base_level=$1",
            params![GIFT.min_level - 1],
        )
        .unwrap();
        let mut locked = json!({"signed_in":true});
        launch
            .apply(&mut tx, &account, 1_800_000_000, &mut locked)
            .unwrap();
        assert_eq!(
            locked,
            json!({"signed_in":true,"new_year_gift":"level","new_year_min_level":GIFT.min_level})
        );
        assert_eq!(
            web(&mut tx, &profile, &input).unwrap(),
            new_year::Reservation::Level
        );
        tx.execute(
            "UPDATE game_profiles SET base_level=$1",
            params![GIFT.min_level],
        )
        .unwrap();
        assert_eq!(
            web(&mut tx, &profile, &input).unwrap(),
            new_year::Reservation::Queued
        );
        assert!(crate::seasons::has_pending(&mut tx, &account, false).unwrap());
        launch
            .apply(&mut tx, &account, 1_800_000_000, &mut body)
            .unwrap();
        assert_eq!(body, json!({"signed_in":true,"new_year_gift":"queued"}));
        assert!(crate::seasons::has_pending(&mut tx, &account, false).unwrap());
        // An older campaign revision may have paid a different amount.
        tx.execute(
            "UPDATE new_year_2027_gifts SET paid_at=requested_at,banknotes=23",
            &[],
        )
        .unwrap();
        let mut received = json!({"signed_in":true});
        launch
            .apply(&mut tx, &account, 1_800_000_000, &mut received)
            .unwrap();
        assert_eq!(
            received,
            json!({"signed_in":true,"new_year_gift":"received","new_year_banknotes":23})
        );
        assert_eq!(
            web(&mut tx, &profile, &input).unwrap(),
            new_year::Reservation::Received(23)
        );
    }
}
