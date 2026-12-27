"""Compile nickname limits for both clients and the private bot vocabulary for Rust."""

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "balance"))
from reader import read
from validate import entries, fields, integer, require

ROOT = Path(__file__).resolve().parents[2] / "config"


def nickname_limits(config):
    path = config / "identity/public/nickname.yml"
    values = read(path)
    fields(values, "min_length max_length", path)
    integer(values["min_length"], f"{path}.min_length", 1)
    # HTML maxlength counts UTF-16 code units, up to two per code point.
    integer(values["max_length"], f"{path}.max_length", max(3, values["min_length"]), 2**30 - 1)
    return values


def nickname_text(text, limits, where):
    for key, value in limits.items():
        slot = "{" + key + "}"
        require(isinstance(text, str) and text.count(slot) == 1, f"{where}: expected {slot}")
        text = text.replace(slot, str(value))
    return text


def compile_identity(config=ROOT, out=None):
    limits = nickname_limits(config)
    minimum, maximum = limits["min_length"], limits["max_length"]
    lines = [
        f"pub(crate) const MIN_LENGTH: usize = {minimum};",
        f"pub(crate) const MAX_LENGTH: usize = {maximum};",
    ]
    path = config / "identity/server/bots.yml"
    data = read(path)
    fields(data, "cyrillic latin", path)
    stems = []
    seen = set()
    for group in ("cyrillic", "latin"):
        where = f"{path}.{group}"
        words = data[group]
        fields(words, "prefixes stems", where)
        # Generator v16 assigns six variants to each of 120 stems in this order.
        for prefix, label in entries(words["prefixes"], f"{where}.prefixes", 4, 4):
            require(isinstance(prefix, str) and prefix.isalnum(), label)
        # Longest decorations are a four-digit year or a prefix and separator.
        extra = max(4, 1 + max(map(len, words["prefixes"])))
        for word, label in entries(words["stems"], f"{where}.stems", 60, 60):
            require(isinstance(word, str) and word.isalnum(), label)
            require(word.casefold() not in seen, f"{label}: duplicate stem")
            seen.add(word.casefold())
            for spelling in (word, word.lower(), word.upper()):
                require(
                    spelling.isalnum() and minimum <= len(spelling) <= maximum - extra,
                    f"{label}: invalid nickname or length",
                )
            stems.append(f'    ("{word}", &{group.upper()}),')
        prefixes = json.dumps(words["prefixes"], ensure_ascii=False)
        lines.append(f"const {group.upper()}: [&str; 4] = {prefixes};")
    lines.extend(["pub(crate) const BOT_STEMS: &[(&str, &[&str; 4])] = &[", *stems, "];"])
    if out:
        out.mkdir(parents=True, exist_ok=True)
        (out / "identity.rs").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return len(stems)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    print("Bot stems", compile_identity(out=args.out))
