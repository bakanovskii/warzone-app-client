"""Schema and cross-table invariants for the editable balance catalog."""

import math
import re
import struct
from graphlib import CycleError, TopologicalSorter

from invariants import TRUCES, check_server, check_shared
from registry import engine_ids


def require(condition, where):
    if not condition:
        raise ValueError(f"invalid value or reference at {where}")


def parameter(kind, value, where):
    array = re.fullmatch(r"\[(\w+); (\d+)\]", kind)
    if kind.startswith("&[") and kind.endswith("]"):
        require(type(value) is list, where)
        for i, member in enumerate(value):
            parameter(kind[2:-1], member, f"{where}[{i}]")
    elif array:
        require(type(value) is list and len(value) == int(array[2]), where)
        for i, member in enumerate(value):
            parameter(array[1], member, f"{where}[{i}]")
    elif kind == "bool":
        require(type(value) is bool, where)
    else:
        bits = {"i32": 31, "i64": 63, "usize": 32, "u8": 8, "u32": 32, "u64": 64}[kind]
        low = -(1 << bits) if kind.startswith("i") else 0
        require(type(value) is int and low <= value < 1 << bits, where)


ROWS = {
    "buildings": "min_level cost limits times awards research unlock_price unlock_points",
    "levels": "experience max_energy awards",
    "quests": "level parents awards exercises",
    "upgrades": "seconds unlock_price parents research cost items modifiers",
    "stats": "health attack distance speed ability heavy",
    "exchange": "quantity price_real",
    "research": "seconds unit min_level parent entity unlock_price cost items",
    "repairs": "kind count probability",
    "producers": "recipes storage",
    "recipes": "seconds min_level unlock_price cost outputs experience special_item special_probability",
    "shop": "research unlock_price unlock_points limits min_level",
    "special_items": "cost outputs",
    "missions": "no_bonuses unlock_price parent awards min_descent",
    "training": "seconds min_level research unlock_price cost items output experience probability",
}
MONEY = {"playMoney", "fuel", "iron", "realMoney"}


# The signed wallet and action timers both reserve i32::MAX. The forced
# production offset is part of the receipt format, not a balance parameter.
MAXIMUM = 2**31 - 2
MAX_SECONDS = 864_000 - 1
RESOURCES = MONEY - {"realMoney"}
MATERIALS = {str(i) for i in range(4801, 4810)}
CRAFTED = {str(i) for i in range(4801, 4807)}


def integer(value, path, low=0, high=MAXIMUM):
    # JSON booleans are int subclasses in Python. Rust rejects them as numbers.
    require(type(value) is int and low <= value <= high, path)


def numeric(value, path, low=0, high=MAXIMUM):
    require(type(value) in (float, int) and low <= value <= high and math.isfinite(value), path)


def fields(row, expected, path):
    require(type(row) is dict, path)
    diff = set(row) ^ set(expected.split())
    require(not diff, f"{path} (missing or unknown fields {sorted(diff)})")


def entries(values, path, minimum=0, maximum=None):
    require(type(values) is list and len(values) >= minimum, path)
    if maximum is not None:
        require(len(values) <= maximum, path)
    return ((value, f"{path}[{i}]") for i, value in enumerate(values))


def amounts(values, keys, path, *, required=False, low=0):
    require(type(values) is dict and (bool(values) or not required), path)
    for k, v in values.items():
        require(k in keys, f"{path}.{k}")
        integer(v, f"{path}.{k}", low)


def reference(value, table, path, zero=False):
    integer(value, path)
    require((zero and value == 0) or str(value) in table, f"{path} ({value})")


def references(values, table, path, required=False):
    for value, where in entries(values, path, int(required)):
        reference(value, table, where)
    require(len(values) == len(set(values)), f"{path} (duplicate ID)")


def acyclic(graph, path):
    try:
        TopologicalSorter(graph).prepare()
    except CycleError as exc:
        raise ValueError(f"{path} dependency cycle {exc.args[1]}") from exc


def awards(values, t, path, required=True):
    # The source profile stores award counts as decimal strings. Only energy
    # accepts "max", and only item awards consume an inventory ID.
    for award, where in entries(values, path, int(required)):
        fields(award, "kind count item_id", where)
        kind, count = award["kind"], award["count"]
        require(type(kind) is str and kind in MONEY | {"energy", "experience", "item"}, where)
        if kind == "energy":
            require(count == "max", where + ".count")
        else:
            require(
                type(count) is str and re.fullmatch(r"[1-9][0-9]{0,9}", count), where + ".count"
            )
            integer(int(count), where + ".count", 1)
        if kind == "item":
            reference(award["item_id"], t["special_items"], where + ".item_id")
        else:
            integer(award["item_id"], where + ".item_id", 0, 0)


def bonus(row, path, kinds=(), items=None):
    fields(
        row,
        "count probability"
        + (" kind" if kinds else "")
        + (" item_id" if items is not None else ""),
        path,
    )
    integer(row["count"], path + ".count")
    integer(row["probability"], path + ".probability", 0, 100)
    if kinds:
        require(type(row["kind"]) is str and row["kind"] in kinds, path + ".kind")
    if items is not None:
        if row["kind"] == "item":
            reference(row["item_id"], items, path + ".item_id")
        else:
            integer(row["item_id"], path + ".item_id", 0, 0)


def offers(t, params):
    top = params.get("building_limit_level", len(t["levels"]))
    integer(top, "building_limit_level", 1, len(t["levels"]))
    for section in ("buildings", "shop"):
        for key, row in t[section].items():
            path = f"{section}.{key}"
            integer(row["min_level"], path + ".min_level", 0, top)
            previous_level, previous_count = -1, 0
            for point, where in entries(row["limits"], path + ".limits"):
                fields(point, "level count", where)
                integer(point["level"], where + ".level", 0, top)
                integer(point["count"], where + ".count", previous_count, 65535)
                # The original wire table has a single inverted level pair.
                # Preserve the source order because the shop uses take_while.
                legacy = path == "shop.3001" and (previous_level, point["level"]) == (11, 10)
                require(point["level"] > previous_level or legacy, where + ".level")
                previous_level, previous_count = point["level"], point["count"]
            previous = 0
            for point, where in entries(row["unlock_points"], path + ".unlock_points", 0, 32):
                fields(point, "number price", where)
                integer(point["number"], where + ".number", previous + 1, 65535)
                integer(point["price"], where + ".price")
                previous = point["number"]
    construction_terms(t, params)
    integer(
        t["buildings"]["1038"]["unlock_price"] + params.get("laboratory_extra_unlock_cash", 0),
        "buildings.1038.unlock_price",
    )


def construction_terms(t, params):
    for key, row in t["buildings"].items():
        times = row["times"]
        require(type(times) is dict and "1" in times, f"buildings.{key}.times")
        for index, seconds in times.items():
            path = f"buildings.{key}.times.{index}"
            require(re.fullmatch(r"[1-9][0-9]{0,4}", index) and int(index) <= 65535, path)
            integer(seconds, path, 1, MAX_SECONDS)
        for reward, where in entries(row["awards"], f"buildings.{key}.awards", 1):
            bonus(reward, where, {"playMoney", "experience"})
    for key, name in (("1027", "harvester"), ("1038", "laboratory")):
        tiers = params.get(name + "_coin_multipliers", [1])
        for value, where in entries(tiers, name + "_coin_multipliers", 1):
            integer(value, where, 1)
        require(tiers == sorted(tiers), name + "_coin_multipliers")
        integer(
            t["buildings"][key]["cost"].get("playMoney", 0) * tiers[-1],
            f"buildings.{key}.cost.playMoney",
        )


def production(t):
    for section, recipes in (("producers", "recipes"), ("workshops", "training")):
        used = set()
        for key, row in t[section].items():
            path = f"{section}.{key}"
            if section == "producers":
                amounts(row["storage"], RESOURCES, path + ".storage")
                require(row["recipes"] or row["storage"], path)
                row = row["recipes"]
            references(row, t[recipes], path, required=section == "workshops")
            used.update(map(str, row))
        require(
            used == set(t[recipes]), f"{recipes} (no building for {sorted(set(t[recipes]) - used)})"
        )

    for key, row in t["recipes"].items():
        path = f"recipes.{key}"
        outputs = row["outputs"]
        require(type(outputs) is dict and outputs, path + ".outputs")
        for currency, data in outputs.items():
            require(currency in RESOURCES, f"{path}.outputs.{currency}")
            bonus(data, f"{path}.outputs.{currency}")
        require(any(x["count"] > 0 for x in outputs.values()), path + ".outputs")
        if row["special_item"] is not None:
            reference(row["special_item"], t["special_items"], path + ".special_item")
        else:
            require(row["special_probability"] == 0, path + ".special_probability")

    # Each live contract card has one cost slot and one yield slot. Older
    # contracts remain in the catalog solely to interpret saved orders.
    for building in ("1007", "1010", "1027"):
        active = t["producers"][building]["recipes"][:4]
        require(len(active) == 4, f"producers.{building}.recipes")
        for recipe in active:
            order = t["recipes"][str(recipe)]
            inputs = {key for key, value in order["cost"].items() if value}
            require(len(inputs) <= 1 and inputs <= {"playMoney", "fuel"}, f"recipes.{recipe}.cost")
            require(
                sum(bool(v["count"]) for v in order["outputs"].values()) == 1,
                f"recipes.{recipe}.outputs",
            )

    # The market computes material prices recursively using recipe outputs.
    # An ambiguous or missing recipe must never turn into a free purchase.
    graph = {}
    seen = set()
    for key, row in t["training"].items():
        path = f"training.{key}.output"
        value = row["output"]
        integer(value, path, 1)
        output = str(value)
        require(output not in seen, path + " (duplicate)")
        seen.add(output)
        if 2050 <= int(key) < 2071:
            require(output in CRAFTED, path)
            graph[output] = row["items"].keys() & CRAFTED
        else:
            require(
                2000 <= value < 2999 and output in t["stats"] and output in t["population"], path
            )
            if row["research"]:
                require(
                    t["research"][str(row["research"])]["unit"] == value,
                    path + " (research mismatch)",
                )
    require(set(graph) == CRAFTED, "training (missing material output)")
    acyclic(graph, "training")
    for building, ids in t["workshops"].items():
        for recipe in ids:
            output = str(t["training"][str(recipe)]["output"])
            if building in ("1005", "1006"):
                require(
                    output in t["stats"] and t["stats"][output]["heavy"] == (building == "1006"),
                    f"workshops.{building} ({recipe})",
                )
            else:
                require(output in CRAFTED, f"workshops.{building} ({recipe})")


def upgrades(t):
    durations = {k: [r["seconds"], r["seconds"]] for k, r in t["training"].items()}
    for key, row in t["upgrades"].items():
        for mod, where in entries(row["modifiers"], f"upgrades.{key}.modifiers", 1):
            fields(mod, "kind ids values", where)
            kind, values = mod["kind"], mod["values"]
            require(kind in ("item", "model", "recipe") and type(values) is dict and values, where)
            references(
                mod["ids"], t["training"] if kind == "recipe" else t["stats"], where + ".ids", True
            )
            if kind == "model":
                fields(values, "viewlevel model", where + ".values")
                integer(values["viewlevel"], where + ".viewlevel", 1, 10)
                model = values["model"]
                require(
                    type(model) is str and re.fullmatch(r"[a-zA-Z0-9_]{1,127}", model),
                    where + ".model",
                )
            elif kind == "item":
                amounts(
                    values,
                    {"health", "attack", "speed", "distance", "population"},
                    where,
                    low=-100000,
                )
                require(max(values.values()) < 100000, where)
            else:
                require(values.keys() <= {"incoming", "time"}, where + ".values")
                if "incoming" in values:
                    numeric(values["incoming"], where + ".incoming", -1, 1)
                if "time" in values:
                    delta = values["time"]
                    integer(delta, where + ".time", -864000, MAX_SECONDS)
                    for recipe in mod["ids"]:
                        durations[str(recipe)][int(delta > 0)] += delta
    for key, (shortest, longest) in durations.items():
        require(0 < shortest <= longest <= MAX_SECONDS, f"training.{key}.seconds after upgrades")


def progression(t):
    ids = engine_ids()["missions"]
    missions = {str(mid): t["missions"][name] for name, mid in ids.items()}
    for name in ("research", "upgrades", "quests", "missions"):
        table = missions if name == "missions" else t[name]
        graph = {}
        for key, row in table.items():
            path = f"{name}.{key}"
            if "parents" in row:
                parents = row["parents"]
                # Removed story entries deliberately reference the original tombstone.
                if name == "quests" and parents == [9999]:
                    require(
                        type(parents[0]) is int and row["awards"] == row["exercises"] == [], path
                    )
                    continue
                references(parents, table, path + ".parents")
                if name == "quests":
                    require(
                        all(table[str(i)]["parents"] != [9999] for i in parents),
                        path + ".parents (removed quest)",
                    )
            else:
                reference(row["parent"], table, path + ".parent", zero=True)
                parents = [row["parent"]] if row["parent"] else []
            graph[int(key)] = parents
        acyclic(graph, name)

    previous = -1
    for level in range(1, len(t["levels"]) + 1):
        experience = t["levels"][str(level)]["experience"]
        require(
            experience > previous and (level > 1 or experience == 0), f"levels.{level}.experience"
        )
        previous = experience
    level, exp = t["resources"]["level"], t["resources"]["exp"]
    require(
        level == sum(row["experience"] <= exp for row in t["levels"].values()),
        "resources.level/exp",
    )
    for key, row in t["research"].items():
        reference(row["unit"], t["training"], f"research.{key}.unit")
        reference(row["entity"], t["buildings"], f"research.{key}.entity", zero=True)
    for key, tiers in t["achievements"].items():
        achievement_tiers(key, tiers)

    targets = {
        "start_mission": missions,
        "complete_mission": missions,
        "collect_entity": t["stats"],
        "clear_junk": t["stats"],
        "start_recipe": t["training"] | t["recipes"],
        "collect_recipe": t["training"] | t["recipes"],
        "collect_research": t["research"],
        "start_research": t["research"],
        "collect_upgrade": t["upgrades"],
    }
    sources = {"collect_fuel": "fuel", "collect_iron": "iron", "collect_playmoney": "playMoney"}
    generic = {"buy_expansion", "collect_pvp_playmoney", "collect_pvp_fuel", "collect_pvp_iron"}
    for key, quest in t["quests"].items():
        if quest["parents"] == [9999]:
            continue
        for ex, path in entries(quest["exercises"], f"quests.{key}.exercises", 1):
            fields(ex, "kind value item_id recipes", path)
            kind = ex["kind"]
            require(
                type(kind) is str and (kind in targets or kind in sources or kind in generic),
                path + ".kind",
            )
            integer(ex["value"], path + ".value", 1)
            if kind in targets:
                reference(ex["item_id"], targets[kind], path + ".item_id")
            else:
                integer(ex["item_id"], path + ".item_id", 0, 0)
            if ex["recipes"] is not None:
                require(kind in sources, path + ".recipes")
                references(ex["recipes"], t["recipes"], path + ".recipes", True)
                for rid in ex["recipes"]:
                    require(sources[kind] in t["recipes"][str(rid)]["outputs"], path + ".recipes")


def achievement_tiers(key, tiers):
    previous = 0
    for tier, path in entries(tiers, f"achievements.{key}", 3, 3):
        fields(tier, "need award", path)
        integer(tier["need"], path + ".need", previous + 1)
        integer(tier["award"], path + ".award", 0, 65535)
        previous = tier["need"]


def obstacle_rewards(key, rows):
    for i, (row, path) in enumerate(entries(rows, f"obstacles.{key}", 2, 2)):
        bonus(row, path, {("experience", "playMoney")[i]})


def rewards(t, *, allow_legacy_honor=False):
    for key, row in t["special_items"].items():
        require(any(row["cost"].values()), f"special_items.{key}.cost")
        if key in MATERIALS - CRAFTED:
            require(row["cost"].get("realMoney", 0) > 0, f"special_items.{key}.cost.realMoney")
        awards(row["outputs"], t, f"special_items.{key}.outputs", required=key in t["shop"])
    for key, row in t["repairs"].items():
        bonus(row, f"repairs.{key}", {"experience"})
    for key, rows in t["obstacles"].items():
        obstacle_rewards(key, rows)
    for key, rows in t["bonuses"].items():
        for row, path in entries(rows, f"bonuses.{key}", 3, 3):
            bonus(row, path)
    for key, rows in t["weights"].items():
        for weight, path in entries(rows, f"weights.{key}", 3, 3):
            numeric(weight, path)
    for name in ("campaign_drops", "destroy"):
        for key, rows in t[name].items():
            for row, path in entries(rows, f"{name}.{key}"):
                kinds = {"experience", "item"}
                if name == "campaign_drops":
                    kinds |= RESOURCES
                    if allow_legacy_honor:
                        kinds.add("honor")
                bonus(row, path, kinds, t["special_items"])


def speedup(curve, params):
    # Reject impossible configurations here. Rust also checks the actual
    # binary32 results at both ends of this interval before accepting a scene.
    for key, v in curve.items():
        numeric(v, f"curve.{key}")
    power, factor = curve["time_power"], curve["time_multiplier"]
    require(power > 0 and factor > 0, "curve.time_power/time_multiplier")
    if params:
        scale = params["speedup_scale_hours"]
        integer(scale, "speedup_scale_hours", 1)
        first = params["speedup_free_minutes"] * 60 + 1
        integer(first, "speedup_free_minutes", 1)
        for seconds in (first, MAXIMUM + 1):
            try:
                price = factor * (seconds / 3600 / scale) ** power - curve["time_subtrahend"]
            except OverflowError as exc:
                raise ValueError(f"curve overflows at {seconds} seconds") from exc
            require(0 < price <= MAXIMUM, f"curve at {seconds} seconds")


def server_parameters(params):
    # Check operator edits even when running without Cargo or an art pack.
    for key, value in params.items():
        if isinstance(value, bool):
            continue
        values = value if isinstance(value, list) else [value]
        for member in values:
            integer(member, key, 0, 2**63 - 1)
            if key.endswith("_chance") or (
                key.endswith("_percent")
                and key not in {"bot_resource_percent", "bot_gold_percent", "bot_upgrades_percent"}
            ):
                integer(member, key, 0, 100)
    check_server(params)
    for key in (
        "raid_loot_divisor",
        "honor_guard_divisor",
        "honor_buildings_per_point",
        "honor_elo_gap_cap",
        "honor_elo_levels_per_decade",
        "honor_min_stake",
        "search_distant_interval",
        "bot_upgrade_depth_step",
        "bot_guest_one_in",
        "bot_refill_hours",
        "bot_standard_per_tier",
        "bot_other_troop_weight",
    ):
        integer(params[key], key, 1)
    integer(params["honor_min_payout"], "honor_min_payout", 1, params["honor_min_stake"])
    integer(params["league_visible_rows"], "league_visible_rows", 1, 1000)
    require(params["bot_clear_percent"] == sorted(params["bot_clear_percent"]), "bot_clear_percent")
    integer(params["bot_guest_limit"], "bot_guest_limit", 0, len(params["bot_guest_ids"]))
    references(
        params["bot_guest_ids"], {"2028", "2029", "2100", "2112", "2113"}, "bot_guest_ids", True
    )
    trained = {"2001", "2005", "2007", "2009", "2011", "2015", "2017"}
    for key, units in params.items():
        if key.startswith("bot_") and key.endswith(("_signature", "_opening")):
            references(units, trained, key, True)
    for key in ("honor_discount_gap", "search_extended_radii"):
        seq = params[key]
        require(seq[0] > 0 and seq == sorted(set(seq)), key)
    radius = params["search_near_radius"]
    outer = params["search_extended_radii"]
    require(0 < radius < outer[0] and outer[-1] <= 10000, "search_extended_radii")
    require(radius < params["search_distant_min_gap"] <= outer[-1], "search_distant_min_gap")
    integer(params["honor_max_stake"], "honor_max_stake", params["honor_min_stake"], MAXIMUM // 2)
    weights = params["honor_star_weights"]
    require(weights[0] > 0 and weights == sorted(weights), "honor_star_weights")
    floors = params["bot_plot_floor"]
    require(
        len(floors) == params["bot_max_level"] - params["bot_min_level"] + 1
        and floors == sorted(floors),
        "bot_plot_floor",
    )
    require(
        params["bot_start_spread"]
        <= params["bot_start_percent"][0]
        <= params["bot_start_percent"][1],
        "bot_start_percent",
    )


# The first offline v2 debits predate editable catalogs.
OFFLINE_V2_PRICES = {
    "offline_skalov_price_history": 250,
    "offline_zombie_price_history": 100,
    "offline_scout_zombie_price_history": 200,
}


def action_parameters(t, params):
    check_shared(params, max_level=len(t["levels"]))
    bank = params["offline_bank_cash"]
    require(len(bank) >= 5 and len(bank) % 5 == 0, "offline_bank_cash")
    for value in bank:
        integer(value, "offline_bank_cash", 1, 2**31 - 2)
    for key in ("offline_skalov_price", "offline_zombie_price", "offline_scout_zombie_price"):
        integer(params[key], key, 1, 2**31 - 2)
    for key, initial, limit in (
        *((key, price, 2**31 - 2) for key, price in OFFLINE_V2_PRICES.items()),
        ("plot_payment_history", 50, 100),
        ("obstacle_clear_history", 5, MAX_SECONDS),
    ):
        history = params[key]
        require(history and history[0] == initial and len(set(history)) == len(history), key)
        for value in history:
            integer(value, key, 1, limit)
    integer(params["plot_payment_percent"], "plot_payment_percent", 1, 100)
    integer(params["obstacle_clear_seconds"], "obstacle_clear_seconds", 1, MAX_SECONDS)
    for key in ("energy_button_threshold", "energy_display_fallback_cash"):
        integer(params[key], key)
    integer(params["energy_fallback_max"], "energy_fallback_max", 1)
    require(
        params["energy_fallback_max"] * params["legacy_energy_recover_seconds"] < 2**31,
        "legacy_energy_recover_seconds",
    )
    capacity = [row["max_energy"] for row in t["levels"].values()]
    require(max(capacity) * t["energy_recover_seconds"] < 2**31, "energy_recover_seconds")
    integer(params["battle_action_energy"], "battle_action_energy", 1, min(capacity))
    integer(params["movement_xp_amount"], "movement_xp_amount", 1)
    integer(params["pvp_min_descent"], "pvp_min_descent", 1, 1000)
    for value in params["tutorial_raid_resources"]:
        integer(value, "tutorial_raid_resources", 0, 100_000_000)
    integer(params["tutorial_raid_loot_ppm"], "tutorial_raid_loot_ppm", 1, 1_000_000)
    integer(params["tutorial_raid_honor_loss"], "tutorial_raid_honor_loss")
    wins = params["tutorial_raid_honor_wins"]
    require(wins == sorted(wins) and wins[-1] <= MAXIMUM, "tutorial_raid_honor_wins")
    integer(params["rank_honor_scale"], "rank_honor_scale", 1)
    require(
        params["rank_honor_scale"] * 94 * (94 + params["rank_honor_offset"]) <= MAXIMUM,
        "rank_honor_scale/rank_honor_offset",
    )
    integer(params["hyena_maneuver_tiles"], "hyena_maneuver_tiles", 1, 64)
    integer(params["infantry_bonus_multiplier"], "infantry_bonus_multiplier", 1, 100)


def shared_parameters(t, params):
    # Reject bad IDs before emitting the Rust constants. Some inventory items
    # (the small can and truces) are usable but absent from the resource shop.
    levels = len(t["levels"])
    for key, value in params.items():
        values = value if type(value) is list else [value]
        if key.endswith("_percent"):
            for v in values:
                integer(v, key, 0, 100)
        elif key.startswith("daily_") and key.endswith("_types"):
            references(values, t["stats"], key, True)
        elif key.endswith(("_seconds", "_millis", "_one_in", "_divisor")):
            integer(value, key, 1)
        elif key.endswith(("_min_level", "_levels")):
            for v in values:
                integer(v, key, 1, levels)
        elif key not in ("skalov_attack_bonus", "skalov_range_bonus") and type(value) is not bool:
            for v in values:
                integer(v, key, 0, 2**63 - 1)
    for key in (
        "recovery_band_size",
        "recovery_slots_per_camp",
        "recovery_slots_per_factory",
        "recovery_training_percent",
        "wall_unlock_count",
        "match_level_step",
        "small_refill",
    ):
        integer(params[key], key, 1)
    action_parameters(t, params)
    for key in ("daily_band_starts", "league_min_honor"):
        values = params[key]
        require(values[0] > 0 and values == sorted(set(values)), key)
    require(params["daily_band_starts"][-1] <= levels, "daily_band_starts")
    require(params["league_season_seconds"] % 86400 == 0, "league_season_seconds")
    integer(params["crate_required_wins"], "crate_required_wins", 1, 6)
    require(sum(params["crate_percent"]) == 100, "crate_percent")
    require(all(v > 0 for v in params["crate_quantities"]), "crate_quantities")
    for item in params["crate_items"]:
        require(str(item) in CRAFTED | {"0", "4000", "4008"}, "crate_items")
    references(params["boosted_drop_items"], MATERIALS, "boosted_drop_items", True)
    for chance in params["boosted_drop_chances"]:
        integer(chance, "boosted_drop_chances", 0, 100)
    references(params["daily_material_items"], CRAFTED, "daily_material_items", True)
    references(params["daily_ranked_items"], {"4807", "4808"}, "daily_ranked_items", True)


def catalog(t, params=None, *, allow_legacy_honor=False):
    params = params or {}
    for key, table in t.items():
        if key not in ("available", "inventory", "energy_recover_seconds"):
            require(type(table) is dict and table, key)
    for section, keys in ROWS.items():
        for key, row in t[section].items():
            path = f"{section}.{key}"
            purchased = section == "shop" and key not in t["special_items"]
            fields(row, keys + (" cost" if purchased else ""), path)
            for k, v in row.items():
                where = f"{path}.{k}"
                if k in ("heavy", "no_bonuses"):
                    require(type(v) is bool, where)
                elif k in ("min_level", "level"):
                    integer(v, where, 0, len(t["levels"]))
                elif k in ("unlock_price", "experience", "attack", "distance", "speed", "ability"):
                    integer(v, where)
                elif k in ("health", "quantity", "price_real", "max_energy", "min_descent"):
                    integer(v, where, 1)
                elif k in ("special_probability", "probability"):
                    integer(v, where, 0, 100)
                elif k == "seconds":
                    integer(v, where, 1, MAX_SECONDS)
                elif k == "cost":
                    # The research order and recursive material quote only
                    # account for coins, fuel and iron as recipe inputs.
                    crafted = section == "training" and 2050 <= int(key) < 2071
                    currencies = RESOURCES if section == "research" or crafted else MONEY
                    amounts(
                        v,
                        currencies,
                        where,
                        required=section not in ("recipes", "upgrades", "research"),
                    )
                elif k == "items":
                    amounts(v, MATERIALS, where, low=1)
                    require(row["cost"] or v, path + ".cost/items")
                elif k == "research":
                    if section == "upgrades":
                        references(v, t["research"], where)
                    else:
                        reference(v, t["research"], where, zero=True)
                elif k == "awards" and section != "buildings":
                    awards(v, t, where, required=section != "quests" or row["parents"] != [9999])

    for name in ("prices", "sales", "population", "plots", "resources"):
        for key, amount in t[name].items():
            integer(amount, f"{name}.{key}", int(name == "plots"))
    integer(t["energy_recover_seconds"], "energy_recover_seconds", 1)
    amounts(
        t["inventory"],
        t["special_items"].keys() | {"4008", *TRUCES},
        "inventory",
    )
    for plot, path in entries(t["available"], "available", 1, 512):
        integer(plot, path, 1, 32768)
    require(len(set(t["available"])) == len(t["available"]), "available (duplicate plot)")
    require(t["plots"].keys() <= set(map(str, t["available"])), "plots outside available land")
    for key, row in t["stats"].items():
        for field, cap in (
            ("health", 1000000),
            ("attack", 100000),
            ("distance", 64),
            ("speed", 32),
        ):
            integer(row[field], f"stats.{key}.{field}", int(field == "health"), cap)
    if params:
        shared_parameters(t, params)
    speedup(t["curve"], params)
    offers(t, params)
    production(t)
    upgrades(t)
    progression(t)
    rewards(t, allow_legacy_honor=allow_legacy_honor)


def runtime_pricing(exchange, curve):
    return {
        "resources": exchange,
        **{k + "_bits": struct.unpack("!I", struct.pack("!f", v))[0] for k, v in curve.items()},
    }


def runtime(t):
    """Expand linked shop cards and reproduce the original single-precision quote curve."""
    t.pop("facilities")  # Compiled to Rust constants and construction terms.
    t["pricing"] = runtime_pricing(t.pop("exchange"), t.pop("curve"))
    for key, b in t["buildings"].items():
        t["shop"][key] = {k: v for k, v in b.items() if k not in ("awards", "times")}
    for key, item in t["shop"].items():
        if key in t["special_items"]:
            item["cost"] = t["special_items"][key]["cost"]
        if key in t["buildings"] or 3000 <= int(key) < 4000:
            t["prices"].setdefault(key, item["cost"].get("playMoney", 0))
        if key in t["stats"]:
            stats = t["stats"][key]
            item["ability"] = stats["ability"]
            if int(key) < 3000:
                item["stats"] = {k: stats[k] for k in ("health", "attack", "distance", "speed")}
                item["stats"]["population"] = t["population"][key] if int(key) >= 2000 else 0
    for table in ("levels", "recipes"):
        for key, row in t[table].items():
            row["id"] = int(key)
    t["levels"] = sorted(t["levels"].values(), key=lambda row: row["id"])
    return t
