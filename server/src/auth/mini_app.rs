use super::{CookieHeaders, new_session, session_token, telegram_account};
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
    #[serde(default)]
    check_existing: bool,
}

#[derive(Deserialize)]
struct User {
    id: i64,
}

fn telegram_user(data: &str, token: &str, clock: i64) -> Option<i64> {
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
    (1..(1_i64 << 52)).contains(&user.id).then_some(user.id)
}

pub(crate) async fn login(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Launch>,
) -> Result<Response> {
    blocking(move || {
        let token = app.telegram_token.as_deref().ok_or_else(|| {
            Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Автовход в Telegram пока недоступен".into(),
            )
        })?;
        let clock = now();
        let id = telegram_user(&input.init_data, token, clock).ok_or_else(|| {
            Error(
                StatusCode::UNAUTHORIZED,
                "Открой игру заново из Telegram для автовхода".into(),
            )
        })?;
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
                return Ok(Json(json!({"signed_in":true})).into_response());
            }
            if identity.starts_with("legacy:") {
                if !input.link_legacy {
                    return Err(Error(
                        StatusCode::CONFLICT,
                        "Привяжи Telegram к существующему профилю кнопкой ниже".into(),
                    ));
                }
                link = Some(account);
            }
        }
        if input.link_legacy && link.is_none() {
            return Err(Error(
                StatusCode::CONFLICT,
                "Открой профиль в той же вкладке".into(),
            ));
        }
        if input.check_existing
            && app.vk.is_some()
            && link.is_none()
            && super::telegram_owner(&mut tx, id)?.is_none()
        {
            return Ok(Json(json!({"state":"choose"})).into_response());
        }
        let account = telegram_account(&mut tx, id, link)?;
        tx.execute("DELETE FROM sessions WHERE expires<=$1", params![clock])?;
        let response: (CookieHeaders, Json<Value>) =
            new_session(&app, &mut tx, &headers, &account, clock)?;
        tx.commit()?;
        Ok(response.into_response())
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
            Some(1_234_567_890_123)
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
}
