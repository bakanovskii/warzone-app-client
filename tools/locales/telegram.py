"""Generate typed, server-only Telegram copy. Never put translated strings in commands."""

import argparse
import re
import sys
from pathlib import Path

from catalog import LANGUAGES, ROOT, flatten, read, rust_string

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from identity.nickname import nickname_limits, nickname_text


def messages(path, limits):
    values = {}
    for pair, text in flatten(read(path)):
        if len(pair) != 2 or not all(re.fullmatch(r"[a-z][a-z0-9_]*", key) for key in pair):
            raise ValueError(f"{path}: expected a group and a lowercase message name")
        key = "_".join(pair)
        if key == "login_nickname":
            text = nickname_text(text, limits, f"{path}.{key}")
        parts = re.findall(r"{[a-z_]+}", text)
        if (
            key in values
            or len(parts) > 1
            or len(parts) != text.count("{")
            or len(parts) != text.count("}")
        ):
            raise ValueError(f"{path}: invalid key or placeholder in {key}")
        values[key] = (parts[0] if parts else None, text)
    return values


def compile_telegram(root=ROOT, out=None):
    limits = nickname_limits(root.parent)
    rows = {lang: messages(root / lang / "telegram.yml", limits) for lang in LANGUAGES}
    required = {key: slot for key, (slot, _) in rows["ru"].items()}
    lines = ["pub(crate) struct TelegramText {"]
    methods = []
    for key, slot in required.items():
        visibility = "" if slot else "pub(crate) "
        lines.append(f"    {visibility}{key}: &'static str,")
        if slot:
            methods.extend(
                [
                    f"    pub(crate) fn {key}(&self, value: impl std::fmt::Display) -> String {{",
                    f'        self.{key}.replace("{slot}", &value.to_string())',
                    "    }",
                ]
            )
    lines.extend(["}", "impl TelegramText {", *methods, "}"])
    for lang, values in rows.items():
        contract = {key: slot for key, (slot, _) in values.items()}
        for key in required.keys() | contract.keys():
            if key not in required or key not in contract or required[key] != contract[key]:
                raise ValueError(f"{lang}/telegram.yml: inconsistent key or placeholder in {key}")
        lines.append(f"pub(crate) const {lang.upper()}: Lang = &TelegramText {{")
        lines.extend(f"    {key}: {rust_string(text)}," for key, (_, text) in values.items())
        lines.append("};")
    if out:
        out.mkdir(parents=True, exist_ok=True)
        (out / "telegram.rs").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return len(required)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    print("Telegram keys", compile_telegram(out=args.out))
