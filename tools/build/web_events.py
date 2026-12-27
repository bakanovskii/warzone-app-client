"""Restrict browser event data to reviewed presentation settings."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "balance"))
from events import instant
from reader import read
from validate import fields


def prepare_web_events(root, dist):
    public = root / "config/events/public"
    path = public / "winter_map.yml"
    if set(public.rglob("*.y*ml")) != {path}:
        raise ValueError(f"{public}: expected only winter_map.yml")
    data = read(path)
    fields(data, "schedule", path)
    fields(data["schedule"], "ends_at", f"{path}.schedule")
    end = instant(data["schedule"]["ends_at"], f"{path}.schedule.ends_at")

    app = dist / "app.js"
    source = app.read_text(encoding="utf-8")
    marker = "__WINTER_END_MS__"
    if source.count(marker) != 1:
        raise ValueError(f"{app}: expected one {marker} marker")
    app.write_text(source.replace(marker, str(end * 1000)), encoding="utf-8")
