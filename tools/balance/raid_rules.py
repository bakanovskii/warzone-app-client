"""Combat compatibility and immutable PvP resource allocation tariffs."""

import json

from history import block, runtime_records, version
from names import RESOURCES
from reader import read
from validate import bonus, entries, fields, integer, numeric, require

# These IDs identify the last evaluator and tables before Arena stored a version.
ORIGINAL_COMBAT = "eb6705f19118000966d26b9bc1dbb556461be33fb17f2f197865e4181e894e23"
ORIGINAL_LOOT = "4e0c29394ac7a7b3ca68ec657f8520ed442c223d3475c87977c8be1ca9f1961f"
LOOT = (
    "gold_reserve_divisor",
    "headquarters_loot_divisor",
    "hit_loot_percent",
    "destruction_percent",
    "defence_truce_seconds",
)
COMBAT = (
    "artillery_min_distance",
    "infantry_bonus_multiplier",
    "infantry_resistance_divisor",
    "tank_pierce_divisor",
    "hyena_maneuver_tiles",
    "movement_xp_one_in",
    "movement_xp_amount",
    "battle_action_energy",
    "skalov_attack_bonus",
    "skalov_range_bonus",
    "pvp_duration",
    "boosted_drop_items",
    "boosted_drop_chances",
    "boosted_drop_multiplier",
)


def combat_version(tables, params):
    # Bump the evaluator on incompatible code changes. Exclude acquisition
    # prices, menu visibility and upgrade durations from the combat domain.
    return version(
        {
            "evaluator": 1,
            "stats": tables["stats"],
            "destroy": tables["destroy"],
            "mercenary_sources": tables["facilities"]["mercenary_sources"],
            "modifiers": {key: row["modifiers"] for key, row in tables["upgrades"].items()},
            **{key: params[key] for key in COMBAT},
        }
    )


def terms(tables, params):
    return {
        "schema": 2,
        "revenge_refund_percent": params["revenge_refund_percent"],
        **{key: params[key] for key in LOOT},
        "tutorial": {
            "resources": params["tutorial_raid_resources"],
            "honor": [-params["tutorial_raid_honor_loss"], *params["tutorial_raid_honor_wins"]],
            "loot_ppm": params["tutorial_raid_loot_ppm"],
        },
        "weights": tables["weights"],
        "bonuses": tables["bonuses"],
    }


def archive(root, current, aliases):
    path = root / "history" / "pvp" / (version(current) + ".yml")
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.exists():
        buildings = current["weights"].keys() | current["bonuses"].keys()
        ids = {k: v for k, v in aliases.items() if str(v) in buildings}
        doc = {"ids": {"buildings": ids}, **current}
        for field in ("weights", "bonuses"):
            doc[field] = {
                name: dict(zip(RESOURCES, current[field][str(i)], strict=True))
                for name, i in ids.items()
                if str(i) in current[field]
            }
        with path.open("x", encoding="utf-8") as file:
            print(
                "---",
                "# Generated PvP terms. Keep published files intact.",
                *block(doc),
                sep="\n",
                file=file,
            )
    return path


def validate(row):
    integer(row.get("schema"), "schema", 1, 2)
    keys = "schema weights bonuses tutorial " + " ".join(LOOT)
    if row["schema"] == 2:
        keys += " revenge_refund_percent"
    fields(row, keys, "PvP terms")
    if row["schema"] == 2:
        rates = row["revenge_refund_percent"]
        for value, key in entries(rates, "revenge_refund_percent", 4, 4):
            integer(value, key, 0, 100)
        require(
            rates[0] == 0 and rates[-1] == 100 and rates == sorted(rates), "revenge_refund_percent"
        )
    integer(row["gold_reserve_divisor"], "gold_reserve_divisor", 3)
    integer(row["headquarters_loot_divisor"], "headquarters_loot_divisor", 1)
    integer(row["hit_loot_percent"], "hit_loot_percent", 0, 100)
    integer(row["destruction_percent"], "destruction_percent", 1, 100)
    integer(row["defence_truce_seconds"], "defence_truce_seconds")
    tutorial = row["tutorial"]
    fields(tutorial, "resources honor loot_ppm", "tutorial")
    integer(tutorial["loot_ppm"], "tutorial.loot_ppm", 1, 1_000_000)
    for n, key in entries(tutorial["resources"], "tutorial.resources", 3, 3):
        integer(n, key)
    for n, key in entries(tutorial["honor"], "tutorial.honor", 4, 4):
        integer(n, key, -(2**31), 2**31 - 1)
    for field in ("weights", "bonuses"):
        require(isinstance(row[field], dict) and 0 < len(row[field]) <= 512, field)
        for k, r in row[field].items():
            for value, key in entries(r, field + "." + k, 3, 3):
                if field == "weights":
                    numeric(value, key, 0, 1_000_000)
                else:
                    bonus(value, key)
                    integer(value["count"], key, 0, 1_000_000)


def archived(root):
    for path in sorted((root / "history" / "pvp").glob("*.y*ml")):
        row = read(path)
        fields(row.get("ids"), "buildings", str(path))
        aliases = row.pop("ids")["buildings"]
        require(
            type(aliases) is dict
            and type(row.get("weights")) is dict
            and type(row.get("bonuses")) is dict,
            str(path),
        )
        for key, value in aliases.items():
            integer(value, key, 1000, 1999)
        require(
            len(set(aliases.values())) == len(aliases)
            and aliases.keys() == row["weights"].keys() | row["bonuses"].keys(),
            str(path),
        )
        for name in ("weights", "bonuses"):
            result = {}
            for key, entry in row[name].items():
                fields(entry, " ".join(RESOURCES), key)
                result[str(aliases[key])] = [entry[k] for k in RESOURCES]
            row[name] = result
        validate(row)
        if path.suffix != ".yml" or path.stem != version(row):
            raise ValueError(f"{path}: changed published PvP terms")
        yield path.stem, row


def verify_release(root, tables, params, previous=None):
    known = dict(archived(root))
    if ORIGINAL_LOOT not in known or version(terms(tables, params)) not in known:
        raise ValueError("Missing original or current PvP tariff: run --archive-raid")
    if previous and dict(archived(previous)).keys() - known.keys():
        raise ValueError("PvP archives are append-only")


def compile_raid(root, tables, params, aliases, out, publish):
    current = terms(tables, params)
    validate(current)
    if publish:
        print("PvP archive", archive(root, current, aliases))
    if out:
        records = runtime_records(
            archived(root), current.copy(), original=ORIGINAL_LOOT, domain="PvP"
        )
        out.mkdir(parents=True, exist_ok=True)
        for row in records.values():
            row["allocation"] = {key: row.pop(key) for key in ("weights", "bonuses")}
        (out / "raid_terms.json").write_text(
            json.dumps(records, allow_nan=False, sort_keys=True, separators=(",", ":")),
            encoding="utf-8",
        )
    return [
        f'pub const PVP_COMBAT: &str = "{combat_version(tables, params)}";',
        f'pub const PVP_ORIGINAL_COMBAT: &str = "{ORIGINAL_COMBAT}";',
        f'pub const PVP_LOOT: &str = "{version(current)}";',
        f'pub const PVP_ORIGINAL_LOOT: &str = "{ORIGINAL_LOOT}";',
    ]
