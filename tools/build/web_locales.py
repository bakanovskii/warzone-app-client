"""Compile the browser shell's catalog and pre-render its default language."""

import html
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from identity.nickname import nickname_limits, nickname_text
from identity.telegram_links import telegram_links
from locales.catalog import LANGUAGES, read

DEFAULT = "ru"
PARAMETER = re.compile(r"\{([a-z][a-z0-9_]*)\}")


def load_catalogs(root):
    limits = nickname_limits(root / "config")
    catalogs = {}
    parameters = {}
    for language in LANGUAGES:
        path = root / "config/locales" / language / "web.yml"
        catalog = read(path)
        for key in ("nickname_hint", "nickname_invalid"):
            catalog[key] = nickname_text(catalog.get(key), limits, f"{path}.{key}")
        if parameters and catalog.keys() != parameters.keys():
            raise ValueError(f"{path}: different keys {sorted(catalog.keys() ^ parameters.keys())}")
        for key, value in catalog.items():
            if not isinstance(value, str) or not value.strip() or "\u00b7" in value:
                raise ValueError(f"{path}: invalid text for {key}")
            if re.search("[{}]", PARAMETER.sub("", value)):
                raise ValueError(f"{path}: malformed parameter in {key}")
            names = sorted(PARAMETER.findall(value))
            if parameters.setdefault(key, names) != names:
                raise ValueError(f"{path}: different parameters for {key}")
        catalogs[language] = catalog
    return catalogs


def render_page(page, catalog):
    # The same data attributes drive in-game language switches. Restrict
    # translations to escaped text nodes and a fixed set of plain attributes.
    def label(key):
        if key not in catalog or PARAMETER.search(catalog[key]):
            raise ValueError(f"Unknown or dynamic web label {key}")
        return html.escape(catalog[key])

    def attribute(match):
        attr, key = match.groups()
        return f'data-i18n-{attr}="{key}" {attr}="{label(key)}"'

    def text(match):
        key = match[1]
        return f' data-i18n="{key}">{label(key)}'

    page = re.sub(r'(?<=\s)(aria-label|alt|title)="\{\{(\w+)\}\}"', attribute, page)
    page = re.sub(r">\s*\{\{(\w+)\}\}\s*(?=</)", text, page)
    if "{{" in page or "}}" in page:
        raise ValueError("Unresolved web label")
    return page


def locale_script(root, catalogs):
    source = (root / "web/locale.js").read_text(encoding="utf-8")
    return source.replace("__WEB_LOCALES__", json.dumps(catalogs, ensure_ascii=False))


def prepare_web_locales(root, dist):
    catalogs = load_catalogs(root)
    default = catalogs[DEFAULT]
    page = dist / "index.html"
    markup = render_page(page.read_text(encoding="utf-8"), default)
    links = telegram_links(root / "config")
    for role, url in (("BOT", links.bot_url), ("COMMUNITY", links.community_url)):
        marker = f'href="__TELEGRAM_{role}_URL__"'
        if markup.count(marker) != 1:
            raise ValueError(f"{page}: expected one {marker} marker")
        markup = markup.replace(marker, f'href="{html.escape(url)}"')
    for key, value in nickname_limits(root / "config").items():
        marker = f"__NICKNAME_{key.upper()}__"
        if markup.count(marker) != 1:
            raise ValueError(f"{page}: expected one {marker} marker")
        markup = markup.replace(marker, str(value))
    page.write_text(markup, encoding="utf-8")
    manifest = dist / "manifest.webmanifest"
    data = json.loads(manifest.read_bytes())
    data["name"] = default["page_title"]
    manifest.write_text(json.dumps(data, ensure_ascii=False) + "\n", encoding="utf-8")
    (dist / "locale.js").write_text(locale_script(root, catalogs), encoding="utf-8")


if __name__ == "__main__":
    # Run the exact browser catalog in the JS tests without a full web build.
    root = Path(__file__).resolve().parents[2]
    print(locale_script(root, load_catalogs(root)))
