"""Generate server-only API strings. Keep the existing response languages and wire codes."""

import argparse
import re
from pathlib import Path

from catalog import ROOT, flatten, read, rust_string


def compile_api(root=ROOT, out=None):
    lines = ["macro_rules! api_text {"]
    russian = {}
    for locale in ("ru", "en"):
        for pair, text in flatten(read(root / locale / "api.yml")):
            if len(pair) != 2 or not all(re.fullmatch(r"[a-z][a-z0-9_]*", key) for key in pair):
                raise ValueError(f"{locale}/api.yml: expected a group and lowercase key")
            key = ".".join(pair)
            fields = sorted(re.findall(r"{[a-z_]+}", text))
            if len(fields) != text.count("{") or len(fields) != text.count("}"):
                raise ValueError(f"{locale}/api.yml: malformed placeholder in {key}")
            if locale == "ru":
                russian[key] = fields
            elif fields != russian.get(key):
                raise ValueError(f"{locale}/api.yml: inconsistent key or placeholders in {key}")
            lines.append(f"    ({locale}, {key}) => {{ {rust_string(text)} }};")
    lines.append("}")
    if out:
        out.mkdir(parents=True, exist_ok=True)
        (out / "api.rs").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return len(russian)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    print("API keys", compile_api(out=args.out))
