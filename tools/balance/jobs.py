"""Immutable terms for resource contracts, workshop jobs, study and treatment."""

import json
from copy import deepcopy

import named_archive
from history import runtime_records
from job_schema import validate_archive
from validate import runtime, runtime_pricing

LEGACY = "599b73488090bd30a92ab82125884468914e3f09a1115d6bef07ed4359f48be1"
GROUPS = {key: key for key in ("recipes", "training", "research", "upgrades")}
PARAMETERS = ("speedup_free_minutes", "speedup_scale_hours", "process_refund_percent")


def terms(tables, params):
    # The result of finishing a research/upgrade is its stable ID. A separate
    # combat ruleset governs what that unlock does in a particular battle.
    market = runtime(deepcopy(tables))

    def max_count(row):
        if not row["limits"]:
            return 65535
        return next(
            (
                p["count"]
                for p in reversed(row["limits"])
                if p["level"] <= params["building_limit_level"]
            ),
            0,
        )

    return {
        # Schema 2 interprets output chances as percentages. Schema 1 used
        # inclusive thresholds on 101 outcomes, including for pending jobs.
        "schema": 2,
        "sales": market["sales"],
        "prices": market["prices"],
        "sale_fallback_percent": params["sale_fallback_percent"],
        "wall_unlock_count": params["wall_unlock_count"],
        "laboratory_extra_unlock_cash": params["laboratory_extra_unlock_cash"],
        "shop": {
            key: dict(
                cost=r["cost"],
                unlock_price=r["unlock_price"],
                unlock_points=r["unlock_points"],
                max_count=max_count(r),
            )
            for key, r in market["shop"].items()
        },
        **{key: params[key] for key in PARAMETERS},
        "exchange": tables["exchange"],
        "curve": tables["curve"],
        "recovery": {
            k: v for k, v in params.items() if k.startswith(("recovery_", "legacy_recovery_"))
        },
        "item_prices": {
            key: row["cost"].get("realMoney")
            for key, row in tables["special_items"].items()
            if 4800 <= int(key) <= 4820
        },
        "recipes": tables["recipes"],
        "training": tables["training"],
        "research": {
            key: {k: row[k] for k in ("cost", "items", "seconds", "unlock_price")}
            for key, row in tables["research"].items()
        },
        "upgrades": {
            key: {
                "cost": row["cost"],
                "items": row["items"],
                "seconds": row["seconds"],
                "modifiers": [m for m in row["modifiers"] if m["kind"] == "recipe"],
            }
            for key, row in tables["upgrades"].items()
        },
    }


def publish(root, current, aliases):
    return named_archive.publish(root, "production", current, GROUPS, aliases)


def archived(root):
    return named_archive.archived(root, "production", GROUPS, validate_archive)


def verify_release(root, current, previous=None):
    named_archive.verify_release(
        root, current, previous, domain="production", original=LEGACY, reader=archived
    )


def registry(root, current):
    records = runtime_records(archived(root), current, original=LEGACY, domain="production")
    result = {}
    for key, terms in records.items():
        row = dict(terms)
        row["pricing"] = runtime_pricing(row.pop("exchange"), row.pop("curve"))
        row["training"] = {k: dict(r, id=int(k), name="") for k, r in row["training"].items()}
        row["recipes"] = {k: dict(r, id=int(k)) for k, r in row["recipes"].items()}
        result[key] = row
    return json.dumps(result, allow_nan=False, sort_keys=True, separators=(",", ":")).encode()
