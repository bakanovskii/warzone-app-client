//! Private Telegram menus and prompts. Language never affects command routing,
//! account identifiers, authentication or callback tokens.
pub(crate) type Lang = &'static TelegramText;
include!(concat!(env!("OUT_DIR"), "/telegram.rs"));

pub(crate) fn language(code: Option<&str>) -> Lang {
    match code.and_then(|s| s.split(['-', '_']).next()) {
        Some(s) if s.eq_ignore_ascii_case("en") => EN,
        Some(s) if s.eq_ignore_ascii_case("zh") => ZH,
        _ => RU,
    }
}

// A Telegram user may switch languages between opening a prompt and replying.
pub(crate) fn invitation_prompt(text: Option<&str>) -> bool {
    [RU, EN, ZH]
        .iter()
        .any(|lang| text == Some(lang.menu_prompt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_localizes_user_copy_and_keeps_reply_prompts_recognizable() {
        assert_eq!(language(None).menu_play, "ИГРАТЬ");
        assert_eq!(language(Some("en-US")).menu_play, "PLAY");
        assert_eq!(language(Some("zh_Hans")).menu_play, "开始游戏");
        assert_eq!(language(Some("de")).menu_play, RU.menu_play);
        for lang in [RU, EN, ZH] {
            assert!(invitation_prompt(Some(lang.menu_prompt)));
            assert!(lang.login_code("012345").contains("012345"));
            assert!(lang.menu_you("fox").contains("fox"));
        }
        assert!(!invitation_prompt(None));
        assert!(!invitation_prompt(Some("unrelated")));
    }
}
