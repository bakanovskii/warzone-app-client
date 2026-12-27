"""Compile quest navigation and battle tutorials without an installed game pack."""

import argparse
import json
import re
from pathlib import Path

from home import CONFIG, fields, read


def _schema(doc, keys, label):
    fields(doc, "schema " + keys, label)
    if type(doc["schema"]) is not int or doc["schema"] != 1:
        raise ValueError(f"{label}: expected schema 1")


def _options(row, fields, flags, label):
    allowed = (fields + " " + flags).strip()
    if type(row) is not dict or not row.keys() <= set(allowed.split()):
        raise ValueError(f"{label}: allowed fields are {allowed}")
    for key in row.keys() & set(flags.split()):
        if type(row[key]) is not bool:
            raise ValueError(f"{label}.{key}: expected a boolean")


def navigation(doc, quests):
    _schema(doc, "defaults overrides", "quest_navigation")
    defaults, overrides = doc["defaults"], doc["overrides"]
    fields(defaults, "button quick", "defaults")
    _options(defaults, "", "button quick", "defaults")
    names = quests["ids"]["quests"]
    if type(overrides) is not dict or overrides.keys() - names.keys():
        raise ValueError("quest_navigation: unknown quest override")
    # Retired quest IDs remain in progression for old profiles. They have no exercises.
    lines = {str(number): [] for number in quests["archived_quests"]}
    for name, number in names.items():
        kinds = [exercise["kind"] for exercise in quests["quests"][name]["exercises"]]
        changes = overrides.get(name, {})
        if type(changes) is not dict:
            raise ValueError(f"{name}: expected overrides by exercise kind")
        for kind, flags in changes.items():
            if kinds.count(kind) != 1:
                raise ValueError(f"{name}.{kind}: unknown or ambiguous exercise")
            _options(flags, "", "button quick", f"{name}.{kind}")
        lines[str(number)] = [defaults | changes.get(kind, {}) for kind in kinds]
    return {"exercises": lines}


def _text(bindings, alias, where):
    if type(alias) is str:
        node = bindings
        for part in alias.split("."):
            node = node.get(part) if isinstance(node, dict) else None
        if isinstance(node, str) and node.startswith("#"):
            return node
    raise ValueError(f"{where}: unknown locale binding {alias!r}")


def _steps(doc, name, keys, flags, count):
    rows = doc["steps"]
    if type(rows) is not list or len(rows) != count:
        raise ValueError(f"{name}: expected {count} steps")
    for index, row in enumerate(rows):
        label = f"{name}.steps[{index}]"
        _options(row, "id " + keys, flags, label)
        if type(row.get("id")) is not int or not 0 <= row["id"] <= 2**31 - 1:
            raise ValueError(f"{label}: invalid step ID")
        yield label, row


def tutorial(doc, bindings):
    _schema(doc, "units steps", "tutorial")
    units = doc["units"]
    if (
        type(units) is not dict
        or any(
            type(uid) is not str or not re.fullmatch("[0-9A-F]{20}", uid) for uid in units.values()
        )
        or len(set(units.values())) != len(units)
    ):
        raise ValueError("tutorial.units: expected distinct mission UIDs")
    result = []
    for label, row in _steps(
        doc, "tutorial", "text button unit x y camera_ms", "dark arrow hole screen", 27
    ):
        step = {"iD": row["id"]}
        if "x" in row or "y" in row:
            for key in ("x", "y"):
                if type(row.get(key)) is not int or not -16 <= row[key] < 112:
                    raise ValueError(f"{label}.{key}: invalid mission cell")
                step["place" + key.upper()] = row[key]
        if "camera_ms" in row:
            fields(row, "id x y camera_ms", label)
            if type(row["camera_ms"]) is not int or row["camera_ms"] not in (1000, 2000):
                raise ValueError(f"{label}: expected a 1000 or 2000 ms camera move")
            step["andAction"] = 1 if row["camera_ms"] == 2000 else 2
        if "unit" in row:
            if type(row["unit"]) is not str or row["unit"] not in units:
                raise ValueError(f"{label}: unknown mission unit")
            step["unitID"] = units[row["unit"]]
        if sum(("x" in row, "unit" in row, row.get("screen", False))) > 1:
            raise ValueError(f"{label}: conflicting tutorial targets")
        for key, field in (("text", "text"), ("button", "btnText")):
            if key in row:
                step[field] = _text(bindings, row[key], f"{label}.{key}")
        for flag, field in (
            ("dark", "useDark"),
            ("arrow", "useArrow"),
            ("hole", "useHole"),
            ("screen", "screen"),
        ):
            if flag in row:
                step[field] = row[flag]
        result.append(step)
    return result


def pvp_tutorial(doc, bindings):
    _schema(doc, "button steps", "pvp_tutorial")
    button = _text(bindings, doc["button"], "pvp_tutorial.button")
    result = []
    for label, row in _steps(
        doc, "pvp_tutorial", "text camera", "arrow animate show_placement", 14
    ):
        step = {"iD": row["id"], "btnText": button, "text": ""}
        if "camera" in row:
            fields(row, "id camera", label)
            if type(row["camera"]) is not str or not re.fullmatch("[a-z][a-z0-9_]*", row["camera"]):
                raise ValueError(f"{label}: invalid PvP camera zone")
            step.update(actionID=1, txtAction="scroll:" + row["camera"])
        else:
            step["text"] = _text(bindings, row.get("text"), label)
            step["useArrow"] = row.get("arrow", False)
            actions = []
            if row.get("show_placement"):
                actions.append("show_placement")
            if not row.get("animate", True):
                actions.append("noanimation")
            if actions:
                step["txtAction"] = ";".join(actions)
        result.append(step)
    return result


def compile_guides(config=CONFIG):
    directory = config / "maps"
    bindings = read(config / "locales/bindings.yml")
    quests = read(config / "balance/shared/quests.yml")
    return {
        "navigation": navigation(read(directory / "quest_navigation.yml"), quests),
        "tutorial": tutorial(read(directory / "tutorial.yml"), bindings),
        "pvp": pvp_tutorial(read(directory / "pvp_tutorial.yml"), bindings),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    guides = compile_guides()
    if args.out:
        args.out.mkdir(parents=True, exist_ok=True)
        data = json.dumps(guides, sort_keys=True, separators=(",", ":"), allow_nan=False)
        (args.out / "guides.json").write_text(data, encoding="utf-8")
