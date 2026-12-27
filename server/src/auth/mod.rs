use crate::telegram::{RU, invitation_prompt, language};
mod mini_app;
mod telegram_menu;
mod telegram_poll;
pub(crate) use mini_app::login as mini_app_login;
pub(crate) use telegram_poll::start as start_polling;

use crate::friends::BotScreen;
use crate::seasons::{
    events::NEW_YEAR_2027 as GIFT,
    new_year::{self, Reservation},
};
use crate::{App, Error, Result, blocking, now, random_hex};
use crate::{db::QueryRows, params};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use hmac_sha256::HMAC;
use postgres::GenericClient;
use serde::Deserialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use warzone_shared::telegram_links::{BOT, BOT_URL};

const COOKIE: &str = "warzone_pvp";
type CookieHeaders = [(header::HeaderName, HeaderValue); 1];
const SESSION_SECONDS: i64 = 30 * 86400;
const CHALLENGE_SECONDS: i64 = 300;
pub const FIXTURES: [&str; 14] = [
    "alpha",
    "bravo",
    "charlie",
    "delta",
    "echo",
    "foxtrot",
    "golf",
    "ai-rifles",
    "ai-snipers",
    "ai-rush",
    "ai-armor",
    "ai-hq",
    "ai-gambit",
    "ai-tester",
];
pub const TEST_ID_BASE: i64 = 900_000_001;
pub const TEST_WEBHOOK_SECRET: &str = "warzone_local_telegram_fixture_only";

pub fn fixture(identity: &str) -> Option<&'static str> {
    let id = identity.strip_prefix("tg:")?.parse::<i64>().ok()?;
    let index = usize::try_from(id.checked_sub(TEST_ID_BASE)?).ok()?;
    FIXTURES.get(index).copied()
}

fn session_token(headers: &HeaderMap) -> Option<&str> {
    // Reject unsupported credentials instead of opening a different cookie session.
    if headers.contains_key(header::AUTHORIZATION) {
        return None;
    }
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    let value = cookie.split(';').find_map(|part| {
        let (key, val) = part.trim().split_once('=')?;
        (key == COOKIE).then_some(val)
    })?;
    is_hex(value, 64).then_some(value)
}

fn is_hex(value: &str, n: usize) -> bool {
    value.len() == n && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn digest(app: &App, input: &str) -> [u8; 32] {
    HMAC::mac(input, &app.secret)
}

fn cookie(app: &App, token: &str, seconds: i64) -> HeaderValue {
    let secure = if app.test { "" } else { "; Secure" };
    format!("{COOKIE}={token}; Path=/api/pvp; Max-Age={seconds}; HttpOnly; SameSite=Strict{secure}")
        .parse()
        .unwrap()
}

fn session_account(
    app: &App,
    db: &mut impl GenericClient,
    headers: &HeaderMap,
) -> Result<Option<String>> {
    let Some(token) = session_token(headers) else {
        return Ok(None);
    };
    Ok(db.query_optional(
        "SELECT account_id FROM sessions WHERE digest=$1 AND expires>$2",
        params![digest(app, token).as_slice(), now()],
        |r| r.try_get(0),
    )?)
}

fn unauthenticated() -> Error {
    Error(StatusCode::UNAUTHORIZED, RU.login_required.into())
}

struct SessionProfile {
    id: String,
    identity: String,
    nickname: Option<String>,
    base_code: String,
}

fn session_profile(app: &App, token: &str) -> Result<SessionProfile> {
    let mut db = app.db()?;
    db.query_optional(
        "SELECT a.id,a.identity,n.nickname,a.base_code
         FROM sessions s
         JOIN accounts a ON a.id=s.account_id
         LEFT JOIN account_nicknames n ON n.account_id=a.id
         WHERE s.digest=$1 AND s.expires>$2",
        params![digest(app, token).as_slice(), now()],
        |r| {
            Ok(SessionProfile {
                id: r.try_get(0)?,
                identity: r.try_get(1)?,
                nickname: r.try_get(2)?,
                base_code: r.try_get(3)?,
            })
        },
    )?
    .ok_or_else(unauthenticated)
}

pub fn player(app: &App, headers: &HeaderMap) -> Result<String> {
    let token = session_token(headers).ok_or_else(unauthenticated)?;
    // Keep provider and nickname lookups off the per-action path.
    let mut db = app.db()?;
    let (id, identity): (String, String) = db
        .query_optional(
            "SELECT a.id,a.identity FROM sessions s JOIN accounts a ON a.id=s.account_id
         WHERE s.digest=$1 AND s.expires>$2",
            params![digest(app, token).as_slice(), now()],
            |r| Ok((r.try_get(0)?, r.try_get(1)?)),
        )?
        .ok_or_else(unauthenticated)?;
    if identity.starts_with("tg:") {
        Ok(id)
    } else {
        Err(Error(StatusCode::UNAUTHORIZED, RU.login_link.into()))
    }
}

pub async fn start(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    blocking(move || start_challenge(&app, &headers)).await
}

fn start_challenge(app: &App, headers: &HeaderMap) -> Result<Json<Value>> {
    let start = random_hex(16)?;
    let browser = random_hex(32)?;
    let clock = now();
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    tx.query_one("SELECT pg_advisory_xact_lock(57241802)", &[])?;
    tx.execute(
        "DELETE FROM telegram_challenges WHERE expires<=$1",
        params![clock],
    )?;
    tx.execute("DELETE FROM sessions WHERE expires<=$1", params![clock])?;
    let active: i64 = tx.query_row("SELECT count(*) FROM telegram_challenges", params![], |r| {
        r.try_get(0)
    })?;
    if active >= 1500 {
        return Err(Error(StatusCode::TOO_MANY_REQUESTS, RU.login_retry.into()));
    }
    let link = if let Some(account) = session_account(app, &mut tx, headers)? {
        tx.query_optional(
            "SELECT id FROM accounts WHERE id=$1 AND identity LIKE 'legacy:%'",
            params![account],
            |r| r.try_get::<_, String>(0),
        )?
    } else {
        None
    };
    tx.execute(
        "INSERT INTO telegram_challenges(start,browser,expires,link_account) VALUES($1,$2,$3,$4)",
        params![
            start,
            digest(app, &browser).as_slice(),
            clock + CHALLENGE_SECONDS,
            link
        ],
    )?;
    tx.commit()?;
    Ok(Json(
        json!({"challenge":browser, "url":format!("{BOT_URL}?start={start}")}),
    ))
}

#[derive(Deserialize)]
pub struct BotUpdate {
    message: Option<BotMessage>,
    callback_query: Option<BotCallback>,
}
#[derive(Deserialize)]
struct BotCallback {
    id: String,
    from: BotUser,
    data: Option<String>,
    message: Option<CallbackMessage>,
}
#[derive(Deserialize)]
struct CallbackMessage {
    message_id: i64,
    date: Option<i64>,
    chat: BotChat,
    photo: Option<Value>,
}
#[derive(Deserialize)]
struct BotMessage {
    text: Option<String>,
    from: Option<BotUser>,
    chat: BotChat,
    reply_to_message: Option<BotReplyTo>,
}
#[derive(Deserialize)]
struct BotReplyTo {
    from: Option<BotUser>,
    text: Option<String>,
}
#[derive(Deserialize)]
struct BotUser {
    id: i64,
    is_bot: bool,
    username: Option<String>,
    language_code: Option<String>,
}
#[derive(Deserialize)]
struct BotChat {
    id: i64,
    #[serde(rename = "type")]
    kind: String,
}

fn code(app: &App, start: &str, id: i64) -> String {
    let mac = digest(app, &format!("telegram:{start}:{id}"));
    let number = u64::from_be_bytes(mac[..8].try_into().unwrap());
    format!("{:06}", number % 1_000_000)
}

pub async fn webhook(
    State(app): State<App>,
    headers: HeaderMap,
    Json(update): Json<BotUpdate>,
) -> Result<Response> {
    let supplied = headers
        .get("x-telegram-bot-api-secret-token")
        .map_or(&[][..], |v| v.as_bytes());
    if !bool::from(app.webhook_secret.as_bytes().ct_eq(supplied)) {
        return Err(Error(
            StatusCode::UNAUTHORIZED,
            "Invalid Telegram webhook".into(),
        ));
    }
    let reply = handle_bot_update(app, update).await?;
    if reply.body["method"] == "sendPhoto" {
        return Ok((
            [(header::CONTENT_TYPE, telegram_menu::MULTIPART)],
            telegram_menu::photo_body(&reply.body),
        )
            .into_response());
    }
    Ok(Json(reply.body).into_response())
}

struct BotReply {
    body: Value,
    // Telegram must never receive local scheduling metadata.
    expires: Option<i64>,
}

impl BotReply {
    fn new(body: Value) -> Self {
        Self {
            body,
            expires: None,
        }
    }
}

async fn handle_bot_update(app: App, update: BotUpdate) -> Result<BotReply> {
    if let Some(callback) = update.callback_query {
        return Ok(BotReply::new(handle_bot_callback(app, callback).await.0));
    }
    blocking(move || handle_bot_message(&app, update.message)).await
}

async fn handle_bot_callback(app: App, callback: BotCallback) -> Json<Value> {
    if callback.from.is_bot || callback.from.id <= 0 {
        return Json(json!({}));
    }
    let chat = callback.from.id;
    let lang = language(callback.from.language_code.as_deref());
    let message = callback.message.filter(|m| {
        m.chat.kind == "private" && m.chat.id == chat && m.message_id > 0 && m.date != Some(0)
    });
    let token = app.telegram_token.clone().filter(|_| !app.test);
    let show_screen = message.is_some();
    let answer_id = callback.id;

    let service = app.clone();
    let data = callback.data.unwrap_or_default();
    let invite = show_screen && data == "friend:invite:0";
    let (status, screen) = blocking(move || {
        if invite {
            crate::friends::bot_home(lang, &mut *service.db()?, chat)?;
            return Ok((
                String::new(),
                Some(BotScreen::new(lang.menu_prompt, vec![])),
            ));
        }
        crate::friends::callback(lang, &service, chat, &data, show_screen)
    })
    .await
    .unwrap_or_else(|Error(code, text)| {
        let status = if code == StatusCode::BAD_REQUEST {
            text
        } else {
            lang.menu_friends_error.into()
        };
        (status, None)
    });
    if let Some(screen) = screen {
        // Deliver the screen through the webhook even when outgoing HTTPS is
        // unavailable. An independent acknowledgement clears the spinner
        // when the Bot API can be reached.
        if let Some(token) = token {
            let payload = json!({"callback_query_id":answer_id});
            tokio::task::spawn_blocking(move || {
                let result = app
                    .telegram_agent(std::time::Duration::from_secs(2))
                    .post(&format!(
                        "https://api.telegram.org/bot{token}/answerCallbackQuery"
                    ))
                    .send_json(payload);
                if result.is_err() {
                    eprintln!("Could not acknowledge Telegram callback through the Bot API");
                }
            });
        }
        let mut reply = screen.message(chat);
        if invite {
            reply["reply_markup"] =
                json!({"force_reply":true,"input_field_placeholder":lang.menu_input});
        } else if let Some(message) = message.filter(|message| message.photo.is_none()) {
            reply["method"] = "editMessageText".into();
            reply["message_id"] = message.message_id.into();
        }
        return Json(reply);
    }
    Json(json!({"method":"answerCallbackQuery","callback_query_id":answer_id,"text":status}))
}

fn bot_command(command: &str) -> &str {
    match command.split_once('@') {
        Some((base, BOT)) => base,
        _ => command,
    }
}

fn handle_bot_message(app: &App, message: Option<BotMessage>) -> Result<BotReply> {
    let Some(message) = message else {
        return Ok(BotReply::new(json!({})));
    };
    let Some(user) = message.from.filter(|u| !u.is_bot && u.id > 0) else {
        return Ok(BotReply::new(json!({})));
    };
    if message.chat.kind != "private" || message.chat.id != user.id {
        return Ok(BotReply::new(json!({})));
    }
    let lang = language(user.language_code.as_deref());
    let input = message.text.as_deref().unwrap_or("").trim();
    if !input.is_empty()
        && !input.starts_with('/')
        && message.reply_to_message.is_some_and(|reply| {
            invitation_prompt(reply.text.as_deref())
                && reply
                    .from
                    .is_some_and(|bot| bot.is_bot && bot.username.as_deref() == Some(BOT))
        })
    {
        let text = match crate::friends::command(lang, app, user.id, "/request", input) {
            Ok(text) | Err(Error(StatusCode::BAD_REQUEST, text)) => text,
            Err(error) => return Err(error),
        };
        return Ok(BotReply::new(json!({
            "method":"sendMessage", "chat_id":user.id, "text":text,
            "reply_markup":{"inline_keyboard":[
                [{"text":lang.menu_requests,"callback_data":"friend:list:1"}],
                [{"text":lang.menu_home,"callback_data":"friend:home:0"}]
            ]}
        })));
    }
    let (command, argument) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    let command = bot_command(command);
    let open_friends = command == "/start" && argument.trim() == "friends";
    if open_friends || matches!(command, "/request" | "/remove" | "/friends" | "/requests") {
        let reply = if open_friends {
            crate::friends::bot_home(lang, &mut *app.db()?, user.id)
        } else if command == "/friends" {
            crate::friends::bot_roster(lang, &mut *app.db()?, user.id, 1)
        } else if command == "/requests" {
            crate::friends::invitations(
                lang,
                &mut *app.db()?,
                user.id,
                argument.trim(),
                app.test || app.telegram_token.is_some(),
            )
        } else {
            crate::friends::command(lang, app, user.id, command, argument.trim())
                .map(|text| BotScreen::new(text, vec![]))
        };
        let screen = match reply {
            Ok(reply) => reply,
            Err(Error(StatusCode::BAD_REQUEST, text)) => BotScreen::new(text, vec![]),
            Err(error) => return Err(error),
        };
        return Ok(BotReply::new(screen.message(user.id)));
    }
    let start = argument.trim();
    if command == "/help" || command == "/start" && start.is_empty() {
        return Ok(BotReply::new(telegram_menu::welcome(
            lang,
            user.id,
            &app.telegram_chat_url,
        )));
    }
    if command != "/start" {
        return Ok(BotReply::new(json!({})));
    }
    let expires = if is_hex(start, 32) {
        app.db()?.query_optional(
            "UPDATE telegram_challenges SET telegram_id=$1
             WHERE start=$2 AND expires>$3 AND attempts<5 AND (telegram_id IS NULL OR telegram_id=$1)
             RETURNING expires",
            params![user.id, start, now()],
            |row| row.try_get(0),
        )?
    } else {
        None
    };
    let text = if expires.is_some() {
        lang.login_code(code(app, start, user.id))
    } else {
        lang.login_expired.into()
    };
    Ok(BotReply {
        body: json!({"method":"sendMessage","chat_id":user.id,"text":text,"protect_content":true}),
        expires,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    challenge: String,
    code: String,
    // Existing 0.7.4 tabs send this field before checking the build version.
    #[serde(default, rename = "check_existing")]
    _check_existing: bool,
}

pub async fn verify(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Code>,
) -> Result<Response> {
    blocking(move || verify_challenge(&app, &headers, input)).await
}

fn verify_challenge(app: &App, headers: &HeaderMap, input: Code) -> Result<Response> {
    let invalid = || Error::bad(RU.login_invalid_code);
    if !is_hex(&input.challenge, 64)
        || input.code.len() != 6
        || !input.code.bytes().all(|c| c.is_ascii_digit())
    {
        return Err(invalid());
    }
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    let clock = now();
    let proof = digest(app, &input.challenge);
    let (start, id, link): (String, Option<i64>, Option<String>) = tx
        .query_optional(
            "SELECT start,telegram_id,link_account FROM telegram_challenges
         WHERE browser=$1 AND expires>$2 AND attempts<5 FOR UPDATE",
            params![proof.as_slice(), clock],
            |r| Ok((r.try_get(0)?, r.try_get(1)?, r.try_get(2)?)),
        )?
        .ok_or_else(invalid)?;
    let id = id.ok_or_else(invalid)?;
    if !bool::from(
        code(app, &start, id)
            .as_bytes()
            .ct_eq(input.code.as_bytes()),
    ) {
        tx.execute(
            "UPDATE telegram_challenges SET attempts=attempts+1 WHERE start=$1",
            params![&start],
        )?;
        tx.commit()?;
        return Err(invalid());
    }
    if let Some(account) = &link
        && session_account(app, &mut tx, headers)?.as_ref() != Some(account)
    {
        return Err(Error(StatusCode::UNAUTHORIZED, RU.login_same_tab.into()));
    }
    let account = telegram_account(&mut tx, id, link)?;
    tx.execute(
        "DELETE FROM telegram_challenges WHERE start=$1",
        params![&start],
    )?;
    let response = new_session(app, &mut tx, headers, &account, clock)?.into_response();
    tx.commit()?;
    Ok(response)
}

fn bind_provider(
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
        return Err(Error(StatusCode::CONFLICT, RU.login_merge.into()));
    }
    Ok(())
}

fn telegram_owner(tx: &mut impl GenericClient, id: i64) -> Result<Option<String>> {
    let identity = format!("tg:{id}");
    tx.query_one(
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 1))",
        params![identity],
    )?;
    // Serialize ownership changes while allowing foreign-key checks from
    // existing sessions (gift reservations and profile notifications). Taking
    // an exclusive key lock here can deadlock with a concurrent gift insert.
    Ok(tx.query_optional(
        "SELECT id FROM accounts WHERE identity=$1 FOR NO KEY UPDATE",
        params![&identity],
        |r| r.try_get(0),
    )?)
}

fn telegram_account(tx: &mut impl GenericClient, id: i64, link: Option<String>) -> Result<String> {
    let identity = format!("tg:{id}");
    let linked = telegram_owner(tx, id)?;
    let account = if let Some(account) = link {
        if linked.as_ref().is_some_and(|other| other != &account) {
            return Err(Error(StatusCode::CONFLICT, RU.login_in_use.into()));
        }
        if linked.is_none()
            && tx.execute(
                "UPDATE accounts SET identity=$1 WHERE id=$2 AND identity LIKE 'legacy:%'",
                params![identity, account],
            )? != 1
        {
            return Err(Error(StatusCode::CONFLICT, RU.login_already_linked.into()));
        }
        account
    } else if let Some(account) = linked {
        return Ok(account);
    } else {
        let account = random_hex(16)?;
        tx.execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES($1,$2,$3)",
            params![account, identity, random_hex(6)?],
        )?;
        account
    };
    bind_provider(tx, "tg", id, &account)?;
    Ok(account)
}

fn new_session(
    app: &App,
    tx: &mut impl GenericClient,
    headers: &HeaderMap,
    account: &str,
    clock: i64,
) -> Result<(CookieHeaders, Json<Value>)> {
    let token = random_hex(32)?;
    if let Some(previous) = session_token(headers) {
        tx.execute(
            "DELETE FROM sessions WHERE digest=$1",
            params![digest(app, previous).as_slice()],
        )?;
    }
    tx.execute(
        "INSERT INTO sessions(digest,account_id,expires,provider) VALUES($1,$2,$3,'tg')",
        params![
            digest(app, &token).as_slice(),
            account,
            clock + SESSION_SECONDS
        ],
    )?;
    Ok((
        [(header::SET_COOKIE, cookie(app, &token, SESSION_SECONDS))],
        Json(json!({"signed_in":true})),
    ))
}

pub async fn me(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let token = session_token(&headers)
        .ok_or_else(unauthenticated)?
        .to_owned();
    blocking(move || {
        let profile = session_profile(&app, &token)?;
        Ok(Json(json!({
            "nickname": profile.nickname,
            "base_code": profile.base_code,
            "needs_telegram": profile.identity.starts_with("legacy:"),
            "telegram_linked": profile.identity.starts_with("tg:"),
        })))
    })
    .await
}

fn gift_status(body: &mut Value, reservation: Reservation) {
    let status = match reservation {
        Reservation::Level => {
            body["new_year_min_level"] = GIFT.min_level.into();
            "level"
        }
        Reservation::Received(amount) => {
            body["new_year_banknotes"] = amount.into();
            "received"
        }
        Reservation::Queued => "queued",
        Reservation::Expired => "expired",
    };
    body["new_year_gift"] = status.into();
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GiftLink {
    gift: String,
    base_code: String,
}

pub async fn gift(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<GiftLink>,
) -> Result<Json<Value>> {
    // JSON and the mandatory build header also protect clients without Fetch Metadata.
    if headers
        .get_all("sec-fetch-site")
        .iter()
        .any(|site| site != "same-origin")
    {
        return Err(Error(StatusCode::FORBIDDEN, RU.login_required.into()));
    }
    blocking(move || {
        let token = session_token(&headers).ok_or_else(unauthenticated)?;
        let profile = session_profile(&app, token)?;
        let mut db = app.db()?;
        let mut tx = db.transaction()?;
        let result = reserve_web_gift(&mut tx, &profile, &input, now())?;
        tx.commit()?;
        let mut body = json!({});
        gift_status(&mut body, result);
        Ok(Json(body))
    })
    .await
}

fn reserve_web_gift(
    tx: &mut postgres::Transaction<'_>,
    profile: &SessionProfile,
    input: &GiftLink,
    clock: i64,
) -> Result<Reservation> {
    // The base code from /me only detects a session switch in another tab.
    // The signed-in account alone determines the recipient.
    if !profile.identity.starts_with("tg:") || profile.base_code != input.base_code {
        return Err(unauthenticated());
    }
    if !GIFT.allow_web_link || input.gift != GIFT.start_param {
        return Ok(Reservation::Expired);
    }
    new_year::reserve(tx, &profile.id, clock)
}

#[derive(Deserialize)]
pub struct Nickname {
    nickname: String,
}

pub async fn nickname(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Nickname>,
) -> Result<Json<Value>> {
    blocking(move || set_nickname(&app, &headers, input)).await
}

fn set_nickname(app: &App, headers: &HeaderMap, input: Nickname) -> Result<Json<Value>> {
    let token = session_token(headers).ok_or_else(unauthenticated)?;
    let id = session_profile(app, token)?.id;
    let nickname = input.nickname.trim();
    if !crate::identity::valid_length(nickname) || !valid_nickname_characters(nickname) {
        return Err(Error::bad(RU.login_nickname));
    }
    app.db()?.execute(
        "INSERT INTO account_nicknames(account_id,nickname) VALUES($1,$2)
         ON CONFLICT(account_id) DO UPDATE SET nickname=excluded.nickname",
        params![id, nickname],
    )?;
    Ok(Json(json!({"nickname": nickname})))
}

// Keep in sync with the browser's Unicode Alphabetic + Number validation.
fn valid_nickname_characters(nickname: &str) -> bool {
    nickname
        .chars()
        .all(|c| c.is_alphanumeric() || [' ', '-', '_'].contains(&c))
        && nickname.chars().any(char::is_alphanumeric)
}

pub async fn logout(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<(CookieHeaders, StatusCode)> {
    blocking(move || {
        if let Some(token) = session_token(&headers) {
            app.db()?.execute(
                "DELETE FROM sessions WHERE digest=$1",
                params![digest(&app, token).as_slice()],
            )?;
        }
        Ok((
            [(header::SET_COOKIE, cookie(&app, "", 0))],
            StatusCode::NO_CONTENT,
        ))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nickname_characters_match_the_browser() {
        for name in ["सीता", "إِسلام", "А-𐐀_Ⅷ", "٢٣٤"] {
            assert!(valid_nickname_characters(name), "{name}");
        }
        for name in ["_-_", "abc!", "Def🚀", "x\u{301}x"] {
            assert!(!valid_nickname_characters(name), "{name}");
        }
    }

    #[test]
    fn public_bot_links_and_addressed_commands_share_one_identity() {
        assert_eq!(bot_command("/friends"), "/friends");
        assert_eq!(bot_command(&format!("/friends@{BOT}")), "/friends");
        assert_eq!(bot_command("/friends@other"), "/friends@other");
        let chat = "https://t.me/custom_chat";
        let menu = telegram_menu::welcome(language(Some("en")), 7, chat);
        let buttons = &menu["reply_markup"]["inline_keyboard"];
        assert_eq!(
            buttons[0][0]["url"],
            format!("{BOT_URL}/warzone?mode=fullscreen")
        );
        assert_eq!(buttons[2][0]["url"], chat);
    }

    #[test]
    fn unsupported_credentials_cannot_select_another_browser_session() {
        let mut headers = HeaderMap::new();
        let cookie = "b".repeat(64);
        headers.insert(
            header::COOKIE,
            format!("{COOKIE}={cookie}").parse().unwrap(),
        );
        assert_eq!(session_token(&headers), Some(cookie.as_str()));
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer stale"),
        );
        assert_eq!(session_token(&headers), None);
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn telegram_can_claim_a_legacy_base_but_never_merge_two_accounts() {
        let mut db = crate::db::test_database();
        let mut tx = db.transaction().unwrap();
        let first = telegram_account(&mut tx, 123, None).unwrap();
        tx.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES('other','legacy:55','other-code')",
        )
        .unwrap();
        assert!(telegram_account(&mut tx, 123, Some("other".into())).is_err());
        assert_eq!(
            telegram_account(&mut tx, 456, Some("other".into())).unwrap(),
            "other"
        );
        assert_eq!(telegram_account(&mut tx, 456, None).unwrap(), "other");
        assert_eq!(telegram_account(&mut tx, 123, None).unwrap(), first);
        assert!(bind_provider(&mut tx, "tg", 456, &first).is_err());
        assert!(bind_provider(&mut tx, "tg", 999, "other").is_err());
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
            3
        );
    }
}
