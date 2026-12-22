//! VK launch is authentication only. Linking a second sign-in method always
//! needs proof from both sides. A nickname or base code is never proof.
use super::{active_token, digest, is_hex, session_account, unauthenticated};
use crate::{App, Error, Result, blocking, db::QueryRows, now, params, random_hex};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac_sha256::HMAC;
use postgres::GenericClient;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, env};
use subtle::ConstantTimeEq;

const VALIDITY: i64 = 300;
const FUTURE_SKEW: i64 = 30;
const SESSION: i64 = 12 * 3600;

pub(crate) struct Config {
    app_id: String,
    secret: String,
}
impl Config {
    pub(crate) fn configured() -> anyhow::Result<Option<Self>> {
        match (env::var("WARZONE_VK_APP_ID"), env::var("WARZONE_VK_SECRET")) {
            (Err(env::VarError::NotPresent), Err(env::VarError::NotPresent)) => Ok(None),
            (Ok(app_id), Ok(secret))
                if positive_id(&app_id).is_some()
                    && secret.len() >= 16
                    && !secret.contains(char::is_whitespace) =>
            {
                Ok(Some(Self { app_id, secret }))
            }
            _ => anyhow::bail!("Set both WARZONE_VK_APP_ID and WARZONE_VK_SECRET, or omit both"),
        }
    }
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/config", get(config))
        .route("/launch", post(launch))
        .route("/create", post(create))
        .route("/claim", post(claim))
        .route("/poll", post(poll))
        .route("/link/start", post(start))
        .route("/link/status", get(status))
        .route("/link/confirm", post(confirm))
        .route("/link/cancel", post(cancel))
        .route("/link/remove", post(remove))
}

async fn config(State(app): State<App>) -> Json<Value> {
    Json(json!({"enabled":app.vk.is_some(),"app_id":app.vk.as_ref().map(|cfg|&cfg.app_id)}))
}

fn enabled(app: &App) -> Result<&Config> {
    app.vk.as_ref().ok_or_else(|| {
        Error(
            StatusCode::NOT_FOUND,
            "Вход через ВК пока недоступен".into(),
        )
    })
}

fn positive_id(value: &str) -> Option<i64> {
    let n = value.parse::<i64>().ok()?;
    (n > 0 && n.to_string() == value).then_some(n)
}

// VKCOM/vk-apps-launch-params, examples/python3.py. Use just the signed vk_*
// pairs, not the incoming URL or an HTTP Referer. Reject ambiguous fields.
fn verify(params: &str, cfg: &Config, clock: i64) -> Option<(i64, [u8; 32])> {
    if params.len() > 8192 {
        return None;
    }
    let mut fields = BTreeMap::new();
    let data = params.strip_prefix('?').unwrap_or(params);
    for (key, value) in form_urlencoded::parse(data.as_bytes()) {
        if key != "sign" && !key.starts_with("vk_") {
            continue;
        }
        if !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || value.contains(['\n', '\r', '\u{fffd}'])
            || fields.insert(key, value).is_some()
        {
            return None;
        }
    }
    let sign = fields.remove("sign")?;
    let user = positive_id(fields.get("vk_user_id")?)?;
    let ts = positive_id(fields.get("vk_ts")?)?;
    if fields.get("vk_app_id")? != &cfg.app_id
        || !(clock - VALIDITY..=clock + FUTURE_SKEW).contains(&ts)
    {
        return None;
    }
    let signed = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish()
        .replace("%7E", "~")
        .replace('*', "%2A");
    // The VK Python example uses urlencode, the Node example uses
    // encodeURIComponent. Both representations must authenticate the same
    // fully parsed fields. A literal plus remains %2B in both.
    let uri = signed
        .replace('+', "%20")
        .replace("%2A", "*")
        .replace("%21", "!")
        .replace("%27", "'")
        .replace("%28", "(")
        .replace("%29", ")");
    let valid = |text: &str| {
        let expected = URL_SAFE_NO_PAD.encode(HMAC::mac(text, &cfg.secret));
        bool::from(expected.as_bytes().ct_eq(sign.as_bytes()))
    };
    (valid(&signed) || (uri != signed && valid(&uri)))
        .then(|| (user, hmac_sha256::Hash::hash(sign.as_bytes())))
}

fn expired() -> Error {
    Error::bad("Срок запроса истёк или код неверен. Запроси новый код.")
}
fn conflict() -> Error {
    Error(
        StatusCode::CONFLICT,
        "Этот профиль уже привязан. Две базы объединить нельзя.".into(),
    )
}

pub(super) fn bind_provider(
    tx: &mut impl GenericClient,
    provider: &str,
    id: i64,
    account: &str,
) -> Result<()> {
    if tx.execute(
        "INSERT INTO external_identities(provider,provider_user_id,account_id) VALUES($1,$2,$3)
         ON CONFLICT DO NOTHING",
        params![provider, id, account],
    )? != 1
    {
        return Err(conflict());
    }
    Ok(())
}

fn existing(tx: &mut impl GenericClient, id: i64) -> Result<Option<String>> {
    Ok(tx.query_optional(
        "SELECT account_id FROM external_identities WHERE provider='vk' AND provider_user_id=$1",
        params![id],
        |r| r.try_get(0),
    )?)
}

fn sign_in(
    app: &App,
    tx: &mut impl GenericClient,
    account: &str,
    vk_id: i64,
    clock: i64,
) -> Result<Json<Value>> {
    // Serialize sign-in with unlink, including a delayed launch or poll.
    tx.query_one(
        "SELECT id FROM accounts WHERE id=$1 FOR UPDATE",
        params![account],
    )?;
    if existing(tx, vk_id)?.as_deref() != Some(account) {
        return Err(invalid_launch());
    }
    // A cookie is not reliable in third-party iframes. Never accept these
    // prefixed tokens as cookies, or Telegram cookies as bearer tokens.
    let token = format!("vk_{}", random_hex(32)?);
    tx.execute(
        "INSERT INTO sessions(digest,account_id,expires,provider) VALUES($1,$2,$3,'vk')",
        params![digest(app, &token).as_slice(), account, clock + SESSION],
    )?;
    Ok(Json(
        json!({"state":"signed_in","token":token,"expires":clock+SESSION}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Launch {
    launch_params: String,
}

async fn launch(State(app): State<App>, Json(input): Json<Launch>) -> Result<Json<Value>> {
    let clock = now();
    let (vk_id, proof) =
        verify(&input.launch_params, enabled(&app)?, clock).ok_or_else(invalid_launch)?;
    blocking(move || begin(&app, vk_id, proof, clock)).await
}

fn begin(app: &App, vk_id: i64, proof: [u8; 32], clock: i64) -> Result<Json<Value>> {
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    tx.execute(
        "DELETE FROM vk_launches WHERE expires<$1",
        params![clock - FUTURE_SKEW],
    )?;
    tx.execute("DELETE FROM vk_links WHERE expires<=$1", params![clock])?;
    tx.execute("DELETE FROM sessions WHERE expires<=$1", params![clock])?;
    let ticket = random_hex(32)?;
    let ticket_key = digest(app, &ticket);
    let expires = clock + VALIDITY;
    let account = existing(&mut tx, vk_id)?;
    let inserted = tx.execute(
        "INSERT INTO vk_launches(proof,ticket,vk_id,expires,consumed)
         VALUES($1,$2,$3,$4,$5) ON CONFLICT(proof) DO NOTHING",
        params![
            proof.as_slice(),
            ticket_key.as_slice(),
            vk_id,
            expires,
            account.is_some()
        ],
    )?;
    if inserted != 1 {
        return Err(invalid_launch());
    }
    let response = if let Some(account) = account {
        sign_in(app, &mut tx, &account, vk_id, clock)?
    } else {
        Json(json!({
            "state":"choose","ticket":ticket,"expires":expires,"vk_id":vk_id.to_string()
        }))
    };
    tx.commit()?;
    Ok(response)
}

fn invalid_launch() -> Error {
    Error(
        StatusCode::UNAUTHORIZED,
        "Закрой игру и открой её заново из ВКонтакте".into(),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    ticket: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    ticket: String,
    code: String,
}

enum Choice {
    Create,
    Claim(String),
    Poll,
}

async fn create(State(app): State<App>, Json(input): Json<Ticket>) -> Result<Json<Value>> {
    blocking(move || choose(&app, &input.ticket, Choice::Create)).await
}
async fn claim(State(app): State<App>, Json(input): Json<Claim>) -> Result<Json<Value>> {
    blocking(move || choose(&app, &input.ticket, Choice::Claim(input.code))).await
}
async fn poll(State(app): State<App>, Json(input): Json<Ticket>) -> Result<Json<Value>> {
    blocking(move || choose(&app, &input.ticket, Choice::Poll)).await
}

fn code_hash(app: &App, code: &str) -> Result<[u8; 32]> {
    let clean = code.trim().replace('-', "").to_ascii_uppercase();
    if !is_hex(&clean, 10) {
        return Err(expired());
    }
    Ok(digest(app, &format!("vk-link:{clean}")))
}

fn choose(app: &App, ticket: &str, choice: Choice) -> Result<Json<Value>> {
    enabled(app)?;
    if !is_hex(ticket, 64) {
        return Err(expired());
    }
    let ticket = digest(app, ticket);
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    let clock = now();
    let (id, approved): (i64, Option<String>) = tx
        .query_optional(
            "SELECT vk_id,approved FROM vk_launches WHERE ticket=$1 AND NOT consumed
         AND expires>$2 AND attempts<5 FOR UPDATE",
            params![ticket.as_slice(), clock],
            |r| Ok((r.try_get(0)?, r.try_get(1)?)),
        )?
        .ok_or_else(expired)?;
    let account = match choice {
        Choice::Poll => match approved {
            Some(account) => account,
            None => {
                let pending = pending(&mut tx, &ticket, clock)?.ok_or_else(expired)?;
                return Ok(pending);
            }
        },
        Choice::Create | Choice::Claim(_) => {
            if approved.is_some()
                || existing(&mut tx, id)?.is_some()
                || pending(&mut tx, &ticket, clock)?.is_some()
            {
                return Err(conflict());
            }
            if let Choice::Claim(code) = choice {
                let key = code_hash(app, &code)?;
                // Bind this code to exactly one ticket. Invalid attempts are
                // committed even when the endpoint returns an error.
                if tx.execute(
                    "UPDATE vk_links SET ticket=$1 WHERE code=$2 AND expires>$3 AND ticket IS NULL",
                    params![ticket.as_slice(), key.as_slice(), clock],
                )? != 1
                {
                    tx.execute(
                        "UPDATE vk_launches SET attempts=attempts+1 WHERE ticket=$1",
                        params![ticket.as_slice()],
                    )?;
                    tx.commit()?;
                    return Err(expired());
                }
                let response = pending(&mut tx, &ticket, clock)?.ok_or_else(expired)?;
                tx.commit()?;
                return Ok(response);
            }
            let account = random_hex(16)?;
            let inserted = tx.execute(
                "INSERT INTO accounts(id,identity,base_code) VALUES($1,$2,$3)
                 ON CONFLICT(identity) DO NOTHING",
                params![account, format!("vk:{id}"), random_hex(6)?],
            )?;
            if inserted != 1 {
                return Err(conflict());
            }
            bind_provider(&mut tx, "vk", id, &account)?;
            account
        }
    };
    tx.execute(
        "UPDATE vk_launches SET consumed=true WHERE ticket=$1",
        params![ticket.as_slice()],
    )?;
    let response = sign_in(app, &mut tx, &account, id, clock)?;
    tx.commit()?;
    Ok(response)
}

fn pending(
    tx: &mut impl GenericClient,
    ticket: &[u8; 32],
    clock: i64,
) -> Result<Option<Json<Value>>> {
    Ok(tx.query_optional(
        "SELECT n.nickname,a.base_code,LEAST(l.expires,v.expires) FROM vk_links l
         JOIN vk_launches v ON v.ticket=l.ticket JOIN accounts a ON a.id=l.account_id
         LEFT JOIN account_nicknames n ON n.account_id=a.id WHERE l.ticket=$1 AND l.expires>$2",
        params![ticket.as_slice(), clock],
        |r| {
            Ok(Json(json!({
                "state":"pending","nickname":r.try_get::<_,Option<String>>(0)?,
                "base_code":r.try_get::<_,String>(1)?,"expires":r.try_get::<_,i64>(2)?
            })))
        },
    )?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    vk_id: String,
    code: String,
}

enum Link {
    Start,
    Status,
    Cancel,
    Confirm(Confirm),
}

async fn start(
    State(app): State<App>,
    headers: HeaderMap,
    Json(_): Json<Empty>,
) -> Result<Json<Value>> {
    blocking(move || link(&app, &headers, Link::Start)).await
}
async fn status(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    blocking(move || link(&app, &headers, Link::Status)).await
}
async fn cancel(
    State(app): State<App>,
    headers: HeaderMap,
    Json(_): Json<Empty>,
) -> Result<Json<Value>> {
    blocking(move || link(&app, &headers, Link::Cancel)).await
}
async fn confirm(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Confirm>,
) -> Result<Json<Value>> {
    blocking(move || link(&app, &headers, Link::Confirm(input))).await
}

fn link(app: &App, headers: &HeaderMap, op: Link) -> Result<Json<Value>> {
    enabled(app)?;
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(unauthenticated());
    }
    let issuer = digest(app, active_token(app, headers).ok_or_else(unauthenticated)?);
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    let clock = now();
    let account = session_account(app, &mut tx, headers)?.ok_or_else(unauthenticated)?;
    let linked: bool = tx
        .query_optional(
            "SELECT EXISTS(SELECT 1 FROM external_identities x
                       WHERE x.account_id=a.id AND x.provider='vk')
         FROM accounts a WHERE a.id=$1 AND a.identity LIKE 'tg:%' FOR UPDATE",
            params![account],
            |r| r.try_get(0),
        )?
        .ok_or_else(unauthenticated)?;
    if linked {
        return if matches!(op, Link::Status) {
            Ok(Json(json!({"state":"linked"})))
        } else {
            Err(conflict())
        };
    }
    let issuer = issuer.as_slice();
    let response = match op {
        Link::Start => {
            let code = random_hex(5)?.to_ascii_uppercase();
            let expires = clock + VALIDITY;
            let key = code_hash(app, &code)?;
            tx.execute(
                "INSERT INTO vk_links(account_id,issuer,code,expires) VALUES($1,$2,$3,$4)
                 ON CONFLICT(account_id) DO UPDATE SET issuer=excluded.issuer,code=excluded.code,
                 expires=excluded.expires,ticket=NULL",
                params![account, issuer, key.as_slice(), expires],
            )?;
            json!({"code":code,"expires":expires})
        }
        Link::Cancel => {
            tx.execute(
                "DELETE FROM vk_links WHERE account_id=$1 AND issuer=$2",
                params![account, issuer],
            )?;
            json!({"state":"idle"})
        }
        Link::Status => link_status(&mut tx, &account, issuer, clock)?,
        Link::Confirm(input) => {
            let id = positive_id(&input.vk_id).ok_or_else(expired)?;
            let key = code_hash(app, &input.code)?;
            // Never grant by user id alone. The approval is scoped to the
            // original browser session, displayed code and claiming VK ticket.
            let granted = tx.execute(
                "UPDATE vk_launches v SET approved=$1 FROM vk_links l
                 WHERE l.account_id=$1 AND l.issuer=$2 AND l.code=$3 AND l.ticket=v.ticket
                   AND l.expires>$4 AND v.expires>$4 AND v.vk_id=$5
                   AND NOT v.consumed AND v.approved IS NULL",
                params![account, issuer, key.as_slice(), clock, id],
            )?;
            if granted != 1 {
                return Err(expired());
            }
            bind_provider(&mut tx, "vk", id, &account)?;
            tx.execute("DELETE FROM vk_links WHERE account_id=$1", params![account])?;
            json!({"state":"linked"})
        }
    };
    tx.commit()?;
    Ok(Json(response))
}

fn link_status(
    tx: &mut impl GenericClient,
    account: &str,
    issuer: &[u8],
    clock: i64,
) -> Result<Value> {
    let current = tx.query_optional(
        "SELECT v.vk_id,LEAST(l.expires,v.expires)
         FROM vk_links l LEFT JOIN vk_launches v ON v.ticket=l.ticket
         WHERE l.account_id=$1 AND l.issuer=$2 AND l.expires>$3
           AND (l.ticket IS NULL OR (v.expires>$3 AND NOT v.consumed))",
        params![account, issuer, clock],
        |r| Ok((r.try_get::<_, Option<i64>>(0)?, r.try_get::<_, i64>(1)?)),
    )?;
    Ok(match current {
        Some((Some(id), expires)) => {
            json!({"state":"confirm","vk_id":id.to_string(),"expires":expires})
        }
        Some((None, expires)) => json!({"state":"waiting","expires":expires}),
        None => json!({"state":"idle"}),
    })
}

// Do not expose provider identifiers just to detect a stale confirmation.
// A different pairing on the same base invalidates the displayed action.
pub(super) fn binding(secret: &[u8], account: &str, identity: &str, vk: i64) -> String {
    URL_SAFE_NO_PAD.encode(HMAC::mac(
        format!("binding:{account}:{identity}:{vk}"),
        secret,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Removal {
    provider: String,
    binding: String,
}

async fn remove(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Removal>,
) -> Result<Json<Value>> {
    blocking(move || {
        let token = active_token(&app, &headers).ok_or_else(unauthenticated)?;
        let current = if token.starts_with("vk_") { "vk" } else { "tg" };
        let session = digest(&app, token);
        let mut db = app.db()?;
        let mut tx = db.transaction()?;
        unlink(&mut tx, &app.secret, &session, current, &input, now())?;
        tx.commit()?;
        Ok(Json(json!({"state":"unlinked"})))
    })
    .await
}

fn unlink(
    tx: &mut postgres::Transaction<'_>,
    secret: &[u8],
    session: &[u8],
    current: &str,
    input: &Removal,
    clock: i64,
) -> Result<()> {
    // Proof of the remaining login is the live session itself. Never allow
    // removing its provider (or disabling the only usable way back in).
    if !matches!(
        (current, input.provider.as_str()),
        ("tg", "vk") | ("vk", "tg")
    ) {
        return Err(Error::bad(
            "Сохрани текущий способ входа. Для его отключения войди через другую площадку.",
        ));
    }
    let account: String = tx
        .query_optional(
            "SELECT account_id FROM sessions WHERE digest=$1 AND expires>$2
          AND (provider IS NULL OR provider=$3)",
            params![session, clock, current],
            |r| r.try_get(0),
        )?
        .ok_or_else(unauthenticated)?;
    // Poll takes the ticket before the account. Use the same order and
    // preserve the consumed launch proof to prevent its reuse.
    tx.execute(
        "UPDATE vk_launches SET consumed=true WHERE approved=$1 AND NOT consumed",
        params![account],
    )?;
    tx.query_one(
        "SELECT id FROM accounts WHERE id=$1 FOR UPDATE",
        params![account],
    )?;
    // Re-read both mappings and the session after any competing unlink.
    let stale = || {
        Error(
            StatusCode::CONFLICT,
            "Привязки изменились. Открой настройки ещё раз.".into(),
        )
    };
    let (identity, vk): (String, i64) = tx
        .query_optional(
            "SELECT a.identity,v.provider_user_id FROM accounts a
         JOIN external_identities v ON v.account_id=a.id AND v.provider='vk'
         JOIN external_identities t ON t.account_id=a.id AND t.provider='tg'
         JOIN sessions s ON s.account_id=a.id AND s.digest=$2 AND s.expires>$3
         WHERE a.id=$1 AND a.identity='tg:'||t.provider_user_id::text FOR UPDATE OF s",
            params![account, session, clock],
            |r| Ok((r.try_get(0)?, r.try_get(1)?)),
        )?
        .ok_or_else(stale)?;
    if input.binding != binding(secret, &account, &identity, vk) {
        return Err(stale());
    }
    if current == "vk" {
        tx.execute(
            "UPDATE accounts SET identity=$2 WHERE id=$1",
            params![account, format!("vk:{vk}")],
        )?;
    }
    if tx.execute(
        "DELETE FROM external_identities WHERE account_id=$1 AND provider=$2",
        params![account, input.provider],
    )? != 1
    {
        return Err(stale());
    }
    tx.execute("DELETE FROM vk_links WHERE account_id=$1", params![account])?;
    tx.execute(
        "DELETE FROM telegram_challenges WHERE link_account=$1",
        params![account],
    )?;
    tx.execute(
        "DELETE FROM sessions WHERE account_id=$1 AND digest<>$2
               AND (provider IS NULL OR provider=$3)",
        params![account, session, input.provider],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{COOKIE, session_token, telegram_account};

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn unlink_preserves_base_and_live_login_and_revokes_removed_sessions() {
        let mut db = crate::db::test_database();
        for (current, removed) in [("tg", "vk"), ("vk", "tg")] {
            let mut tx = db.transaction().unwrap();
            let account = telegram_account(&mut tx, 123, None).unwrap();
            bind_provider(&mut tx, "vk", 55, &account).unwrap();
            tx.execute(
                "INSERT INTO game_profiles(account_id,revision,state,base_level,base_honor,scene_seed) VALUES($1,9,'kept',1,0,'test')",
                params![account],
            )
            .unwrap();
            for (id, provider) in [
                (1, Some(current)),
                (2, Some(current)),
                (3, Some(removed)),
                (4, None),
            ] {
                tx.execute(
                    "INSERT INTO sessions(digest,account_id,expires,provider) VALUES($1,$2,99,$3)",
                    params![&[id as u8][..], account, provider],
                )
                .unwrap();
            }
            tx.execute("INSERT INTO vk_launches(proof,ticket,vk_id,expires,approved) VALUES('a','b',55,90,$1)",params![account]).unwrap();
            let secret = b"local-test";
            let mut req = Removal {
                provider: removed.into(),
                binding: binding(secret, &account, "tg:123", 56),
            };
            assert!(unlink(&mut tx, secret, &[1], current, &req, 10).is_err());
            req.binding = binding(secret, &account, "tg:123", 55);
            assert!(unlink(&mut tx, secret, &[3], current, &req, 10).is_err());
            assert!(unlink(&mut tx, secret, &[1], current, &req, 99).is_err());
            req.provider = current.into();
            assert!(unlink(&mut tx, secret, &[1], current, &req, 10).is_err());
            req.provider = removed.into();
            unlink(&mut tx, secret, &[1], current, &req, 10).unwrap();
            assert!(unlink(&mut tx, secret, &[1], current, &req, 10).is_err());
            assert_eq!(
                tx.query_one(
                    "SELECT identity FROM accounts WHERE id=$1",
                    params![account]
                )
                .unwrap()
                .get::<_, String>(0),
                if current == "vk" { "vk:55" } else { "tg:123" }
            );
            assert_eq!(
                tx.query_one(
                    "SELECT provider FROM external_identities WHERE account_id=$1",
                    params![account]
                )
                .unwrap()
                .get::<_, String>(0),
                current
            );
            assert_eq!(
                tx.query_one(
                    "SELECT COUNT(*) FROM sessions WHERE account_id=$1",
                    params![account]
                )
                .unwrap()
                .get::<_, i64>(0),
                2
            );
            assert_eq!(
                tx.query_one(
                    "SELECT COUNT(*) FROM sessions WHERE account_id=$1 AND provider=$2",
                    params![account, current]
                )
                .unwrap()
                .get::<_, i64>(0),
                2
            );
            assert!(
                tx.query_one(
                    "SELECT consumed FROM vk_launches WHERE approved=$1",
                    params![account]
                )
                .unwrap()
                .get::<_, bool>(0)
            );
            assert_eq!(
                tx.query_one(
                    "SELECT state FROM game_profiles WHERE account_id=$1 AND revision=9",
                    params![account]
                )
                .unwrap()
                .get::<_, String>(0),
                "kept"
            );
            if current == "vk" {
                assert_eq!(
                    telegram_account(&mut tx, 456, Some(account.clone())).unwrap(),
                    account
                );
            } else {
                bind_provider(&mut tx, "vk", 66, &account).unwrap();
            }
            assert!(unlink(&mut tx, secret, &[1], current, &req, 10).is_err());
            tx.rollback().unwrap();
        }
    }

    #[test]
    fn vk_signed_parameters_require_app_id_user_age_and_unique_fields() {
        // Independent Python hashlib + urllib and JS encodeURIComponent vectors.
        let cfg = Config {
            app_id: "12".into(),
            secret: "vk-test-signature-fixture".into(),
        };
        let query = concat!(
            "?track=unused&vk_user_id=123&vk_app_id=12&vk_ref=x+y%2B~%2A%25%2C%3D%D1%91",
            "&vk_access_token_settings=&vk_ts=1700000000",
            "&sign=3uXid51quM2Zd228d2PiQvDLXsEn9lcaAEy8tDMZJwM"
        );
        let js = query.replace("x+y", "x%20y").replace(
            "3uXid51quM2Zd228d2PiQvDLXsEn9lcaAEy8tDMZJwM",
            "1hMFDKuJ8_R_SfIU5f9K8duQguE9p5E3qWrfRk4Jsf0",
        );
        let clock = 1_700_000_000;
        for data in [query, &js] {
            assert_eq!(verify(data, &cfg, clock).unwrap().0, 123);
            assert!(verify(data, &cfg, clock + 301).is_none());
            assert!(verify(data, &cfg, clock - 31).is_none());
            assert!(verify(&data.replace("123", "124"), &cfg, clock).is_none());
            assert!(verify(&data.replace("%2B", "+"), &cfg, clock).is_none());
            for extra in [
                "&vk_user_id=123",
                "&sign=another",
                "&vk_ts=1",
                "&vk_app_id=12",
            ] {
                assert!(verify(&format!("{data}{extra}"), &cfg, clock).is_none());
            }
        }
        let other = Config {
            app_id: "13".into(),
            ..cfg
        };
        assert!(verify(query, &other, clock).is_none());
    }

    #[test]
    fn vk_bearer_never_falls_back_to_another_cookie() {
        let mut headers = HeaderMap::new();
        let cookie = "b".repeat(64);
        let token = format!("vk_{}", "c".repeat(64));
        headers.insert(
            header::COOKIE,
            format!("{COOKIE}={cookie}").parse().unwrap(),
        );
        assert_eq!(session_token(&headers), Some(cookie.as_str()));
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        assert_eq!(session_token(&headers), Some(token.as_str()));
        headers.append(header::AUTHORIZATION, "Bearer duplicate".parse().unwrap());
        assert_eq!(session_token(&headers), None);
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {cookie}").parse().unwrap(),
        );
        assert_eq!(session_token(&headers), None);
        headers.remove(header::AUTHORIZATION);
        headers.insert(header::COOKIE, format!("{COOKIE}={token}").parse().unwrap());
        assert_eq!(session_token(&headers), None);
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn vk_can_add_telegram_but_never_merge_existing_accounts() {
        let mut db = crate::db::test_database();
        let mut tx = db.transaction().unwrap();
        let first = telegram_account(&mut tx, 123, None).unwrap();
        tx.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES('other','vk:55','other-code')",
        )
        .unwrap();
        bind_provider(&mut tx, "vk", 55, "other").unwrap();
        assert!(bind_provider(&mut tx, "vk", 55, &first).is_err());
        assert!(bind_provider(&mut tx, "vk", 99, "other").is_err());
        assert!(telegram_account(&mut tx, 123, Some("other".into())).is_err());
        assert_eq!(
            telegram_account(&mut tx, 456, Some("other".into())).unwrap(),
            "other"
        );
        assert_eq!(telegram_account(&mut tx, 456, None).unwrap(), "other");
        assert_eq!(telegram_account(&mut tx, 123, None).unwrap(), first);
        assert_eq!(existing(&mut tx, 55).unwrap().as_deref(), Some("other"));
        assert_eq!(
            tx.query_one("SELECT COUNT(*) FROM accounts", &[])
                .unwrap()
                .get::<_, i64>(0),
            2
        );
        // Installing the schema again also backfills pre-existing TG users.
        tx.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES('old','tg:987','old-code')",
        )
        .unwrap();
        tx.batch_execute(&crate::db::SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
            .unwrap();
        assert_eq!(
            tx.query_one("SELECT COUNT(*) FROM external_identities", &[])
                .unwrap()
                .get::<_, i64>(0),
            4
        );
    }
}
