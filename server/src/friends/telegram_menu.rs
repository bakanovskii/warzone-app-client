use super::{
    ACCEPTED, BotScreen, INVITATIONS_PER_PAGE, PENDING, button, invitations, lock_pair, sender,
};
use crate::{App, Error, Result, db::QueryRows, params};
use postgres::GenericClient;
use serde_json::Value;

fn own_card_button(page: u32) -> Value {
    button("Мой код базы", "self", page)
}

pub(crate) fn bot_home(db: &mut impl GenericClient, telegram: i64) -> Result<BotScreen> {
    let me = sender(db, telegram)?;
    Ok(BotScreen::new(
        format!("{} (Вы)", me.name),
        vec![
            vec![own_card_button(0)],
            vec![button("Добавить друга", "invite", 0)],
            vec![
                button("Список друзей", "roster", 1),
                button("Приглашения", "list", 1),
            ],
        ],
    ))
}

pub(crate) fn bot_roster(
    db: &mut impl GenericClient,
    telegram: i64,
    page: u32,
) -> Result<BotScreen> {
    let me = sender(db, telegram)?;
    let limit = INVITATIONS_PER_PAGE as i64;
    let offset = i64::from(page - 1) * limit;
    let rows = db.query_rows(
        "SELECT f.id,coalesce(n.nickname,'Командир ' || substr(a.base_code,1,4))
         FROM friendships f
         JOIN accounts a ON a.id=CASE WHEN f.requester=$1 THEN f.recipient ELSE f.requester END
         LEFT JOIN account_nicknames n ON n.account_id=a.id
         WHERE f.status=1 AND (f.requester=$1 OR f.recipient=$1)
         ORDER BY lower(coalesce(n.nickname,a.base_code)),a.base_code LIMIT $2 OFFSET $3",
        params![me.id, limit + 1, offset],
        |r| Ok((r.try_get::<_, i64>(0)?, r.try_get::<_, String>(1)?)),
    )?;
    let text = match (rows.is_empty(), page) {
        (true, 1) => "Друзей пока нет.".into(),
        (true, _) => "На этой странице больше нет друзей.".into(),
        (false, _) => format!("{} (Вы)", me.name),
    };
    let mut keyboard = vec![vec![own_card_button(page)]];
    for (id, name) in rows.iter().take(INVITATIONS_PER_PAGE) {
        keyboard.push(vec![button(name, "manage", id)]);
    }
    let mut navigation = Vec::new();
    if page > 1 {
        navigation.push(button("← Назад", "roster", page - 1));
    }
    if rows.len() > INVITATIONS_PER_PAGE {
        navigation.push(button("Дальше →", "roster", page + 1));
    }
    if !navigation.is_empty() {
        keyboard.push(navigation);
    }
    keyboard.push(vec![button("← К друзьям", "home", 0)]);
    Ok(BotScreen::new(text, keyboard))
}

fn own_card(db: &mut impl GenericClient, telegram: i64, page: u32) -> Result<BotScreen> {
    let me = sender(db, telegram)?;
    let back = if page == 0 {
        button("← К друзьям", "home", 0)
    } else {
        button("← К списку друзей", "roster", page)
    };
    Ok(BotScreen::card(
        format!("{} (Вы)", me.name),
        me.code,
        vec![vec![back]],
    ))
}

fn manage(db: &mut impl GenericClient, telegram: i64, id: i64) -> Result<BotScreen> {
    let me = sender(db, telegram)?;
    let Some((name, code)) = db.query_optional(
        "SELECT coalesce(n.nickname,'Командир ' || substr(a.base_code,1,4)),a.base_code
         FROM friendships f
         JOIN accounts a ON a.id=CASE WHEN f.requester=$1 THEN f.recipient ELSE f.requester END
         LEFT JOIN account_nicknames n ON n.account_id=a.id
         WHERE f.id=$2 AND f.status=1 AND (f.requester=$1 OR f.recipient=$1)",
        params![me.id, id],
        |r| Ok((r.try_get::<_, String>(0)?, r.try_get::<_, String>(1)?)),
    )?
    else {
        return bot_roster(db, telegram, 1);
    };
    Ok(BotScreen::card(
        name,
        code,
        vec![
            vec![button("Удалить из друзей", "remove", id)],
            vec![button("← К списку друзей", "roster", 1)],
        ],
    ))
}

fn remove(db: &mut postgres::Transaction<'_>, telegram: i64, id: i64, status: i16) -> Result<bool> {
    let me = sender(db, telegram)?;
    let Some((requester, recipient)) = db.query_optional(
        "SELECT requester,recipient FROM friendships
         WHERE id=$1 AND status=$2 AND (requester=$3 OR (status=1 AND recipient=$3))",
        params![id, status, &me.id],
        |r| Ok((r.try_get::<_, String>(0)?, r.try_get::<_, String>(1)?)),
    )?
    else {
        return Ok(false);
    };
    lock_pair(db, &requester, &recipient)?;
    Ok(db.execute(
        "DELETE FROM friendships WHERE id=$1 AND status=$2",
        params![id, status],
    )? == 1)
}

pub(super) fn screen(app: &App, telegram: i64, action: &str, value: &str) -> Result<BotScreen> {
    let mut db = app.db()?;
    match action {
        "home" => return bot_home(&mut *db, telegram),
        "self" => {
            let page = value
                .parse::<u32>()
                .map_err(|_| Error::bad("Карточка недоступна"))?;
            return own_card(&mut *db, telegram, page);
        }
        "roster" => {
            let page = value
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| Error::bad("Страница недоступна"))?;
            return bot_roster(&mut *db, telegram, page);
        }
        _ => {}
    }
    let id = value
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| Error::bad("Действие недоступно"))?;
    if action == "manage" {
        return manage(&mut *db, telegram, id);
    }
    let mut tx = db.transaction()?;
    let status = if action == "withdraw" {
        PENDING
    } else {
        ACCEPTED
    };
    let changed = remove(&mut tx, telegram, id, status)?;
    tx.commit()?;
    let (result, screen) = if status == PENDING {
        let result = if changed {
            "Приглашение отменено."
        } else {
            "Приглашение уже обработано."
        };
        (result, invitations(&mut *db, telegram, "", true)?)
    } else {
        let result = if changed {
            "Друг удалён."
        } else {
            "Этот игрок уже удалён."
        };
        (result, bot_roster(&mut *db, telegram, 1)?)
    };
    Ok(screen.with_notice(result))
}
