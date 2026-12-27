"""Validate every published order snapshot before Rust deserializes the registry."""

import json
from pathlib import Path

from invariants import I32_MAX, check_recovery
from registry import engine_ids
from validate import (
    CRAFTED,
    MATERIALS,
    MAX_SECONDS,
    MONEY,
    RESOURCES,
    ROWS,
    acyclic,
    amounts,
    bonus,
    entries,
    fields,
    integer,
    reference,
    require,
    speedup,
    upgrades,
)

HERE = Path(__file__).resolve().parent
ORDER_ROWS = {
    "recipes": ROWS["recipes"],
    "training": ROWS["training"],
    "research": "cost items seconds unlock_price",
    "upgrades": "cost items seconds modifiers",
}


def _market(row, ids):
    integer(row["sale_fallback_percent"], "sale_fallback_percent", 0, 100)
    integer(row["wall_unlock_count"], "wall_unlock_count", 1, 65535)
    integer(row["laboratory_extra_unlock_cash"], "laboratory_extra_unlock_cash")
    shop_ids = set(ids["shop"]) | set(ids["buildings"])
    amounts(row["sales"], set(ids["sales"]), "sales", required=True)
    amounts(row["prices"], set(ids["prices"]) | shop_ids, "prices", required=True)
    shop = row["shop"]
    require(type(shop) is dict and shop and shop.keys() <= shop_ids, "shop")
    for key, card in shop.items():
        path = f"shop.{key}"
        fields(card, "cost unlock_price unlock_points max_count", path)
        amounts(card["cost"], MONEY, path + ".cost", required=True)
        integer(card["max_count"], path + ".max_count", 0, 65535)
        integer(card["unlock_price"], path + ".unlock_price")
        if key == "1038":
            integer(
                card["unlock_price"] + row["laboratory_extra_unlock_cash"], path + ".unlock_price"
            )
        previous = 0
        for point, where in entries(card["unlock_points"], path + ".unlock_points", 0, 32):
            fields(point, "number price", where)
            integer(point["number"], where + ".number", previous + 1, 65535)
            integer(point["price"], where + ".price")
            previous = point["number"]
    prices = row["item_prices"]
    require(type(prices) is dict and prices and prices.keys() <= MATERIALS, "item_prices")
    for key, price in prices.items():
        if price is not None:
            integer(price, f"item_prices.{key}")


def _contracts(row, ids):
    graph = {}
    modifiers = {}
    units = {key for key in ids["population"] if key in ids["stats"] and 2000 <= int(key) < 2999}
    seen = set()
    for section, keys in ORDER_ROWS.items():
        require(row[section].keys() <= set(ids[section]), section)
        for key, order in row[section].items():
            path = f"{section}.{key}"
            fields(order, keys, path)
            integer(order["seconds"], path + ".seconds", 1, MAX_SECONDS)
            crafted = section == "training" and 2050 <= int(key) < 2071
            currencies = RESOURCES if section == "research" or crafted else MONEY
            amounts(order["cost"], currencies, path + ".cost", required=section == "training")
            if "items" in order:
                amounts(order["items"], MATERIALS, path + ".items", low=1)
                require(order["items"] or order["cost"], path + ".cost/items")
            if "unlock_price" in order:
                integer(order["unlock_price"], path + ".unlock_price")
            if "min_level" in order:
                integer(order["min_level"], path + ".min_level", 0, len(ids["levels"]))
                integer(order["experience"], path + ".experience")
            if section == "recipes":
                outputs = order["outputs"]
                require(
                    type(outputs) is dict and outputs and outputs.keys() <= RESOURCES,
                    path + ".outputs",
                )
                for resource, reward in outputs.items():
                    bonus(reward, f"{path}.outputs.{resource}")
                require(any(r["count"] for r in outputs.values()), path + ".outputs")
                item = order["special_item"]
                if item is not None:
                    reference(item, ids["special_items"], path + ".special_item")
                integer(
                    order["special_probability"],
                    path + ".special_probability",
                    0,
                    100 if item else 0,
                )
            elif section == "training":
                integer(order["probability"], path + ".probability", 0, 100)
                reference(order["research"], row["research"], path + ".research", zero=True)
                reference(order["output"], CRAFTED if crafted else units, path + ".output")
                require(order["output"] not in seen, path + ".output (duplicate)")
                seen.add(order["output"])
                if crafted:
                    graph[str(order["output"])] = order["items"].keys() & CRAFTED
            elif section == "upgrades":
                # Only recipe modifiers participate in settlement. An upgrade
                # with only combat modifiers exports an empty list.
                for mod, where in entries(order["modifiers"], path + ".modifiers"):
                    require(type(mod) is dict and mod.get("kind") == "recipe", where)
                    modifiers[key] = order
    require(graph.keys() == CRAFTED, "training (missing material output)")
    acyclic(graph, "training")
    upgrades({"training": row["training"], "upgrades": modifiers})


def validate_archive(row):
    fields(
        row,
        "schema speedup_free_minutes speedup_scale_hours process_refund_percent exchange curve "
        "recovery item_prices recipes training research upgrades sales prices sale_fallback_percent "
        "shop laboratory_extra_unlock_cash wall_unlock_count",
        "production archive",
    )
    integer(row["schema"], "production schema", 1, 1)
    integer(row["process_refund_percent"], "process_refund_percent", 0, 100)
    integer(row["speedup_free_minutes"], "speedup_free_minutes", 0, I32_MAX // 60 - 1)
    fields(row["curve"], "time_power time_multiplier time_subtrahend", "curve")
    speedup(row["curve"], row)
    fields(row["exchange"], "playMoney fuel iron", "exchange")
    for resource, prices in row["exchange"].items():
        fields(prices, "quantity price_real", f"exchange.{resource}")
        for key, amount in prices.items():
            integer(amount, f"exchange.{resource}.{key}", 1)
    ids = engine_ids()
    recovery = row["recovery"]
    # Capacity is a live admission rule. Archived prices and timers apply
    # even when an already paid job uses a slot removed in a future release.
    recovery_types = json.loads((HERE / "types.json").read_bytes())[
        "shared/parameters/recovery.yml"
    ]
    fields(recovery, " ".join(recovery_types), "recovery")
    for key in ("recovery_slots_per_factory", "recovery_slots_per_camp"):
        integer(recovery[key], key, 1, 65535)
    check_recovery(recovery, len(ids["levels"]))
    _market(row, ids)
    _contracts(row, ids)
