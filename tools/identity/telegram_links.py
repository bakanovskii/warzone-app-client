"""Resolve the public Telegram destinations used by the game, web page and bot."""

import argparse
import re
import sys
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "balance"))
from reader import read

ROOT = Path(__file__).resolve().parents[2] / "config"


@dataclass(frozen=True)
class TelegramLinks:
    bot_username: str
    community_username: str

    @property
    def bot_url(self):
        return "https://t.me/" + self.bot_username

    @property
    def community_url(self):
        return "https://t.me/" + self.community_username


def telegram_links(config=ROOT):
    path = config / "identity/public/telegram.yml"
    values = read(path)
    if type(values) is not dict or set(values) != {"bot_username", "community_username"}:
        raise ValueError(f"{path}: expected bot_username and community_username")
    for key, name in values.items():
        if not isinstance(name, str) or not re.fullmatch(r"[a-zA-Z][a-zA-Z0-9_]{4,31}", name):
            raise ValueError(f"{path}.{key}: expected a public Telegram username")
    if not values["bot_username"].lower().endswith("bot"):
        raise ValueError(f"{path}.bot_username: expected a bot username ending in bot")
    return TelegramLinks(**values)


def compile_links(config=ROOT, out=None):
    links = telegram_links(config)
    if out:
        out.mkdir(parents=True, exist_ok=True)
        (out / "telegram_links.rs").write_text(
            f'pub const BOT: &str = "{links.bot_username}";\n'
            f'pub const BOT_URL: &str = "{links.bot_url}";\n'
            f'pub const FRIENDS_URL: &str = "{links.bot_url}?start=friends";\n'
            f'pub const COMMUNITY_URL: &str = "{links.community_url}";\n',
            encoding="utf-8",
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    compile_links(out=parser.parse_args().out)
