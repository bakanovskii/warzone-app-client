"""Append-only archives of the rules used to settle paid orders."""

import hashlib
import json

from reader import read
from validate import MONEY, amounts, construction_terms, fields, integer, runtime_pricing, speedup

# Unversioned construction saves predate the first publication of these rules.
LEGACY_CONSTRUCTION = "ec00a98d2aaa83420ee462911239e7148d68b95d1a5c7b2819847e6ad633ad26"
PARAMETERS = (
    "harvester_coin_multipliers",
    "laboratory_coin_multipliers",
    "process_refund_percent",
    "speedup_free_minutes",
    "speedup_scale_hours",
)


def construction(tables, params):
    return {
        "schema": 2,
        **{key: params[key] for key in PARAMETERS},
        "exchange": tables["exchange"],
        "curve": tables["curve"],
        "buildings": {
            key: {
                **{field: row[field] for field in ("cost", "times", "awards")},
                "can_cancel": int(key) not in tables["facilities"]["blocked_cancellations"],
            }
            for key, row in tables["buildings"].items()
        },
    }


def version(terms):
    # Changes to unrelated domains or a human-readable alias need no new tariff.
    canonical = json.dumps(terms, allow_nan=False, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(canonical.encode()).hexdigest()


def block(data, depth=0):
    indent = "  " * depth
    for key, value in data.items() if isinstance(data, dict) else enumerate(data):
        if isinstance(data, dict):
            label = (json.dumps(key) if key.isdigit() else key) + ":"
        else:
            label = "-"
        if value and isinstance(value, (list, dict)):
            yield indent + label
            yield from block(value, depth + 1)
        else:
            yield f"{indent}{label} {json.dumps(value, allow_nan=False)}"


def archive(root, current, aliases):
    directory = root / "history" / "construction"
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / (version(current) + ".yml")
    if not path.exists():
        names = {name: key for name, key in aliases.items() if str(key) in current["buildings"]}
        document = {
            "ids": {"buildings": names},
            **current,
            "buildings": {name: current["buildings"][str(key)] for name, key in names.items()},
        }
        with path.open("x", encoding="utf-8") as file:
            print(
                "---",
                "# Generated settlement terms. Never edit a published archive.",
                *block(document),
                sep="\n",
                file=file,
            )
    return path


def validate_archive(row):
    fields(row, "schema buildings curve exchange " + " ".join(PARAMETERS), "construction archive")
    integer(row["schema"], "schema", 1, 2)
    integer(row["process_refund_percent"], "process_refund_percent", 0, 100)
    integer(row["speedup_free_minutes"], "speedup_free_minutes")
    fields(row["curve"], "time_power time_multiplier time_subtrahend", "curve")
    speedup(row["curve"], row)
    fields(row["exchange"], "playMoney fuel iron", "exchange")
    for resource, prices in row["exchange"].items():
        fields(prices, "quantity price_real", resource)
        for key, amount in prices.items():
            integer(amount, key, 1)
    for key, building in row["buildings"].items():
        if row["schema"] == 2:
            fields(building, "times awards cost can_cancel", key)
            if type(building["can_cancel"]) is not bool:
                raise ValueError(f"{key}: can_cancel must be a boolean")
        else:
            fields(building, "times awards cost", key)
        amounts(building["cost"], MONEY, key, required=True)
    construction_terms(row, row)


def archived(root):
    directory = root / "history" / "construction"
    for path in sorted(directory.glob("*.y*ml")):
        row = read(path)
        labels = row.pop("ids", None)
        fields(labels, "buildings", f"{path}: ids")
        ids = labels["buildings"]
        if not isinstance(ids, dict) or not isinstance(row.get("buildings"), dict):
            raise ValueError(f"{path}: invalid archived building table")
        for name, identifier in ids.items():
            integer(identifier, name, 1)
        if set(ids) != set(row["buildings"]) or len(set(ids.values())) != len(ids):
            raise ValueError(f"{path}: invalid archived building IDs")
        row["buildings"] = {str(ids[key]): value for key, value in row["buildings"].items()}
        if path.suffix != ".yml" or version(row) != path.stem:
            raise ValueError(f"{path}: invalid construction archive or changed published terms")
        validate_archive(row)
        yield path.stem, row


def verify_release(root, current, previous=None):
    known = dict(archived(root))
    if LEGACY_CONSTRUCTION not in known:
        raise ValueError("Missing the original construction archive for unversioned receipts")
    if version(current) not in known:
        raise ValueError(
            "Publish a construction archive with --archive-construction before release"
        )
    if previous and dict(archived(previous)).keys() - known.keys():
        raise ValueError("Construction archives are append-only")


def runtime_records(archives, current, *, original, domain):
    """Keep the original receipt readable even in unapproved development builds."""
    records = dict(archives)
    if original not in records:
        raise ValueError(f"Missing original {domain} archive")
    records[version(current)] = current
    return records


def registry(root, current):
    records = runtime_records(
        archived(root), current, original=LEGACY_CONSTRUCTION, domain="construction"
    )
    for row in records.values():
        if row["schema"] == 1:
            # Only these facilities were permanent under the original evaluator.
            for key, terms in row["buildings"].items():
                terms["can_cancel"] = key not in {"1019", "1020", "1051"}
    return {
        digest: {
            **{k: row[k] for k in (*PARAMETERS, "buildings")},
            "pricing": runtime_pricing(row["exchange"], row["curve"]),
        }
        for digest, row in records.items()
    }
