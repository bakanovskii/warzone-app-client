"""Verify the public Telegram configuration independently of the server."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from identity.telegram_links import compile_links, telegram_links


class TelegramLinksTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.path = self.root / "identity/public/telegram.yml"
        self.path.parent.mkdir(parents=True)

    def test_build_uses_only_public_names(self):
        self.path.write_text("---\nbot_username: DemoBot\ncommunity_username: main_chat\n")
        compile_links(self.root, self.root)
        rust = (self.root / "telegram_links.rs").read_text()
        self.assertIn('BOT: &str = "DemoBot";', rust)
        self.assertIn('BOT_URL: &str = "https://t.me/DemoBot";', rust)
        self.assertIn('FRIENDS_URL: &str = "https://t.me/DemoBot?start=friends";', rust)
        self.assertIn('COMMUNITY_URL: &str = "https://t.me/main_chat";', rust)

    def test_rejects_urls_queries_credentials_and_unknown_fields(self):
        valid = "---\nbot_username: demo_bot\ncommunity_username: main_chat\n"
        for doc in (
            valid.replace("demo_bot", "not_a_service"),
            valid.replace("demo_bot", '"@demo_bot"'),
            valid.replace("main_chat", '"https://t.me/main_chat"'),
            valid.replace("main_chat", '"main_chat?start=other"'),
            valid.replace("demo_bot", '"123:abc"'),
            valid.replace("main_chat", "true"),
            valid + "token: extra\n",
        ):
            self.path.write_text(doc)
            with self.subTest(doc=doc), self.assertRaisesRegex(ValueError, "telegram.yml"):
                telegram_links(self.root)
