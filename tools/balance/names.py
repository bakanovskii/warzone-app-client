"""Resolve human-readable references before validating and hashing engine tables."""

from invariants import TRUCES
from reader import PLAIN, RESERVED

# A recipe and a building can have the same number. Only the domains listed
# for a field can be used there. Declarations belong to their own catalog.
ENTITIES = "buildings units decor obstacles"
TABLES = {
    "achievements": "achievements",
    "buildings": "buildings",
    "producers": "buildings",
    "workshops": "buildings",
    "stats": ENTITIES,
    "population": ENTITIES,
    "sales": ENTITIES,
    "prices": ENTITIES,
    "repairs": "buildings",
    "obstacles": "obstacles",
    "destroy": "buildings",
    "weights": "buildings",
    "bonuses": "buildings",
    "campaign_drops": "buildings",
    "shop": "units decor items",
    "special_items": "items",
    "inventory": "items",
    "training": "training",
    "research": "research",
    "recipes": "recipes",
    "upgrades": "upgrades",
    "quests": "quests",
    "missions": "missions",
    "plots": "plots",
}
DOMAINS = {group for groups in TABLES.values() for group in groups.split()} | {"abilities"}
TARGETS = {
    "start_mission": "missions",
    "complete_mission": "missions",
    "collect_entity": ENTITIES,
    "clear_junk": ENTITIES,
    "start_recipe": "training recipes",
    "collect_recipe": "training recipes",
    "collect_research": "research",
    "start_research": "research",
    "collect_upgrade": "upgrades",
}
RESOURCES = ("playMoney", "fuel", "iron")
TIERS = ("bronze_top", "bronze_rest", "silver_top", "silver_rest", "gold_top", "gold_rest")
PRIZE = ("banknotes", "small_cans", "full_cans", "zombies", "rotation_a", "rotation_b")


def reference_field(row, name, path):
    if not isinstance(row, dict) or name not in row or "item_id" in row:
        raise ValueError(f"{path}: expected {name} instead of a numeric item_id")
    return row.pop(name)


def field_set(row, keys, path):
    if not isinstance(row, dict) or set(row) != set(keys):
        raise ValueError(f"{path}: expected {', '.join(keys)}")


class Names:
    def __init__(self):
        self.groups = {}

    def declare(self, groups, path):
        if not isinstance(groups, dict):
            raise ValueError(f"{path}: ids must be a mapping")
        for group, entries in groups.items():
            where = f"{path}: ids.{group}"
            if group not in DOMAINS or group in self.groups:
                raise ValueError(f"{where}: unknown or repeated name table")
            if not isinstance(entries, dict) or not entries:
                raise ValueError(f"{where}: empty or invalid name table")
            seen = set()
            for name, number in entries.items():
                if not PLAIN.fullmatch(name) or name.lower() in RESERVED:
                    raise ValueError(f"{where}: invalid name {name}")
                if type(number) is not int or not 0 < number < 2**32 or number in seen:
                    raise ValueError(f"{where}.{name}: invalid or duplicate ID {number}")
                seen.add(number)
            self.groups[group] = entries

    def ref(self, groups, name, path):
        matches = [
            self.groups[group][name]
            for group in groups.split()
            if isinstance(name, str) and name in self.groups.get(group, {})
        ]
        if len(matches) != 1:
            raise ValueError(f"{path}: unknown or ambiguous {groups} reference {name!r}")
        return matches[0]

    def refs(self, groups, names, path):
        if not isinstance(names, list):
            raise ValueError(f"{path}: expected a list of names")
        return [self.ref(groups, name, path) for name in names]

    def keys(self, groups, rows, path):
        if not isinstance(rows, dict):
            raise ValueError(f"{path}: expected named records")
        result = {}
        for name, row in rows.items():
            key = str(self.ref(groups, name, path))
            if key in result:
                raise ValueError(f"{path}.{name}: duplicate ID {key}")
            result[key] = row
        return result

    def optional(self, groups, value, path):
        return 0 if value is None else self.ref(groups, value, path)

    def bind(self, tables, registry):
        # "stats" combines several classes. Keep their distinct ID ranges even
        # when a label is used only in a mixed table (e.g. a mission unit).
        for group, start in (
            ("buildings", 1000),
            ("units", 2000),
            ("decor", 3000),
            ("items", 4000),
            ("obstacles", 8000),
        ):
            for name, number in self.groups.get(group, {}).items():
                if not start <= number < start + 1000:
                    raise ValueError(f"ids.{group}.{name}: unexpected ID {number}")
        if set(self.groups.get("abilities", {}).values()) != {7, 10, 11}:
            raise ValueError("ids.abilities: list the three supported abilities")
        if "banknotes" in self.groups.get("items", {}):
            raise ValueError("ids.items: banknotes is reserved for currency")

        for table, groups in TABLES.items():
            tables[table] = self.keys(groups, tables[table], table)
        self.facilities(tables["facilities"], tables["buildings"])
        missions = {str(mid): key for key, mid in registry["missions"].items()}
        tables["missions"] = {missions[k]: v for k, v in tables["missions"].items()}
        tables["available"] = self.refs("plots", tables["available"], "available")
        for group in ("weights", "bonuses"):
            for name, row in tables[group].items():
                field_set(row, RESOURCES, f"{group}.{name}")
                tables[group][name] = [row[key] for key in RESOURCES]
        for key, row in tables["stats"].items():
            row["ability"] = self.optional("abilities", row["ability"], f"stats.{key}.ability")
        for key, row in tables["producers"].items():
            row["recipes"] = self.refs("recipes", row["recipes"], f"producers.{key}")
        for key, recipes in tables["workshops"].items():
            tables["workshops"][key] = self.refs("training", recipes, f"workshops.{key}")
        for key, row in tables["recipes"].items():
            if row["special_item"] is not None:
                row["special_item"] = self.ref("items", row["special_item"], f"recipes.{key}")
        for table in ("buildings", "shop", "training"):
            for key, row in tables[table].items():
                row["research"] = self.optional(
                    "research", row["research"], f"{table}.{key}.research"
                )
        for table in ("training", "upgrades", "research"):
            for key, row in tables[table].items():
                row["items"] = self.keys("items", row["items"], f"{table}.{key}.items")
        for key, row in tables["training"].items():
            group = "items" if 2050 <= int(key) < 2071 else "units"
            row["output"] = self.ref(group, row["output"], f"training.{key}.output")
        for key, row in tables["research"].items():
            row["unit"] = self.ref("units", row["unit"], f"research.{key}.unit")
            row["entity"] = self.optional("buildings", row["entity"], f"research.{key}.entity")
        for table in ("missions", "research"):
            for key, row in tables[table].items():
                row["parent"] = self.optional(table, row["parent"], f"{table}.{key}.parent")
        for key, row in tables["upgrades"].items():
            row["parents"] = self.refs("upgrades", row["parents"], f"upgrades.{key}.parents")
            row["research"] = self.refs("research", row["research"], f"upgrades.{key}.research")
            for mod in row["modifiers"]:
                group = "training" if mod["kind"] == "recipe" else ENTITIES
                field_set(mod, ("kind", "targets", "values"), f"upgrades.{key}.modifiers")
                mod["ids"] = self.refs(group, mod.pop("targets"), f"upgrades.{key}.modifiers")
        for key, row in tables["quests"].items():
            row["parents"] = self.refs("quests", row["parents"], f"quests.{key}.parents")
            for task in row["exercises"]:
                path = f"quests.{key}.exercises"
                group = TARGETS.get(task["kind"], "")
                task["item_id"] = self.optional(group, reference_field(task, "target", path), path)
                if task["recipes"] is not None:
                    task["recipes"] = self.refs("recipes", task["recipes"], path)
        for table, field in (
            ("levels", "awards"),
            ("quests", "awards"),
            ("missions", "awards"),
            ("special_items", "outputs"),
            ("destroy", None),
            ("campaign_drops", None),
        ):
            for key, row in tables[table].items():
                for drop in row[field] if field else row:
                    path = f"{table}.{key}"
                    drop["item_id"] = self.optional(
                        "items", reference_field(drop, "item", path), path
                    )
        # Retired quests have no gameplay values, but old saves need every tombstone.
        archived = tables.pop("archived_quests")
        if not isinstance(archived, list):
            raise ValueError("archived_quests must list retired IDs")
        for number in archived:
            if type(number) is not int or str(number) in tables["quests"]:
                raise ValueError(f"archived_quests: invalid or repeated ID {number}")
            tables["quests"][str(number)] = {
                "level": 0,
                "parents": [9999],
                "awards": [],
                "exercises": [],
            }

    def facilities(self, policy, buildings):
        field_set(
            policy, ("blocked_sales", "blocked_cancellations", "mercenary_sources"), "facilities"
        )
        # These are engine roles. Resolve each through the existing building dictionary.
        roles = (
            "academy research_center hospital harvester laboratory foreign_ministry "
            "training_ground vehicle_factory warehouse military_warehouse cannon_tower "
            "mercenary_tent mercenary_warehouse mercenary_laboratory"
        )
        policy["roles"] = {
            role: self.ref("buildings", role, "facilities.roles") for role in roles.split()
        }
        for field in ("blocked_sales", "blocked_cancellations"):
            ids = self.refs("buildings", policy[field], f"facilities.{field}")
            if len(set(ids)) != len(ids):
                raise ValueError(f"facilities.{field}: repeated building")
            if field == "blocked_cancellations" and any(str(i) not in buildings for i in ids):
                raise ValueError(f"facilities.{field}: expected purchasable buildings")
            policy[field] = sorted(ids)
        # These map objects can never have a valid deletion receipt.
        if not {1000, 1026, 1027, 1028}.issubset(policy["blocked_sales"]):
            raise ValueError("facilities.blocked_sales: must retain protected map objects")
        sources = policy["mercenary_sources"]
        field_set(
            sources,
            [k for k in policy["roles"] if k.startswith("mercenary_")],
            "facilities.mercenary_sources",
        )
        pairs = self.keys("buildings", sources, "facilities.mercenary_sources")
        for key, name in pairs.items():
            source = self.ref("buildings", name, "facilities.mercenary_sources")
            if key not in buildings or str(source) not in buildings or str(source) in pairs:
                raise ValueError(
                    f"facilities.mercenary_sources: invalid or recursive source {name}"
                )
            pairs[key] = source
        policy["mercenary_sources"] = dict(sorted(pairs.items()))

    def parameters(self, data, path):
        result = {}
        for key, value in data.items():
            if key == "crate_rewards":
                items, quantities, chances = [], [], []
                for row in value:
                    field_set(row, ("item", "quantity", "percent"), key)
                    items.append(
                        0 if row["item"] == "banknotes" else self.ref("items", row["item"], key)
                    )
                    quantities.append(row["quantity"])
                    chances.append(row["percent"])
                result.update(crate_items=items, crate_quantities=quantities, crate_percent=chances)
            elif key == "league_rewards":
                field_set(value, TIERS, key)
                for tier in TIERS:
                    field_set(value[tier], PRIZE, f"{key}.{tier}")
                for column in PRIZE:
                    amounts = [value[tier][column] for tier in TIERS]
                    if column.startswith("rotation_"):
                        amounts = [self.optional("units", name, key) for name in amounts]
                    result["league_" + column] = amounts
            elif key == "truce_offers":
                offers = self.keys("items", value, key)
                if set(offers) != set(TRUCES):
                    raise ValueError(f"{path}.{key}: expected one offer per truce item")
                for row in offers.values():
                    field_set(row, ("hours", "price"), key)
                result["truce_hours"] = [offers[item]["hours"] for item in TRUCES]
                result["truce_prices"] = [offers[item]["price"] for item in TRUCES]
            elif key in ("daily_material_items", "daily_ranked_items", "boosted_drop_items"):
                result[key] = self.refs("items", value, key)
            elif key.startswith("daily_") and key.endswith("_types"):
                result[key] = self.refs(ENTITIES, value, key)
            elif key.startswith("bot_") and key.endswith(("_signature", "_opening")):
                result[key] = self.refs("units", value, key)
            elif key == "bot_guests":
                result["bot_guest_ids"] = self.refs("units", value, key)
            else:
                result[key] = value
        conflicts = (result.keys() & data.keys()) & {
            "bot_guest_ids",
            "crate_items",
            "crate_quantities",
            "crate_percent",
            "truce_prices",
            "truce_hours",
            *("league_" + column for column in PRIZE),
        }
        if conflicts:
            raise ValueError(f"{path}: use named rows instead of {sorted(conflicts)}")
        return result
