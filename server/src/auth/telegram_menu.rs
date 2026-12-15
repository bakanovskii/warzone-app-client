use super::BOT;
use serde_json::{Value, json};
use std::io::Write;

const START_PHOTO: &[u8] = include_bytes!("../../assets/telegram-start.jpg");
const BOUNDARY: &str = "warzone-telegram-start-2dc41ab7798e4a95";
pub(super) const MULTIPART: &str =
    "multipart/form-data; boundary=warzone-telegram-start-2dc41ab7798e4a95";
pub(super) const INVITE_PROMPT: &str = "Ответь на это сообщение игровым ником или кодом базы.";

pub(super) fn welcome(chat: i64, chat_url: &str) -> Value {
    json!({
        "method": "sendPhoto",
        "chat_id": chat,
        "reply_markup": {"inline_keyboard": [
            [{"text": "ИГРАТЬ", "url": format!("https://t.me/{BOT}/warzone?mode=fullscreen")}],
            [{"text": "ИГРАТЬ НА САЙТЕ", "url": "https://warzone.debops.ru/"}],
            [
                {"text": "ЧАТ ИГРЫ", "url": chat_url},
                {"text": "ДРУЗЬЯ", "callback_data": "friend:home:0"}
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
