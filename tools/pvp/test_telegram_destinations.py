"""Exercise the Telegram operator checks without a server or network access."""

import os
import sys
import unittest
from unittest.mock import patch

import pvp_smoke
import telegram_webhook
from identity.telegram_links import TelegramLinks


class TelegramDestinationsTest(unittest.TestCase):
    def test_smoke_checks_the_configured_challenge_destination(self):
        links = TelegramLinks("try_bot", "try_chat")
        start = "a" * 32
        url = f"{links.bot_url}?start={start}"
        with (
            patch.object(pvp_smoke, "telegram_links", return_value=links),
            patch.object(pvp_smoke, "request", return_value={"text": "123456"}) as request,
        ):
            for other in (url.replace("try_bot", "other_bot"), url.replace("t.me", "example.org")):
                with self.assertRaises(SystemExit):
                    pvp_smoke.telegram_code("local", other, "echo")
            request.assert_not_called()
            self.assertEqual(pvp_smoke.telegram_code("local", url, "echo"), "123456")
            self.assertEqual(request.call_args.args[2]["message"]["text"], "/start " + start)

    def test_wrong_bot_stops_before_changing_webhook(self):
        links = TelegramLinks("try_bot", "try_chat")
        env = {
            "WARZONE_TELEGRAM_BOT_TOKEN": "0:fixture",
            "WARZONE_TELEGRAM_WEBHOOK_SECRET": "x" * 32,
        }
        with (
            patch.object(sys, "argv", ["webhook", "https://example.org"]),
            patch.dict(os.environ, env, clear=True),
            patch.object(telegram_webhook, "telegram_links", return_value=links),
            patch.object(telegram_webhook, "call", return_value={"username": "other_bot"}) as api,
            self.assertRaisesRegex(SystemExit, "different bot"),
        ):
            telegram_webhook.main()
        api.assert_called_once_with("0:fixture", "getMe", {})
