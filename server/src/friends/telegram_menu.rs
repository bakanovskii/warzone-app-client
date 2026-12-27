use super::{
    ACCEPTED, BotScreen, INVITATIONS_PER_PAGE, PENDING, button, invitations, lock_pair, sender,
};
use crate::telegram::Lang;
use crate::{App, Error, Result, db::QueryRows, params};
use postgres::GenericClient;
use serde_json::Value;

fn own_card_button(lang: Lang, page: u32) -> Value {
    button(lang.menu_my_code, "self", page)
}

pub(crate) fn bot_home(
    lang: Lang,
    db: &mut impl GenericClient,
    telegram: i64,
) -> Result<BotScreen> {
    let me = sender(lang, db, telegram)?;
    Ok(BotScreen::new(
        lang.menu_you(me.name),
        vec![
            vec![own_card_button(lang, 0)],
            vec![button(lang.menu_add, "invite", 0)],
            vec![
                button(lang.menu_roster, "roster", 1),
                button(lang.menu_requests, "list", 1),
            ],
        ],
    ))
}

pub(crate) fn bot_roster(
    lang: Lang,
    db: &mut impl GenericClient,
    telegram: i64,
    page: u32,
) -> Result<BotScreen> {
    let me = sender(lang, db, telegram)?;
    let limit = INVITATIONS_PER_PAGE as i64;
    let offset = i64::from(page - 1) * limit;
    let rows = db.query_rows(
        "SELECT f.id,coalesce(n.nickname,$4::text || substr(a.base_code,1,4))
         FROM friendships f
         JOIN accounts a ON a.id=CASE WHEN f.requester=$1 THEN f.recipient ELSE f.requester END
         LEFT JOIN account_nicknames n ON n.account_id=a.id
         WHERE f.status=1 AND (f.requester=$1 OR f.recipient=$1)
         ORDER BY lower(coalesce(n.nickname,a.base_code)),a.base_code LIMIT $2 OFFSET $3",
        params![me.id, limit + 1, offset, lang.menu_commander],
        |r| Ok((r.try_get::<_, i64>(0)?, r.try_get::<_, String>(1)?)),
    )?;
    let text = match (rows.is_empty(), page) {
        (true, 1) => lang.menu_empty.into(),
        (true, _) => lang.menu_empty_page.into(),
        (false, _) => lang.menu_you(me.name),
    };
    let mut keyboard = vec![vec![own_card_button(lang, page)]];
    for (id, name) in rows.iter().take(INVITATIONS_PER_PAGE) {
        keyboard.push(vec![button(name, "manage", id)]);
    }
    let mut navigation = Vec::new();
    if page > 1 {
        navigation.push(button(lang.menu_back, "roster", page - 1));
    }
    if rows.len() > INVITATIONS_PER_PAGE {
        navigation.push(button(lang.menu_next, "roster", page + 1));
    }
    if !navigation.is_empty() {
        keyboard.push(navigation);
    }
    keyboard.push(vec![button(lang.menu_home, "home", 0)]);
    Ok(BotScreen::new(text, keyboard))
}

fn own_card(
    lang: Lang,
    db: &mut impl GenericClient,
    telegram: i64,
    page: u32,
) -> Result<BotScreen> {
    let me = sender(lang, db, telegram)?;
    let back = if page == 0 {
        button(lang.menu_home, "home", 0)
    } else {
        button(lang.menu_list, "roster", page)
    };
    Ok(BotScreen::card(
        lang,
        lang.menu_you(me.name),
        me.code,
        vec![vec![back]],
    ))
}

fn manage(lang: Lang, db: &mut impl GenericClient, telegram: i64, id: i64) -> Result<BotScreen> {
    let me = sender(lang, db, telegram)?;
    let Some((name, code)) = db.query_optional(
        "SELECT coalesce(n.nickname,$3::text || substr(a.base_code,1,4)),a.base_code
         FROM friendships f
         JOIN accounts a ON a.id=CASE WHEN f.requester=$1 THEN f.recipient ELSE f.requester END
         LEFT JOIN account_nicknames n ON n.account_id=a.id
         WHERE f.id=$2 AND f.status=1 AND (f.requester=$1 OR f.recipient=$1)",
        params![me.id, id, lang.menu_commander],
        |r| Ok((r.try_get::<_, String>(0)?, r.try_get::<_, String>(1)?)),
    )?
    else {
        return bot_roster(lang, db, telegram, 1);
    };
    Ok(BotScreen::card(
        lang,
        name,
        code,
        vec![
            vec![button(lang.menu_remove, "remove", id)],
            vec![button(lang.menu_list, "roster", 1)],
        ],
    ))
}

fn remove(
    lang: Lang,
    db: &mut postgres::Transaction<'_>,
    telegram: i64,
    id: i64,
    status: i16,
) -> Result<bool> {
    let me = sender(lang, db, telegram)?;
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

pub(super) fn screen(
    lang: Lang,
    app: &App,
    telegram: i64,
    action: &str,
    value: &str,
) -> Result<BotScreen> {
    let mut db = app.db()?;
    match action {
        "home" => return bot_home(lang, &mut *db, telegram),
        "self" => {
            let page = value
                .parse::<u32>()
                .map_err(|_| Error::bad(lang.menu_card_error))?;
            return own_card(lang, &mut *db, telegram, page);
        }
        "roster" => {
            let page = value
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| Error::bad(lang.menu_page_error))?;
            return bot_roster(lang, &mut *db, telegram, page);
        }
        _ => {}
    }
    let id = value
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| Error::bad(lang.menu_action_error))?;
    if action == "manage" {
        return manage(lang, &mut *db, telegram, id);
    }
    let mut tx = db.transaction()?;
    let status = if action == "withdraw" {
        PENDING
    } else {
        ACCEPTED
    };
    let changed = remove(lang, &mut tx, telegram, id, status)?;
    tx.commit()?;
    let (result, screen) = if status == PENDING {
        let result = if changed {
            lang.invites_cancelled
        } else {
            lang.invites_handled
        };
        (result, invitations(lang, &mut *db, telegram, "", true)?)
    } else {
        let result = if changed {
            lang.menu_removed
        } else {
            lang.menu_already_removed
        };
        (result, bot_roster(lang, &mut *db, telegram, 1)?)
    };
    Ok(screen.with_notice(result))
}
