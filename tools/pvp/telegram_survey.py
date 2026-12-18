#!/usr/bin/env python3
"""Preview local questions, then publish selected anonymous Telegram polls explicitly."""

import argparse
import getpass
import json
import os
import re
import sys
import time
from http.client import HTTPException
from pathlib import Path
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

HERE = Path(__file__).resolve().parent
RECEIPTS = HERE.parents[1] / ".local" / "telegram-surveys"


def load_survey(path, only):
    survey = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(survey, dict) or set(survey) != {"campaign", "polls"}:
        raise ValueError("Ожидаются поля campaign и polls")
    name = survey["campaign"]
    if not isinstance(name, str) or not re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", name):
        raise ValueError("Недопустимый идентификатор campaign")
    if not isinstance(survey["polls"], list) or not survey["polls"]:
        raise ValueError("Список polls пуст или неверен")
    polls = {}
    for p in survey["polls"]:
        if not isinstance(p, dict) or p.keys() - {"id", "question", "options", "multiple"}:
            raise ValueError("Неизвестный формат вопроса")
        key = p.get("id")
        if type(key) is not int or key < 1 or key in polls:
            raise ValueError("Каждому вопросу нужен уникальный положительный целый id")
        q = p.get("question")
        options = p.get("options")
        if not isinstance(q, str) or not 1 <= len(q.strip()) <= 300:
            raise ValueError(f"Вопрос {key} должен содержать от 1 до 300 символов")
        if (
            not isinstance(options, list)
            or not 2 <= len(options) <= 12
            or not all(isinstance(s, str) and 1 <= len(s.strip()) <= 100 for s in options)
        ):
            raise ValueError(f"Для вопроса {key} нужно 2–12 вариантов длиной 1–100 символов")
        if len({s.strip().casefold() for s in options}) != len(options):
            raise ValueError(f"В вопросе {key} есть одинаковые ответы")
        if not isinstance(p.get("multiple", False), bool):
            raise ValueError(f"Вопрос {key} требует true или false для multiple")
        polls[key] = dict(
            question=q.strip(),
            options=[{"text": s.strip()} for s in options],
            type="regular",
            is_anonymous=True,
            allows_multiple_answers=p.get("multiple", False),
        )
    if only is not None:
        ids = [int(x) for x in only.split(",")]
        if not set(ids) <= polls.keys() or len(set(ids)) != len(ids):
            raise ValueError("В --only указан неизвестный или повторный номер")
        polls = {i: polls[i] for i in ids}
    return name, polls


class Rejected(Exception):
    """The API explicitly confirmed that the request was rejected."""


def api(token, method, data):
    request = Request(
        f"https://api.telegram.org/bot{token}/{method}",
        data=json.dumps(data).encode(),
        headers={"Content-Type": "application/json"},
    )
    try:
        try:
            with urlopen(request, timeout=20) as response:
                reply = json.load(response)
        except HTTPError as error:
            with error:
                reply = json.load(error)
    except (OSError, URLError, HTTPException, ValueError):
        raise SystemExit(
            f"Нет надёжного ответа Telegram на {method}. Проверьте чат перед повтором."
        ) from None
    if isinstance(reply, dict) and reply.get("ok") is False:
        reason = str(reply.get("description", "Отказ Telegram")).replace(token, "***")
        raise Rejected(f"{method} — {reason}")
    if not isinstance(reply, dict) or not isinstance(reply.get("result"), dict):
        raise SystemExit("Неизвестный ответ Telegram. Проверьте чат.")
    return reply["result"]


def publish(token, chat, topic, name, polls, root=RECEIPTS):
    target = api(token, "getChat", {"chat_id": chat})
    cid = target["id"]
    directory = root / name / f"{cid}_{topic or 0}"
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    print(f"Чат {target.get('title', cid)} ({cid})", flush=True)
    sent = False
    for key, poll in polls.items():
        path = directory / f"{key}.json"
        data = dict(poll, chat_id=cid, disable_notification=True)
        if topic:
            data["message_thread_id"] = topic
        if path.exists():
            receipt = json.loads(path.read_text())
            if receipt.get("payload") != data or "message_id" not in receipt:
                raise SystemExit(f"Проверьте чат и запись {path}. Повторная отправка остановлена.")
            print(f"№{key} уже опубликован, пропускаю")
            continue
        if sent:
            time.sleep(3.2)
        # Reserve this question before posting. No blind retries on a lost response.
        record = {"payload": data}
        with path.open("x", encoding="utf-8") as file:
            json.dump(record, file, ensure_ascii=False)
        try:
            message = api(token, "sendPoll", data)
        except Rejected:
            path.unlink()
            raise
        record.update(message_id=message["message_id"], poll_id=message["poll"]["id"])
        temp = path.with_suffix(".tmp")
        temp.write_text(json.dumps(record, ensure_ascii=False), encoding="utf-8")
        temp.replace(path)
        print(f"№{key} отправлен, сообщение {record['message_id']}", flush=True)
        sent = True


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--file", type=Path, default=HERE / "survey.json", help="файл вопросов")
    parser.add_argument("--only", help="номера через запятую, например 1,3,6")
    parser.add_argument("--chat", help="@имя_канала или числовой ID чата")
    parser.add_argument("--topic", type=int, help="номер темы форума")
    parser.add_argument("--send", action="store_true", help="опубликовать выбранные вопросы")
    args = parser.parse_args()
    try:
        name, polls = load_survey(args.file, args.only)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(f"{name} · анонимные опросы · {len(polls)}")
    for key, p in polls.items():
        mode = "несколько ответов" if p["allows_multiple_answers"] else "один ответ"
        print(f"\n{key}. {p['question']} ({mode})")
        for option in p["options"]:
            print("  •", option["text"])
    if not args.send:
        print("\nПредпросмотр. Ничего не отправлено.")
        return
    if not args.chat or not re.fullmatch(r"@[A-Za-z0-9_]+|-?[1-9][0-9]*", args.chat):
        parser.error("Укажите --chat @username либо --chat -1001234567890")
    if args.topic is not None and args.topic <= 0:
        parser.error("Укажите положительный номер темы")
    token = os.environ.get("WARZONE_TELEGRAM_BOT_TOKEN")
    if not token and sys.stdin.isatty():
        token = getpass.getpass("Токен Telegram-бота (ввод скрыт) ").strip()
    if not token or not re.fullmatch(r"[0-9]+:[a-zA-Z0-9_-]+", token):
        parser.error("Нужен токен бота или переменная WARZONE_TELEGRAM_BOT_TOKEN")
    try:
        publish(token, args.chat, args.topic, name, polls)
    except (Rejected, OSError, ValueError) as error:
        raise SystemExit(str(error)) from None


if __name__ == "__main__":
    main()
