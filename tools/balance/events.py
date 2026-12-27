"""Compile server-owned event definitions independently of the economy and assets."""

import argparse
import hashlib
import json
import re
from datetime import datetime
from pathlib import Path

from reader import read
from validate import fields, integer, require

ROOT = Path(__file__).resolve().parents[2] / "config" / "events"

# A campaign ID has a permanent claims ledger and a server-side handler.
# Adding a file alone must never activate another source of currency.
HANDLERS = {"new_year_2027": "telegram_gift"}


def instant(value, path):
    require(
        isinstance(value, str)
        and re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:Z|[+-]\d\d:[0-5]\d)", value),
        path,
    )
    try:
        seconds = int(datetime.fromisoformat(value.replace("Z", "+00:00")).timestamp())
    except (ValueError, OverflowError) as exc:
        raise ValueError(f"{path}: invalid timestamp or UTC offset") from exc
    integer(seconds, path, 1, 2**63 - 1)
    return seconds


def telegram_gift(data, path):
    fields(data, "kind enabled start_param allow_web_link schedule requirements reward", path)
    marker = data["start_param"]
    require(
        isinstance(marker, str) and re.fullmatch(r"[a-zA-Z0-9_-]{1,512}", marker),
        f"{path}.start_param",
    )
    require(type(data["enabled"]) is bool, f"{path}.enabled")
    require(type(data["allow_web_link"]) is bool, f"{path}.allow_web_link")
    schedule = data["schedule"]
    fields(schedule, "starts_at ends_at", f"{path}.schedule")
    start = schedule["starts_at"]
    start = 0 if start is None else instant(start, f"{path}.schedule.starts_at")
    end = instant(schedule["ends_at"], f"{path}.schedule.ends_at")
    require(start < end, f"{path}.schedule")
    fields(data["requirements"], "min_level", f"{path}.requirements")
    fields(data["reward"], "banknotes", f"{path}.reward")
    level = data["requirements"]["min_level"]
    amount = data["reward"]["banknotes"]
    integer(level, f"{path}.requirements.min_level", 1, 40)
    integer(amount, f"{path}.reward.banknotes", 1)
    return {
        "enabled": data["enabled"],
        "start_param": marker,
        "allow_web_link": data["allow_web_link"],
        "starts_at": start,
        "ends_at": end,
        "min_level": level,
        "banknotes": amount,
    }


def compile_events(root, out=None, *, check=False):
    # The browser builder owns the separate, non-authoritative presentation events.
    paths = {
        p.relative_to(root).as_posix()
        for p in root.rglob("*.y*ml")
        if not p.is_relative_to(root / "public")
    }
    expected = {"manifest.yml", *(f"{name}.yml" for name in HANDLERS)}
    if paths != expected:
        raise ValueError(f"Missing or unregistered event files: {sorted(paths ^ expected)}")
    records, markers = {}, set()
    for name, kind in sorted(HANDLERS.items()):
        path = root / (name + ".yml")
        data = read(path)
        require(data.get("kind") == kind == "telegram_gift", f"{path}.kind")
        gift = telegram_gift(data, path)
        require(gift["start_param"] not in markers, f"{path}.start_param")
        markers.add(gift["start_param"])
        records[name] = gift
    serialized = json.dumps([1, HANDLERS, records], sort_keys=True, separators=(",", ":"))
    digest = hashlib.sha256(serialized.encode()).hexdigest()
    if check:
        manifest = read(root / "manifest.yml")
        fields(manifest, "schema revision server", "events.manifest")
        integer(manifest["schema"], "events.manifest.schema", 1, 1)
        revision = manifest["revision"]
        require(isinstance(revision, str) and revision.strip(), "events.manifest.revision")
        if manifest["server"] != digest:
            raise ValueError(
                "Unreviewed events. Review schedules, claims and rewards before updating manifest.yml"
            )
    if out:
        lines = [f'pub(crate) const EVENT_HASH: &str = "{digest}";']
        for name, terms in records.items():
            lines.append(f"pub(crate) const {name.upper()}: TelegramGift = TelegramGift {{")
            lines.extend(f"    {field}: {json.dumps(value)}," for field, value in terms.items())
            lines.append("};")
        out.mkdir(parents=True, exist_ok=True)
        (out / "events.rs").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return digest


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--check-release", action="store_true")
    parser.add_argument("--cargo", action="store_true", help="Report server inputs to Cargo")
    args = parser.parse_args()
    try:
        print("events", compile_events(args.root, args.out, check=args.check_release))
        if args.cargo:
            # Handler registration lives in this compiler, already watched by build.rs.
            # Public presentation schedules are consumed only by the web shell.
            for name in sorted(HANDLERS):
                print(f"cargo:rerun-if-changed={args.root / (name + '.yml')}")
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
