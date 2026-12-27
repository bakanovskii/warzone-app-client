"""Compile the original scene vocabulary and native UI copy without an asset pack."""

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1] / "config" / "locales"
sys.path.insert(0, str(HERE.parent / "balance"))
from reader import read  # noqa: E402

LANGUAGES = ("en", "ru", "zh")  # Indices are serialized into existing profiles.


def flatten(data, path=()):
    for key, value in data.items():
        name = (*path, key)
        if isinstance(value, dict) and value:
            yield from flatten(value, name)
        elif isinstance(value, str) and value and len(value.encode()) <= 32768:
            yield name, value
        else:
            raise ValueError(f"{'.'.join(name)}: expected nonempty localized text")


def slots(text):
    return " ".join(sorted(set(re.findall(r"\[(\d+)(?:\||\])", text))))


def compile_scene(root):
    bindings = dict(flatten(read(root / "bindings.yml")))
    if len(set(key.lower() for key in bindings.values())) != len(bindings):
        raise ValueError("Duplicate case-insensitive localization binding")
    contracts = read(root / "placeholders.yml")
    catalogs = {}
    for index, lang in enumerate(LANGUAGES):
        values = {}
        for file in (root / lang).glob("*.yml"):
            if file.stem not in ("web", "telegram", "api"):
                raise ValueError(f"Move {file.name} into {lang}/game/")
        domain = root / lang / "game"
        if not domain.is_dir():
            raise ValueError(f"Missing game catalog directory {domain}")
        for file in sorted(domain.glob("*.yml")):
            if file.stem != "native":
                values.update(flatten(read(file), (file.stem,)))
        unknown = values.keys() - bindings.keys()
        if unknown:
            raise ValueError(f"{lang}: unbound strings {sorted(unknown)}")
        missing = bindings.keys() - values.keys()
        if missing and lang != "zh":
            raise ValueError(f"{lang}: missing translations {sorted(missing)}")
        for path, text in values.items():
            expected = contracts.get("_".join(path), {}).get(lang, "")
            if slots(text) != expected:
                raise ValueError(f"{lang}.{'.'.join(path)}: expected original slots [{expected}]")
        catalogs[index] = {bindings[path]: value for path, value in values.items()}
    return catalogs


def rust_string(value):
    # JSON and Rust string syntax coincide except for escaped control characters.
    if any(ord(c) < 32 and c not in "\r\n\t" for c in value):
        raise ValueError("Invalid control character in UI text")
    return json.dumps(value, ensure_ascii=False)


def compile_native(root):
    # Keep Rust format! checking and avoid allocations for static labels.
    domains = {}
    native = {}
    for lang in LANGUAGES:
        file = root / lang / "game" / "native.yml"
        if not file.exists():
            continue
        for path, text in flatten(read(file)):
            if len(path) != 2:
                raise ValueError(f"{file}: expected group and message key")
            key = ".".join(path)
            native.setdefault(key, {})[lang] = text
            domains.setdefault(path[0], []).append(
                f"    ({path[1]}, {lang}) => {{ {rust_string(text)} }};"
            )
    for key, row in native.items():
        if not {"ru", "en"} <= row.keys():
            raise ValueError(f"{key}: Russian and English are required")

        def signature(value):
            return sorted(re.findall(r"\{[^}]*\}|\[\d+", value))

        if any(signature(value) != signature(row["en"]) for value in row.values()):
            raise ValueError(f"{key}: translated formatting arguments differ")
    # Split the matcher by domain. A single flat list of thousands of patterns
    # makes every invocation expensive for rustc to expand.
    lines = []
    for group, rules in sorted(domains.items()):
        lines.extend(["#[allow(unused_macros)]", f"macro_rules! text_{group} {{", *rules, "}"])
    lines.append("""macro_rules! msg {
    ($domain:ident.$key:ident, if $ru:expr) => {
        if $ru { msg!($domain.$key, ru) } else { msg!($domain.$key, en) }
    };
    ($domain:ident.$key:ident; $lang:expr) => {
        if $lang == 1 { msg!($domain.$key, ru) } else { msg!($domain.$key, en) }
    };""")
    for group in sorted(domains):
        lines.append(f"    ({group}.$key:ident, $lang:ident) => {{ text_{group}!($key, $lang) }};")
    lines.append("""}
#[allow(unused_macros)]
macro_rules! format_msg {
    ($domain:ident.$key:ident, $lang:expr $(, $($arg:tt)*)?) => {
        if $lang == 1 {
            format!(msg!($domain.$key, ru) $(, $($arg)*)?)
        } else {
            format!(msg!($domain.$key, en) $(, $($arg)*)?)
        }
    };
}""")
    return "\n".join(lines) + "\n" if native else ""


def compile_catalogs(root=ROOT, out=None):
    catalogs = compile_scene(root)
    data = json.dumps(catalogs, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
    native = compile_native(root).encode()
    digest = hashlib.sha256(data + b"\0" + native).hexdigest()
    if out:
        out.mkdir(parents=True, exist_ok=True)
        (out / "catalogs.json").write_bytes(data)
        (out / "messages.rs").write_bytes(native)
        (out / "locale_hash").write_text(digest)
    return digest


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    print("locales", compile_catalogs(out=args.out))
