use crate::telegram::Lang;
use serde_json::{Value, json};
use std::io::Write;
use warzone_shared::telegram_links::BOT_URL;

const START_PHOTO: &[u8] = include_bytes!("../../assets/telegram-start.jpg");
const BOUNDARY: &str = "warzone-telegram-start-2dc41ab7798e4a95";
pub(super) const MULTIPART: &str =
    "multipart/form-data; boundary=warzone-telegram-start-2dc41ab7798e4a95";

pub(super) fn welcome(lang: Lang, chat: i64, chat_url: &str) -> Value {
    json!({
        "method": "sendPhoto",
        "chat_id": chat,
        "reply_markup": {"inline_keyboard": [
            [{"text": lang.menu_play, "url": format!("{BOT_URL}/warzone?mode=fullscreen")}],
            [{"text": lang.menu_website, "url": "https://warzone.debops.ru/"}],
            [
                {"text": lang.menu_chat, "url": chat_url},
                {"text": lang.menu_friends, "callback_data": "friend:home:0"}
            ]
        ]}
    })
}

pub(super) fn photo_body(payload: &Value) -> Vec<u8> {
    let mut body = Vec::with_capacity(START_PHOTO.len() + 1024);
    for (name, value) in payload.as_object().unwrap() {
        write!(
            body,
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{}\r\n",
            value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned)
        )
        .unwrap();
    }
    write!(
        body,
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"warzone.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"
    )
    .unwrap();
    body.extend_from_slice(START_PHOTO);
    write!(body, "\r\n--{BOUNDARY}--\r\n").unwrap();
    body
}
