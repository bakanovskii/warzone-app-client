"""Verify the shell can render before the game profile and WASM are available."""

import json
import re
import shutil
import tempfile
import unittest
from pathlib import Path

from web_locales import load_catalogs, prepare_web_locales, render_page

ROOT = Path(__file__).resolve().parents[2]


class WebLocalesTest(unittest.TestCase):
    def test_nickname_input_and_prompts_only_use_public_config(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for pattern in ("config/locales/*/web.yml", "web/locale.js"):
                for source in ROOT.glob(pattern):
                    target = root / source.relative_to(ROOT)
                    target.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(source, target)
            for name in ("index.html", "manifest.webmanifest"):
                shutil.copyfile(ROOT / "web" / name, root / name)
            path = root / "config/identity/public/nickname.yml"
            path.parent.mkdir(parents=True)
            path.write_text("---\nmin_length: 3\nmax_length: 21\n")
            path.with_name("telegram.yml").write_text(
                "---\nbot_username: demo_bot\ncommunity_username: demo_chat\n"
            )
            prepare_web_locales(root, root)
            page = (root / "index.html").read_text()
            self.assertIn('minlength="3"', page)
            self.assertIn('data-max-characters="21"', page)
            self.assertNotIn("__NICKNAME_", page)
            self.assertIn('href="https://t.me/demo_bot"', page)
            self.assertIn('href="https://t.me/demo_chat"', page)
            self.assertNotIn("__TELEGRAM_", page)
            for catalog in load_catalogs(root).values():
                for key in ("nickname_hint", "nickname_invalid"):
                    self.assertIn("3", catalog[key])
                    self.assertIn("21", catalog[key])

    def test_shell_build_uses_all_and_only_the_declared_labels(self):
        catalogs = load_catalogs(ROOT)
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            for name in ("index.html", "manifest.webmanifest"):
                shutil.copyfile(ROOT / "web" / name, dist / name)
            prepare_web_locales(ROOT, dist)
            page = (dist / "index.html").read_text(encoding="utf-8")
            self.assertIn(f">{catalogs['ru']['play']}</button>", page)
            self.assertIn(f'aria-label="{catalogs["ru"]["close"]}"', page)
            self.assertNotIn("{{", page)
            self.assertEqual(
                json.loads((dist / "manifest.webmanifest").read_bytes())["name"],
                catalogs["ru"]["page_title"],
            )
            self.assertLess(page.index("locale.js?"), page.index("assets.js?"))
            self.assertNotIn("__WEB_LOCALES__", (dist / "locale.js").read_text(encoding="utf-8"))
            used = set(re.findall(r'data-i18n(?:-[a-z-]+)?="(\w+)"', page))
        for source in (ROOT / "web").glob("*.js"):
            script = source.read_text(encoding="utf-8")
            used.update(re.findall(r'WarzoneLocale\.text\("(\w+)"', script))
            for plural in re.findall(r'WarzoneLocale\.count\("(\w+)"', script):
                used.update(f"{plural}_{form}" for form in ("one", "few", "other"))
        self.assertSetEqual(set(catalogs["en"]), used)

    def test_labels_are_plain_text_and_attributes(self):
        page = render_page('<p title="{{hint}}">{{words}}</p>', {"hint": '"<>', "words": "<&>"})
        self.assertIn('title="&quot;&lt;&gt;"', page)
        self.assertIn(">&lt;&amp;&gt;</p>", page)
        with self.assertRaises(ValueError):
            render_page('<a href="{{url}}"></a>', {"url": "invalid"})

    def test_missing_keys_or_different_placeholders_fail_the_build(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            shutil.copytree(ROOT / "config/identity/public", root / "config/identity/public")
            for source in (ROOT / "config/locales").glob("*/web.yml"):
                target = root / source.relative_to(ROOT)
                target.parent.mkdir(parents=True)
                shutil.copyfile(source, target)
            path = root / "config/locales/ru/web.yml"
            original = path.read_text(encoding="utf-8")
            for before, after in (("gift_level:", "gift_label:"), ("{level}", "{amount}")):
                path.write_text(original.replace(before, after), encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "ru/web.yml"):
                    load_catalogs(root)
