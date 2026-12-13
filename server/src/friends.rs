use crate::{App, Error, Result, db::QueryRows, now, params};
use postgres::GenericClient;
use serde_json::{Value, json};
use std::time::Duration;
use warzone_app_client::online::Friend;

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
    fn telegram(&self) -> Result<i64> {
        telegram_id(&self.identity).ok_or_else(|| Error::bad("Игрок ещё не привязал Telegram"))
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
    coalesce(n.nickname,'Командир ' || substr(a.base_code,1,4)),a.base_code
    FROM accounts a LEFT JOIN account_nicknames n ON n.account_id=a.id";
fn player_row(row: &postgres::Row) -> std::result::Result<Player, postgres::Error> {
    Ok(Player {
        id: row.try_get(0)?,
        identity: row.try_get(1)?,
        name: row.try_get(2)?,
        code: row.try_get(3)?,
    })
}

fn sender(db: &mut impl GenericClient, telegram: i64) -> Result<Player> {
    db.query_optional(
        &format!("{PLAYER} WHERE a.identity=$1"),
        params![format!("tg:{telegram}")],
        player_row,
    )?
    .ok_or_else(|| Error::bad("Сначала войди в мультиплеер Warzone через Telegram"))
}

fn target(db: &mut impl GenericClient, text: &str) -> Result<Player> {
    if !(2..=18).contains(&text.chars().count()) {
        return Err(Error::bad("Укажи игровой ник или код базы"));
    }
    if let Some(player) = db.query_optional(
        &format!("{PLAYER} WHERE a.base_code=$1 AND a.identity LIKE 'tg:%'"),
        params![text.to_ascii_lowercase()],
        player_row,
    )? {
        return Ok(player);
    }
    let mut matching = db.query_rows(
        &format!("{PLAYER} WHERE lower(n.nickname)=lower($1) AND a.identity LIKE 'tg:%' LIMIT 2"),
        params![text],
        player_row,
    )?;
    match matching.len() {
        0 => Err(Error::bad("Игрок с таким ником или кодом не найден")),
        1 => Ok(matching.pop().unwrap()),
        _ => Err(Error::bad(
            "Есть несколько игроков с этим ником. Попроси у друга код базы из меню «Друзья».",
        )),
    }
}

pub fn list(db: &mut impl GenericClient, account: &str, seed: &str) -> Result<Vec<Friend>> {
    Ok(db.query_rows(
        "SELECT a.base_code,coalesce(n.nickname,'Командир ' || substr(a.base_code,1,4)),
                coalesce(g.base_level,1),coalesce(g.base_honor,0),g.account_id IS NOT NULL
           FROM friendships f
           JOIN accounts a ON a.id=CASE WHEN f.requester=$1 THEN f.recipient ELSE f.requester END
           LEFT JOIN account_nicknames n ON n.account_id=a.id
           LEFT JOIN game_profiles g ON g.account_id=a.id AND g.scene_seed=$2
          WHERE f.status=1 AND (f.requester=$1 OR f.recipient=$1)
          ORDER BY lower(coalesce(n.nickname,a.base_code)),a.base_code",
        params![account, seed],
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
) -> Result<warzone_app_client::online::FriendList> {
    let own_code = db.query_row(
        "SELECT base_code FROM accounts WHERE id=$1",
        params![account],
        |r| r.try_get(0),
    )?;
    Ok(warzone_app_client::online::FriendList {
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

    fn card(text: String, code: String, mut keyboard: Vec<Vec<Value>>) -> Self {
        keyboard.insert(
            0,
            vec![json!({"text":"Скопировать код базы","copy_text":{"text":code}})],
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

fn decision_buttons(request: i64, suffix: &str) -> Vec<Value> {
    vec![
        json!({"text":format!("Принять{suffix}"),"style":"success","callback_data":format!("friend:accept:{request}")}),
        json!({"text":format!("Отклонить{suffix}"),"style":"danger","callback_data":format!("friend:decline:{request}")}),
    ]
}

fn invitation_buttons(request: i64, page: u32) -> Vec<Vec<Value>> {
    vec![
        decision_buttons(request, ""),
        vec![list_button("← К приглашениям", page)],
    ]
}

pub fn invitations(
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
            .ok_or_else(|| Error::bad("Укажи номер страницы. Например, /requests 2."))?
    };
    let me = sender(db, telegram)?;
    let limit = INVITATIONS_PER_PAGE as i64;
    let offset = i64::from(page - 1) * limit;
    let rows = db.query_rows(
        "SELECT f.id,f.recipient=$1,coalesce(n.nickname,'Командир ' || substr(a.base_code,1,4))
         FROM friendships f
         JOIN accounts a ON a.id=CASE WHEN f.requester=$1 THEN f.recipient ELSE f.requester END
         LEFT JOIN account_nicknames n ON n.account_id=a.id
         WHERE f.status=0 AND f.changed>=$2 AND (f.recipient=$1 OR f.requester=$1)
         ORDER BY (f.recipient=$1) DESC,f.changed DESC,f.id DESC
         LIMIT $3 OFFSET $4",
        params![me.id, now() - REQUEST_LIFETIME, limit + 1, offset],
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
            "Ожидающих приглашений в друзья нет."
        } else {
            "На этой странице больше нет приглашений."
        };
        let mut buttons = if page > 1 && can_open {
            vec![vec![list_button("Первая страница", 1)]]
        } else {
            vec![]
        };
        if can_open {
            buttons.push(vec![button("← К друзьям", "home", 0)]);
        }
        return Ok(BotScreen::new(text, buttons));
    }
    let mut text = "Приглашения в друзья".to_owned();
    let mut keyboard = Vec::new();
    let visible = &rows[..rows.len().min(INVITATIONS_PER_PAGE)];
    let incoming_count = visible.iter().filter(|row| row.1).count();
    if incoming_count > 0 {
        write!(text, "\n\nВходящие ({incoming_count})").unwrap();
        for (index, (id, _, name)) in visible[..incoming_count].iter().enumerate() {
            if !can_open {
                let number = index + 1;
                write!(text, "\n{number}. {name}").unwrap();
                keyboard.push(decision_buttons(*id, &format!(" {number}")));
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
        write!(text, "\n\nИсходящие ({})", visible.len() - incoming_count).unwrap();
        for (id, _, name) in &visible[incoming_count..] {
            if can_open {
                keyboard.push(vec![button(
                    &format!("{name} (исходящее)"),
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
            write!(
                text,
                "\n\nСледующая страница — /requests {}",
                page.saturating_add(1)
            )
            .unwrap();
        }
        return Ok(BotScreen::new(text, keyboard));
    }
    let mut navigation = Vec::new();
    if page > 1 {
        navigation.push(list_button("← Назад", page - 1));
    }
    if more {
        navigation.push(list_button("Дальше →", page.saturating_add(1)));
    }
    if !navigation.is_empty() {
        keyboard.push(navigation);
    }
    keyboard.push(vec![button("← К друзьям", "home", 0)]);
    Ok(BotScreen::new(text, keyboard))
}

fn invitation(db: &mut impl GenericClient, telegram: i64, choice: &str) -> Result<BotScreen> {
    let (id, page) = choice
        .split_once(':')
        .ok_or_else(|| Error::bad("Открой список «Приглашения»"))?;
    let (id, page) = id
        .parse::<i64>()
        .ok()
        .zip(page.parse::<u32>().ok())
        .filter(|(id, page)| *id > 0 && *page > 0)
        .ok_or_else(|| Error::bad("Открой список «Приглашения»"))?;
    let me = sender(db, telegram)?;
    let other = db.query_optional(
        "SELECT coalesce(n.nickname,'Командир ' || substr(a.base_code,1,4)),a.base_code,f.requester=$2
         FROM friendships f
         JOIN accounts a ON a.id=CASE WHEN f.requester=$2 THEN f.recipient ELSE f.requester END
         LEFT JOIN account_nicknames n ON n.account_id=a.id
         WHERE f.id=$1 AND (f.recipient=$2 OR f.requester=$2) AND f.status=0 AND f.changed>=$3",
        params![id, me.id, now() - REQUEST_LIFETIME],
        |r| Ok((r.try_get::<_, String>(0)?, r.try_get::<_, String>(1)?, r.try_get::<_, bool>(2)?)),
    )?;
    if let Some((name, code, outgoing)) = other {
        let (text, keyboard) = if outgoing {
            (
                format!("Приглашение для {name}"),
                vec![
                    vec![button("Отменить приглашение", "withdraw", id)],
                    vec![list_button("← К приглашениям", page)],
                ],
            )
        } else {
            (
                format!("{name} приглашает тебя в друзья."),
                invitation_buttons(id, page),
            )
        };
        Ok(BotScreen::card(text, code, keyboard))
    } else {
        Ok(invitations(db, telegram, "", true)?
            .with_notice("Приглашение уже обработано или истекло."))
    }
}

pub fn command(app: &App, telegram: i64, command: &str, argument: &str) -> Result<String> {
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    let me = sender(&mut tx, telegram)?;
    let other = target(&mut tx, argument)?;
    if me.id == other.id {
        return Err(Error::bad("Выбери другого игрока"));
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
            format!("{} удалён из друзей или исходящих запросов.", other.name)
        } else {
            "Такой дружбы или исходящего запроса нет.".into()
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
            (ACCEPTED, _) => "Вы уже друзья.",
            (PENDING, true) => "Запрос уже отправлен. Проверь его в разделе «Приглашения».",
            (PENDING, false) => {
                "Этот игрок уже отправил тебе запрос. Ответь ему в разделе «Приглашения»."
            }
            _ => "Запрос уже был отклонён. Повтори позже.",
        }
        .into());
    }
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM friendships WHERE requester=$1 AND status=0 AND changed>=$2",
        params![&me.id, clock - REQUEST_LIFETIME],
        |r| r.try_get(0),
    )?;
    if count >= 20 {
        return Err(Error::bad("Слишком много запросов ждут ответа"));
    }
    let id: i64 = tx.query_row(
        "INSERT INTO friendships(requester,recipient,changed) VALUES($1,$2,$3) RETURNING id",
        params![&me.id, &other.id, clock],
        |r| r.try_get(0),
    )?;
    enqueue(
        &mut tx,
        Some(id),
        other.telegram()?,
        &format!("{} хочет добавить тебя в друзья в Warzone.", me.name),
    )?;
    tx.commit()?;
    app.friend_notifications_ready.notify_one();
    Ok(format!("Приглашение для {} отправлено.", other.name))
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

fn decide(app: &App, telegram: i64, id: i64, status: i16) -> Result<String> {
    let mut db = app.db()?;
    let mut tx = db.transaction()?;
    tx.batch_execute("SET LOCAL lock_timeout = '2s'")?;
    let me = sender(&mut tx, telegram)?;
    let clock = now();
    let Some(requester) = tx.query_optional(
        "UPDATE friendships SET status=$1,changed=$2
         WHERE id=$3 AND recipient=$4 AND status=0 AND changed>=$5 RETURNING requester",
        params![status, clock, id, &me.id, clock - REQUEST_LIFETIME],
        |r| r.try_get::<_, String>(0),
    )?
    else {
        return Ok("Запрос уже обработан или недоступен".into());
    };
    let other = tx.query_row(
        &format!("{PLAYER} WHERE a.id=$1"),
        params![requester],
        player_row,
    )?;
    let text = if status == ACCEPTED {
        format!("{} принял запрос. Теперь вы друзья в Warzone.", me.name)
    } else {
        format!("{} отклонил запрос в друзья.", me.name)
    };
    if let Ok(chat) = other.telegram() {
        enqueue(&mut tx, None, chat, &text)?;
    }
    tx.commit()?;
    app.friend_notifications_ready.notify_one();
    Ok(if status == ACCEPTED {
        format!("{} теперь у тебя в друзьях.", other.name)
    } else {
        format!("Приглашение отклонено. Игрок — {}.", other.name)
    })
}

pub fn callback(
    app: &App,
    telegram: i64,
    data: &str,
    show_screen: bool,
) -> Result<(String, Option<BotScreen>)> {
    let (action, value) = data
        .strip_prefix("friend:")
        .and_then(|s| s.split_once(':'))
        .ok_or_else(|| Error::bad("Неизвестное действие"))?;
    match action {
        "home" | "roster" | "self" | "manage" | "remove" | "withdraw" if show_screen => {
            let screen = telegram_menu::screen(app, telegram, action, value)?;
            Ok(("Друзья обновлены".into(), Some(screen)))
        }
        "list" | "open" if show_screen => {
            let mut db = app.db()?;
            let screen = if action == "list" {
                invitations(&mut *db, telegram, value, true)?
            } else {
                invitation(&mut *db, telegram, value)?
            };
            Ok(("Приглашения обновлены".into(), Some(screen)))
        }
        "list" | "open" => Ok(("Открой «Друзья» и выбери «Приглашения»".into(), None)),
        "accept" | "decline" => {
            let id = value
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .ok_or_else(|| Error::bad("Приглашение недоступно"))?;
            let status = if action == "accept" {
                ACCEPTED
            } else {
                DECLINED
            };
            let text = decide(app, telegram, id, status)?;
            let screen = if show_screen {
                app.db()
                    .and_then(|mut db| invitations(&mut *db, telegram, "", true))
                    .ok()
                    .map(|screen| screen.with_notice(&text))
            } else {
                None
            };
            Ok((text, screen))
        }
        _ => Err(Error::bad("Неизвестное действие")),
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
            enqueue(
                &mut tx,
                None,
                chat,
                "Уведомление не доставлено. Приглашение сохранено в разделе «Друзья» → «Приглашения».",
            )?;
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
        payload["reply_markup"] = json!({"inline_keyboard":invitation_buttons(request, 1)});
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
    fn card_base_code_uses_telegram_utf16_offsets() {
        let card = BotScreen::card("Друг 🦊".into(), "5eb6676aec72".into(), vec![]).message(1001);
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

        let incoming = invitations(&mut db, 1002, "", true).unwrap();
        assert!(incoming.text.contains("Входящие (1)"));
        assert!(!incoming.text.contains("Вера"));
        assert!(!incoming.text.contains("alice-code"));
        assert_eq!(incoming.keyboard[0][0]["text"], "Алиса");
        assert_eq!(
            incoming.keyboard[0][0]["callback_data"],
            format!("friend:open:{request}:1")
        );
        let detail = invitation(&mut db, 1002, &format!("{request}:1")).unwrap();
        assert!(detail.text.contains("Алиса приглашает тебя в друзья."));
        assert_eq!(detail.base_code.as_deref(), Some("alice-code"));
        assert_eq!(detail.keyboard[1][0]["style"], "success");
        assert_eq!(detail.keyboard[1][1]["style"], "danger");
        let other = invitation(&mut db, 1003, &format!("{request}:1")).unwrap();
        assert!(!other.text.contains("Алиса"));
        assert!(other.base_code.is_none());
        let fallback = invitations(&mut db, 1002, "", false).unwrap();
        assert!(fallback.text.ends_with("1. Алиса"));
        assert_eq!(fallback.keyboard, vec![decision_buttons(request, " 1")]);
        let outgoing = invitations(&mut db, 1001, "", true).unwrap();
        assert!(outgoing.text.contains("Исходящие (1)"));
        assert!(!outgoing.text.contains("boris-code"));
        assert_eq!(outgoing.keyboard[0][0]["text"], "Борис (исходящее)");
        let detail = invitation(&mut db, 1001, &format!("{request}:1")).unwrap();
        assert_eq!(detail.base_code.as_deref(), Some("boris-code"));
        assert_eq!(
            detail.keyboard[1][0]["callback_data"],
            format!("friend:withdraw:{request}")
        );
        assert!(
            invitations(&mut db, 1003, "", true)
                .unwrap()
                .text
                .contains("нет")
        );

        db.execute(
            "UPDATE friendships SET status=1 WHERE id=$1",
            params![request],
        )
        .unwrap();
        let roster = bot_roster(&mut db, 1001, 1).unwrap();
        assert_eq!(roster.text, "Алиса (Вы)");
        assert_eq!(roster.keyboard[0][0]["text"], "Мой код базы");
        let home = telegram_menu::bot_home(&mut db, 1001).unwrap();
        assert_eq!(home.text, "Алиса (Вы)");
        assert_eq!(home.keyboard[0][0]["callback_data"], "friend:self:0");
        assert_eq!(roster.keyboard[1][0]["text"], "Борис");
        assert!(roster.base_code.is_none());
    }
}
