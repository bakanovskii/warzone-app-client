#!/usr/bin/env python3
"""Register the Warzone Telegram webhook with the official Bot API."""

import argparse
import json
import os
import re
from urllib.error import URLError
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

COMMANDS = [
    {"command": "requests", "description": "Входящие и исходящие приглашения"},
    {"command": "friends", "description": "Друзья и код твоей базы"},
    {"command": "request", "description": "Пригласить по игровому нику или коду базы"},
    {"command": "remove", "description": "Удалить друга или отменить приглашение"},
    {"command": "help", "description": "Как войти в игру и пользоваться ботом"},
]


def call(token, method, data):
    request = Request(
        f"https://api.telegram.org/bot{token}/{method}",
        data=json.dumps(data).encode(),
        headers={"Content-Type": "application/json"},
    )
    try:
        with urlopen(request, timeout=15) as response:
            reply = json.load(response)
    except (URLError, OSError, ValueError):
        raise SystemExit(
            f"Telegram Bot API request failed ({method}). Check the token and network."
        ) from None
    if not reply.get("ok"):
        raise SystemExit(f"Telegram rejected {method}.")
    return reply["result"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("origin", help="public HTTPS origin, for example https://game.example.org")
    args = parser.parse_args()
    origin = args.origin.rstrip("/")
    url = urlsplit(origin)
    if (
        url.scheme != "https"
        or not url.hostname
        or url.username
        or url.password
        or url.path
        or url.query
        or url.fragment
    ):
        parser.error("Use the site's public HTTPS origin without a path.")
    token = os.environ.get("WARZONE_TELEGRAM_BOT_TOKEN", "")
    secret = os.environ.get("WARZONE_TELEGRAM_WEBHOOK_SECRET", "")
    if not re.fullmatch(r"[0-9]+:[A-Za-z0-9_-]+", token):
        parser.error("Set WARZONE_TELEGRAM_BOT_TOKEN in the server environment.")
    if not re.fullmatch(r"[A-Za-z0-9_-]{32,256}", secret):
        parser.error("Set WARZONE_TELEGRAM_WEBHOOK_SECRET in the server environment.")
    if call(token, "getMe", {}).get("username", "").lower() != "warzone_login_bot":
        raise SystemExit("The token belongs to a different bot.")
    hook = origin + "/api/pvp/telegram/webhook"
    updates = ["message", "callback_query"]
    if (
        call(
            token,
            "setWebhook",
            {"url": hook, "secret_token": secret, "allowed_updates": updates},
        )
        is not True
    ):
        raise SystemExit("Telegram did not register the webhook.")
    info = call(token, "getWebhookInfo", {})
    if info.get("url") != hook or not set(updates).issubset(info.get("allowed_updates", [])):
        raise SystemExit("Telegram did not subscribe the webhook to button callbacks.")
    if (
        call(token, "setMyCommands", {"scope": {"type": "all_private_chats"}, "commands": COMMANDS})
        is not True
    ):
        raise SystemExit("Telegram did not register the private chat commands.")
    print(f"@warzone_login_bot webhook: {hook}")
    print("Личные чаты: /requests, /friends, /request, /remove, /help")


if __name__ == "__main__":
    main()
