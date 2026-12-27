use crate::telegram::{Lang, RU};
use crate::{App, Error, Result, db::QueryRows, now, params};
use postgres::GenericClient;
use serde_json::{Value, json};
use std::time::Duration;
use warzone_shared::online::{Friend, valid_friend_code};

mod telegram_menu;
pub(crate) use telegram_menu::{bot_home, bot_roster};

const PENDING: i16 = 0;
const ACCEPTED: i16 = 1;
const DECLINED: i16 = 2;
const REQUEST_LIFETIME: i64 = 7 * 86400;
const INVITATIONS_PER_PAGE: usize = 10;

struct Player {
    id: String,
    identity: String,
    name: String,
    code: String,
}

impl Player {
    fn telegram(&self, lang: Lang) -> Result<i64> {
        telegram_id(&self.identity).ok_or_else(|| Error::bad(lang.friend_unlinked))
    }
}

fn telegram_id(identity: &str) -> Option<i64> {
    identity
        .strip_prefix("tg:")?
        .parse()
        .ok()
        .filter(|id| *id > 0)
}

const PLAYER: &str = "SELECT a.id,a.identity,
    coalesce(n.nickname,$2::text || substr(a.base_code,1,4)),a.base_code
    FROM accounts a LEFT JOIN account_nicknames n ON n.account_id=a.id";
fn player_row(row: &postgres::Row) -> std::result::Result<Player, postgres::Error> {
    Ok(Player {
        id: row.try_get(0)?,
        identity: row.try_get(1)?,
        name: row.try_get(2)?,
        code: row.try_get(3)?,
    })
}

fn sender(lang: Lang, db: &mut impl GenericClient, telegram: i64) -> Result<Player> {
    db.query_optional(
        &format!("{PLAYER} WHERE a.identity=$1"),
        params![format!("tg:{telegram}"), lang.menu_commander],
        player_row,
    )?
    .ok_or_else(|| Error::bad(lang.friend_login))
}

fn target(lang: Lang, db: &mut impl GenericClient, text: &str) -> Result<Player> {
    let is_code = valid_friend_code(text);
    if is_code
        && let Some(player) = db.query_optional(
            &format!("{PLAYER} WHERE a.base_code=$1 AND a.identity LIKE 'tg:%'"),
            params![text.to_ascii_lowercase(), lang.menu_commander],
            player_row,
        )?
    {
        return Ok(player);
    }
    if !crate::identity::valid_length(text) {
        return Err(Error::bad(if is_code {
            lang.friend_not_found
        } else {
            lang.friend_identify
        }));
    }
    let mut matching = db.query_rows(
        &format!("{PLAYER} WHERE lower(n.nickname)=lower($1) AND a.identity LIKE 'tg:%' LIMIT 2"),
        params![text, lang.menu_commander],
        player_row,
    )?;
    match matching.len() {
        0 => Err(Error::bad(lang.friend_not_found)),
        1 => Ok(matching.pop().unwrap()),
        _ => Err(Error::bad(lang.friend_duplicate)),
    }
}

pub fn list(db: &mut impl GenericClient, account: &str, seed: &str) -> Result<Vec<Friend>> {
    Ok(db.query_rows(
        "SELECT a.base_code,coalesce(n.nickname,$3::text || substr(a.base_code,1,4)),
                coalesce(g.base_level,1),coalesce(g.base_honor,0),g.account_id IS NOT NULL
           FROM friendships f
           JOIN accounts a ON a.id=CASE WHEN f.requester=$1 THEN f.recipient ELSE f.requester END
           LEFT JOIN account_nicknames n ON n.account_id=a.id
           LEFT JOIN game_profiles g ON g.account_id=a.id AND g.scene_seed=$2
          WHERE f.status=1 AND (f.requester=$1 OR f.recipient=$1)
          ORDER BY lower(coalesce(n.nickname,a.base_code)),a.base_code",
        params![account, seed, RU.menu_commander],
        |r| {
            Ok(Friend {
                base_code: r.try_get(0)?,
                name: r.try_get(1)?,
                level: r.try_get(2)?,
                honor: r.try_get(3)?,
                can_visit: r.try_get(4)?,
            })
        },
    )?)
}

pub fn game_list(
    db: &mut impl GenericClient,
    account: &str,
    seed: &str,
) -> Result<warzone_shared::online::FriendList> {
    let own_code = db.query_row(
        "SELECT base_code FROM accounts WHERE id=$1",
        params![account],
        |r| r.try_get(0),
    )?;
    Ok(warzone_shared::online::FriendList {
        own_code,
        players: list(db, account, seed)?,
    })
}

pub struct BotScreen {
    text: String,
    keyboard: Vec<Vec<Value>>,
    base_code: Option<String>,
}

impl BotScreen {
    pub fn new(text: impl Into<String>, keyboard: Vec<Vec<Value>>) -> Self {
        Self {
            text: text.into(),
            keyboard,
            base_code: None,
        }
    }

    fn card(lang: Lang, text: String, code: String, mut keyboard: Vec<Vec<Value>>) -> Self {
        keyboard.insert(
            0,
            vec![json!({"text":lang.menu_copy,"copy_text":{"text":code}})],
        );
        Self {
            text,
            keyboard,
            base_code: Some(code),
        }
    }

    fn with_notice(mut self, notice: &str) -> Self {
        self.text = format!("{notice}\n\n{}", self.text);
        self
    }

    pub fn message(self, chat: i64) -> Value {
        let mut reply = json!({"method":"sendMessage","chat_id":chat});
        if let Some(code) = self.base_code {
            let prefix = format!("{}\n", self.text);
            reply["text"] = format!("{prefix}{code}").into();
            reply["entities"] = json!([{
                "type":"code",
                "offset":prefix.encode_utf16().count(),
                "length":code.encode_utf16().count()
            }]);
        } else {
            reply["text"] = self.text.into();
        }
        if !self.keyboard.is_empty() {
            reply["reply_markup"] = json!({"inline_keyboard":self.keyboard});
        }
        reply
    }
}

fn button(text: &str, action: &str, value: impl std::fmt::Display) -> Value {
    json!({"text":text,"callback_data":format!("friend:{action}:{value}")})
}

fn list_button(text: &str, page: u32) -> Value {
    button(text, "list", page)
}

fn decision_buttons(lang: Lang, request: i64, suffix: &str) -> Vec<Value> {
    vec![
        json!({"text":lang.invites_accept(suffix),"style":"success","callback_data":format!("friend:accept:{request}")}),
        json!({"text":lang.invites_decline(suffix),"style":"danger","callback_data":format!("friend:decline:{request}")}),
    ]
}

fn invitation_buttons(lang: Lang, request: i64, page: u32) -> Vec<Vec<Value>> {
    vec![
        decision_buttons(lang, request, ""),
        vec![list_button(lang.invites_back, page)],
    ]
}

pub fn invitations(
    lang: Lang,
    db: &mut impl GenericClient,
    telegram: i64,
    argument: &str,
    can_open: bool,
) -> Result<BotScreen> {
    use std::fmt::Write;

    let page = if argument.is_empty() {
        1
    } else {
        argument
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| Error::bad(lang.invites_page_hint))?
    };
    let me = sender(lang, db, telegram)?;
    let limit = INVITATIONS_PER_PAGE as i64;
    let offset = i64::from(page - 1) * limit;
    let rows = db.query_rows(
        "SELECT f.id,f.recipient=$1,coalesce(n.nickname,$5::text || substr(a.base_code,1,4))
         FROM friendships f
         JOIN accounts a ON a.id=CASE WHEN f.requester=$1 THEN f.recipient ELSE f.requester END
         LEFT JOIN account_nicknames n ON n.account_id=a.id
         WHERE f.status=0 AND f.changed>=$2 AND (f.recipient=$1 OR f.requester=$1)
         ORDER BY (f.recipient=$1) DESC,f.changed DESC,f.id DESC
         LIMIT $3 OFFSET $4",
        params![
            me.id,
            now() - REQUEST_LIFETIME,
            limit + 1,
            offset,
            lang.menu_commander
        ],
        |r| {
            Ok((
                r.try_get::<_, i64>(0)?,
                r.try_get::<_, bool>(1)?,
                r.try_get::<_, String>(2)?,
            ))
        },
    )?;
    if rows.is_empty() {
        let text = if page == 1 {
            lang.invites_empty
        } else {
            lang.invites_empty_page
        };
        let mut buttons = if page > 1 && can_open {
            vec![vec![list_button(lang.invites_first, 1)]]
        } else {
            vec![]
        };
        if can_open {
            buttons.push(vec![button(lang.menu_home, "home", 0)]);
        }
        return Ok(BotScreen::new(text, buttons));
    }
    let mut text = lang.invites_title.to_owned();
    let mut keyboard = Vec::new();
    let visible = &rows[..rows.len().min(INVITATIONS_PER_PAGE)];
    let incoming_count = visible.iter().filter(|row| row.1).count();
    if incoming_count > 0 {
        write!(text, "\n\n{}", lang.invites_incoming(incoming_count)).unwrap();
        for (index, (id, _, name)) in visible[..incoming_count].iter().enumerate() {
            if !can_open {
                let number = index + 1;
                write!(text, "\n{number}. {name}").unwrap();
                keyboard.push(decision_buttons(lang, *id, &format!(" {number}")));
                continue;
            }
            let duplicate = visible
                .iter()
                .any(|row| row.0 != *id && row.1 && row.2 == *name);
            let label = if duplicate {
                format!("{name} ({})", index + 1)
            } else {
                name.clone()
            };
            keyboard.push(vec![json!({
                "text":label,
                "callback_data":format!("friend:open:{id}:{page}")
            })]);
        }
    }
    if incoming_count < visible.len() {
        write!(
            text,
            "\n\n{}",
            lang.invites_outgoing(visible.len() - incoming_count)
        )
        .unwrap();
        for (id, _, name) in &visible[incoming_count..] {
            if can_open {
                keyboard.push(vec![button(
                    &lang.invites_outgoing_name(name),
                    "open",
                    format!("{id}:{page}"),
                )]);
            } else {
                write!(text, "\n{name}").unwrap();
            }
        }
    }
    let more = rows.len() > INVITATIONS_PER_PAGE;
    if !can_open {
        if more {
            write!(text, "\n\n{}", lang.invites_next(page.saturating_add(1))).unwrap();
        }
        return Ok(BotScreen::new(text, keyboard));
    }
    let mut navigation = Vec::new();
    if page > 1 {
        navigation.push(list_button(lang.menu_back, page - 1));
    }
    if more {
        navigation.push(list_button(lang.menu_next, page.saturating_add(1)));
    }
    if !navigation.is_empty() {
        keyboard.push(navigation);
    }
    keyboard.push(vec![button(lang.menu_home, "home", 0)]);
    Ok(BotScreen::new(text, keyboard))
}

fn invitation(
    lang: Lang,
    db: &mut impl GenericClient,
    telegram: i64,
    choice: &str,
) -> Result<BotScreen> {
    let (id, page) = choice
        .split_once(':')
        .ok_or_else(|| Error::bad(lang.invites_open))?;
    let (id, page) = id
        .parse::<i64>()
        .ok()
        .zip(page.parse::<u32>().ok())
        .filter(|(id, page)| *id > 0 && *page > 0)
        .ok_or_else(|| Error::bad(lang.invites_open))?;
    let me = sender(lang, db, telegram)?;
    let other = db.query_optional(
        "SELECT coalesce(n.nickname,$4::text || substr(a.base_code,1,4)),a.base_code,f.requester=$2
         FROM friendships f
         JOIN accounts a ON a.id=CASE WHEN f.requester=$2 THEN f.recipient ELSE f.requester END
         LEFT JOIN account_nicknames n ON n.account_id=a.id
         WHERE f.id=$1 AND (f.recipient=$2 OR f.requester=$2) AND f.status=0 AND f.changed>=$3",
        params![id, me.id, now() - REQUEST_LIFETIME, lang.menu_commander],
        |r| {
            Ok((
                r.try_get::<_, String>(0)?,
                r.try_get::<_, String>(1)?,
                r.try_get::<_, bool>(2)?,
            ))
        },
    )?;
    if let Some((name, code, outgoing)) = other {
        let (text, keyboard) = if outgoing {
            (
                lang.invites_for_player(name),
                vec![
                    vec![button(lang.invites_withdraw, "withdraw", id)],
                    vec![list_button(lang.invites_back, page)],
                ],
            )
        } else {
            (
                lang.invites_received(name),
                invitation_buttons(lang, id, page),
            )
        };
        Ok(BotScreen::card(lang, text, code, keyboard))
    } else {
        Ok(invitations(lang, db, telegram, "", true)?.with_notice(lang.invites_expired))
    }
}

pub fn command(
    lang: Lang,
    app: &App,
    telegram: i64,
    command: &str,
    argument: &str,
) -> Result<String> {
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    let me = sender(lang, &mut tx, telegram)?;
    let other = target(lang, &mut tx, argument)?;
    if me.id == other.id {
        return Err(Error::bad(lang.friend_self_request));
    }

    let ids = lock_pair(&mut tx, &me.id, &other.id)?;
    let pair = "LEAST(requester,recipient)=$1 AND GREATEST(requester,recipient)=$2";
    let clock = now();
    if command == "/remove" {
        let removed = tx.execute(
            &format!(
                "DELETE FROM friendships WHERE {pair} AND (status=1 OR (status=0 AND requester=$3))"
            ),
            params![ids[0], ids[1], &me.id],
        )?;
        tx.commit()?;
        return Ok(if removed == 1 {
            lang.friend_removed(other.name)
        } else {
            lang.friend_missing.into()
        });
    }
    tx.execute(
        &format!(
            "DELETE FROM friendships WHERE {pair} AND
            ((status=2 AND changed<$3) OR (status=0 AND changed<$4))"
        ),
        params![ids[0], ids[1], clock - 86400, clock - REQUEST_LIFETIME],
    )?;
    if let Some((status, outgoing)) = tx.query_optional(
        &format!("SELECT status,requester=$3 FROM friendships WHERE {pair}"),
        params![ids[0], ids[1], &me.id],
        |r| Ok((r.try_get::<_, i16>(0)?, r.try_get::<_, bool>(1)?)),
    )? {
        return Ok(match (status, outgoing) {
            (ACCEPTED, _) => lang.friend_already,
            (PENDING, true) => lang.friend_pending,
            (PENDING, false) => lang.friend_incoming,
            _ => lang.friend_declined,
        }
        .into());
    }
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM friendships WHERE requester=$1 AND status=0 AND changed>=$2",
        params![&me.id, clock - REQUEST_LIFETIME],
        |r| r.try_get(0),
    )?;
    if count >= 20 {
        return Err(Error::bad(lang.friend_limit));
    }
    let id: i64 = tx.query_row(
        "INSERT INTO friendships(requester,recipient,changed) VALUES($1,$2,$3) RETURNING id",
        params![&me.id, &other.id, clock],
        |r| r.try_get(0),
    )?;
    enqueue(
        &mut tx,
        Some(id),
        other.telegram(lang)?,
        &RU.friend_request(me.name),
    )?;
    tx.commit()?;
    app.friend_notifications_ready.notify_one();
    Ok(lang.friend_sent(other.name))
}

fn lock_pair<'a>(
    db: &mut postgres::Transaction<'_>,
    first: &'a str,
    second: &'a str,
) -> Result<[&'a str; 2]> {
    // All changes to a pair acquire the account locks in the same order as raids.
    let mut ids = [first, second];
    ids.sort_unstable();
    for id in ids {
        crate::db::lock_account(db, id)?;
    }
    Ok(ids)
}

fn decide(lang: Lang, app: &App, telegram: i64, id: i64, status: i16) -> Result<String> {
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    tx.batch_execute("SET LOCAL lock_timeout = '2s'")?;
    let me = sender(lang, &mut tx, telegram)?;
    let clock = now();
    let Some(requester) = tx.query_optional(
        "UPDATE friendships SET status=$1,changed=$2
         WHERE id=$3 AND recipient=$4 AND status=0 AND changed>=$5 RETURNING requester",
        params![status, clock, id, &me.id, clock - REQUEST_LIFETIME],
        |r| r.try_get::<_, String>(0),
    )?
    else {
        return Ok(lang.friend_closed.into());
    };
    let other = tx.query_row(
        &format!("{PLAYER} WHERE a.id=$1"),
        params![requester, lang.menu_commander],
        player_row,
    )?;
    let text = if status == ACCEPTED {
        RU.friend_accepted(me.name)
    } else {
        RU.friend_rejected(me.name)
    };
    if let Ok(chat) = other.telegram(lang) {
        enqueue(&mut tx, None, chat, &text)?;
    }
    tx.commit()?;
    app.friend_notifications_ready.notify_one();
    Ok(if status == ACCEPTED {
        lang.friend_added(other.name)
    } else {
        lang.friend_rejection(other.name)
    })
}

pub fn callback(
    lang: Lang,
    app: &App,
    telegram: i64,
    data: &str,
    show_screen: bool,
) -> Result<(String, Option<BotScreen>)> {
    let (action, value) = data
        .strip_prefix("friend:")
        .and_then(|s| s.split_once(':'))
        .ok_or_else(|| Error::bad(lang.menu_unknown_action))?;
    match action {
        "home" | "roster" | "self" | "manage" | "remove" | "withdraw" if show_screen => {
            let screen = telegram_menu::screen(lang, app, telegram, action, value)?;
            Ok((lang.menu_updated.into(), Some(screen)))
        }
        "list" | "open" if show_screen => {
            let mut db = app.db()?;
            let screen = if action == "list" {
                invitations(lang, &mut *db, telegram, value, true)?
            } else {
                invitation(lang, &mut *db, telegram, value)?
            };
            Ok((lang.invites_updated.into(), Some(screen)))
        }
        "list" | "open" => Ok((lang.invites_show.into(), None)),
        "accept" | "decline" => {
            let id = value
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .ok_or_else(|| Error::bad(lang.invites_unavailable))?;
            let status = if action == "accept" {
                ACCEPTED
            } else {
                DECLINED
            };
            let text = decide(lang, app, telegram, id, status)?;
            let screen = if show_screen {
                app.db()
                    .and_then(|mut db| invitations(lang, &mut *db, telegram, "", true))
                    .ok()
                    .map(|screen| screen.with_notice(&text))
            } else {
                None
            };
            Ok((text, screen))
        }
        _ => Err(Error::bad(lang.menu_unknown_action)),
    }
}

fn enqueue(db: &mut impl GenericClient, request: Option<i64>, chat: i64, text: &str) -> Result<()> {
    db.execute(
        "INSERT INTO friend_notifications(request_id,chat,text,next_attempt) VALUES($1,$2,$3,$4)",
        params![request, chat, text, now()],
    )?;
    Ok(())
}

fn finish_delivery(
    db: &mut postgres::Client,
    id: i64,
    undelivered_request: Option<i64>,
) -> Result<()> {
    let mut tx = db.transaction()?;
    let removed = tx.execute("DELETE FROM friend_notifications WHERE id=$1", params![id])?;
    if removed == 1
        && let Some(request) = undelivered_request
    {
        let requester = tx.query_optional(
            "SELECT a.identity FROM friendships f JOIN accounts a ON a.id=f.requester
             WHERE f.id=$1 AND f.status=0 AND f.changed>=$2",
            params![request, now() - REQUEST_LIFETIME],
            |r| r.try_get::<_, String>(0),
        )?;
        if let Some(chat) = requester.as_deref().and_then(telegram_id) {
            enqueue(&mut tx, None, chat, RU.friend_delivery_error)?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn deliver(app: &App, agent: &ureq::Agent, token: &str) -> Result<bool> {
    let mut db = app.db()?;
    let clock = now();
    let Some((id, request, chat, text, attempts)) = db.query_optional(
        "UPDATE friend_notifications SET next_attempt=$1,attempts=attempts+1
         WHERE id=(SELECT id FROM friend_notifications WHERE next_attempt<=$2
                   ORDER BY next_attempt,id LIMIT 1 FOR UPDATE SKIP LOCKED)
         RETURNING id,request_id,chat,text,attempts",
        params![clock + 30, clock],
        |r| {
            Ok((
                r.try_get::<_, i64>(0)?,
                r.try_get::<_, Option<i64>>(1)?,
                r.try_get::<_, i64>(2)?,
                r.try_get::<_, String>(3)?,
                r.try_get::<_, i32>(4)?,
            ))
        },
    )?
    else {
        return Ok(false);
    };
    let mut payload = json!({"chat_id":chat,"text":text});
    if let Some(request) = request {
        if db
            .query_optional(
                "SELECT id FROM friendships WHERE id=$1 AND status=0 AND changed>=$2",
                params![request, clock - REQUEST_LIFETIME],
                |r| r.try_get::<_, i64>(0),
            )?
            .is_none()
        {
            db.execute("DELETE FROM friend_notifications WHERE id=$1", params![id])?;
            return Ok(true);
        }
        payload["reply_markup"] = json!({"inline_keyboard":invitation_buttons(RU, request, 1)});
    }
    drop(db);
    let reply = agent
        .post(&format!("https://api.telegram.org/bot{token}/sendMessage"))
        .send_json(payload);
    let delivered = matches!(&reply, Ok(response) if response.status()==200);
    let permanent = matches!(&reply, Err(ureq::Error::Status(400 | 403, _)));
    let mut db = app.db()?;
    if delivered || permanent || attempts >= 12 {
        finish_delivery(&mut db, id, request.filter(|_| !delivered))?;
    } else {
        let retry_after = match reply {
            Err(ureq::Error::Status(429, response)) => response
                .into_json::<Value>()
                .ok()
                .and_then(|v| v["parameters"]["retry_after"].as_i64())
                .unwrap_or(30)
                .clamp(1, 3600),
            _ => 5 * i64::from(attempts).pow(2),
        };
        db.execute(
            "UPDATE friend_notifications SET next_attempt=$1 WHERE id=$2",
            params![now() + retry_after, id],
        )?;
    }
    Ok(true)
}

pub fn start_delivery(app: &App) {
    let Some(token) = app.telegram_token.clone().filter(|_| !app.test) else {
        if !app.test {
            eprintln!("Set WARZONE_TELEGRAM_BOT_TOKEN to deliver friend notifications");
        }
        return;
    };
    let app = app.clone();
    tokio::spawn(async move {
        let agent = app.telegram_agent(Duration::from_secs(5));
        loop {
            let service = app.clone();
            let agent = agent.clone();
            let token = token.clone();
            match crate::blocking(move || deliver(&service, &agent, &token)).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(_) => eprintln!("Friend notification queue unavailable"),
            }
            tokio::select! {
                _ = app.friend_notifications_ready.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn friend_lookup_prefers_codes_and_falls_back_to_nicknames() {
        let mut db = crate::db::test_database();
        db.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES
                ('alice','tg:1001','5eb6676aec72'),('boris','tg:1002','boris-code'),
                ('vera','tg:1003','abcd');
             INSERT INTO account_nicknames VALUES
                ('alice','Боевая база'),('boris','5eb6676aec72'),('vera','pilot_1');",
        )
        .unwrap();
        for (text, id) in [
            ("5EB6676AEC72", "alice"),
            ("BORIS-CODE", "boris"),
            ("abcd", "vera"),
            ("Боевая база", "alice"),
            ("pilot_1", "vera"),
        ] {
            assert_eq!(target(RU, &mut db, text).unwrap().id, id, "{text}");
        }
    }

    #[test]
    fn card_base_code_uses_telegram_utf16_offsets() {
        let card =
            BotScreen::card(RU, "Друг 🦊".into(), "5eb6676aec72".into(), vec![]).message(1001);
        assert_eq!(card["text"], "Друг 🦊\n5eb6676aec72");
        assert_eq!(
            card["entities"],
            json!([{"type":"code","offset":8,"length":12}])
        );
        assert_eq!(
            card["reply_markup"]["inline_keyboard"][0][0]["copy_text"]["text"],
            "5eb6676aec72"
        );
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for PostgreSQL tests"]
    fn failed_push_keeps_the_invitation_available_to_its_recipient() {
        let mut db = crate::db::test_database();
        db.batch_execute(
            "INSERT INTO accounts(id,identity,base_code) VALUES
                ('alice','tg:1001','alice-code'),('boris','tg:1002','boris-code'),
                ('vera','tg:1003','vera-code');
             INSERT INTO account_nicknames VALUES ('alice','Алиса'),('boris','Борис'),('vera','Вера');",
        )
        .unwrap();
        let clock = now();
        let request: i64 = db
            .query_row(
                "INSERT INTO friendships(requester,recipient,changed) VALUES('alice','boris',$1)
             RETURNING id",
                params![clock],
                |r| r.try_get(0),
            )
            .unwrap();
        db.execute(
            "INSERT INTO friendships(requester,recipient,changed) VALUES('boris','vera',$1)",
            params![clock - REQUEST_LIFETIME - 1],
        )
        .unwrap();
        enqueue(&mut db, Some(request), 1002, "Запрос от Алисы").unwrap();
        let push_id: i64 = db
            .query_one("SELECT id FROM friend_notifications", &[])
            .unwrap()
            .get(0);

        finish_delivery(&mut db, push_id, Some(request)).unwrap();
        finish_delivery(&mut db, push_id, Some(request)).unwrap();
        let row = db
            .query_one("SELECT chat,request_id,text FROM friend_notifications", &[])
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), 1001);
        assert_eq!(row.get::<_, Option<i64>>(1), None);
        assert!(row.get::<_, String>(2).contains("Приглашение сохранено"));

        let incoming = invitations(RU, &mut db, 1002, "", true).unwrap();
        assert!(incoming.text.contains("Входящие (1)"));
        assert!(!incoming.text.contains("Вера"));
        assert!(!incoming.text.contains("alice-code"));
        assert_eq!(incoming.keyboard[0][0]["text"], "Алиса");
        assert_eq!(
            incoming.keyboard[0][0]["callback_data"],
            format!("friend:open:{request}:1")
        );
        let detail = invitation(RU, &mut db, 1002, &format!("{request}:1")).unwrap();
        assert!(detail.text.contains("Алиса приглашает тебя в друзья."));
        assert_eq!(detail.base_code.as_deref(), Some("alice-code"));
        assert_eq!(detail.keyboard[1][0]["style"], "success");
        assert_eq!(detail.keyboard[1][1]["style"], "danger");
        let other = invitation(RU, &mut db, 1003, &format!("{request}:1")).unwrap();
        assert!(!other.text.contains("Алиса"));
        assert!(other.base_code.is_none());
        let fallback = invitations(RU, &mut db, 1002, "", false).unwrap();
        assert!(fallback.text.ends_with("1. Алиса"));
        assert_eq!(fallback.keyboard, vec![decision_buttons(RU, request, " 1")]);
        let outgoing = invitations(RU, &mut db, 1001, "", true).unwrap();
        assert!(outgoing.text.contains("Исходящие (1)"));
        assert!(!outgoing.text.contains("boris-code"));
        assert_eq!(outgoing.keyboard[0][0]["text"], "Борис (исходящее)");
        let detail = invitation(RU, &mut db, 1001, &format!("{request}:1")).unwrap();
        assert_eq!(detail.base_code.as_deref(), Some("boris-code"));
        assert_eq!(
            detail.keyboard[1][0]["callback_data"],
            format!("friend:withdraw:{request}")
        );
        assert!(
            invitations(RU, &mut db, 1003, "", true)
                .unwrap()
                .text
                .contains("нет")
        );

        db.execute(
            "UPDATE friendships SET status=1 WHERE id=$1",
            params![request],
        )
        .unwrap();
        let roster = bot_roster(RU, &mut db, 1001, 1).unwrap();
        assert_eq!(roster.text, "Алиса (Вы)");
        assert_eq!(roster.keyboard[0][0]["text"], "Мой код базы");
        let home = telegram_menu::bot_home(RU, &mut db, 1001).unwrap();
        assert_eq!(home.text, "Алиса (Вы)");
        assert_eq!(home.keyboard[0][0]["callback_data"], "friend:self:0");
        assert_eq!(roster.keyboard[1][0]["text"], "Борис");
        assert!(roster.base_code.is_none());
    }
}
