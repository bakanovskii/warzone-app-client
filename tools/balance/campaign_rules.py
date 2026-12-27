"""One action price and reward schedule per mission_open."""

import named_archive
from registry import engine_ids
from validate import RESOURCES, awards, bonus, entries, fields, integer, require

ORIGINAL = "edb9de92973f79dc55fda70cb0c844afd76bb11243a27819108f5d4a625bca7b"
# Schema 1 shipped with one energy per action and no price in the receipt.
LEGACY_ACTION_ENERGY = 1
PARAMETERS = (
    "movement_xp_one_in",
    "movement_xp_amount",
    "boosted_drop_items",
    "boosted_drop_chances",
    "boosted_drop_multiplier",
)
GROUPS = {"missions": "missions", "campaign_drops": "buildings"}


def terms(tables, params):
    missions = engine_ids()["missions"]
    return {
        "schema": 2,
        "battle_action_energy": params["battle_action_energy"],
        **{key: params[key] for key in PARAMETERS},
        "missions": {
            str(missions[name]): {k: row[k] for k in ("min_descent", "no_bonuses", "awards")}
            for name, row in tables["missions"].items()
            if name != "pvptutorial_1"
        },
        "campaign_drops": tables["campaign_drops"],
    }


def validate(row):
    ids = engine_ids()
    integer(row.get("schema"), "schema", 1, 2)
    expected = "schema missions campaign_drops " + " ".join(PARAMETERS)
    if row["schema"] == 2:
        expected += " battle_action_energy"
        integer(row.get("battle_action_energy"), "battle_action_energy", 1)
    fields(row, expected, "campaign terms")
    for key in ("movement_xp_one_in", "movement_xp_amount"):
        integer(row[key], key, 1)
    integer(row["boosted_drop_multiplier"], "boosted_drop_multiplier", 1, 100)
    for value, key in entries(row["boosted_drop_chances"], "boosted_drop_chances", 2, 2):
        integer(value, key, 0, 100)
    for value, key in entries(row["boosted_drop_items"], "boosted_drop_items", 2, 2):
        integer(value, key, 4000, 4999)
    for key, mission in row["missions"].items():
        integer(int(key), key, 5000, 5999)
        fields(mission, "min_descent no_bonuses awards", key)
        integer(mission["min_descent"], key, 0, 1000)
        require(type(mission["no_bonuses"]) is bool, key)
        awards(mission["awards"], ids, key, required=False)
    for key, drops in row["campaign_drops"].items():
        integer(int(key), key, 1000, 1999)
        for drop, label in entries(drops, key):
            bonus(drop, label, RESOURCES | {"experience", "item", "honor"}, ids["special_items"])


def archived(root):
    return named_archive.archived(root, "campaign", GROUPS, validate)


def action_energy(row):
    return LEGACY_ACTION_ENERGY if row["schema"] == 1 else row["battle_action_energy"]


def verify_release(root, tables, params, previous=None):
    capacity = min(level["max_energy"] for level in tables["levels"].values())

    def checked(source):
        for digest, row in archived(source):
            cost = action_energy(row)
            if cost > capacity:
                raise ValueError(
                    f"Campaign {digest} costs {cost} energy per action, above the new minimum "
                    f"max_energy of {capacity}. Migrate any open missions on this schedule "
                    "before lowering the cap. Keep the archive for completed receipts."
                )
            yield digest, row

    named_archive.verify_release(
        root, terms(tables, params), previous, domain="campaign", original=ORIGINAL, reader=checked
    )


def compile_campaign(root, tables, params, aliases, out, publish):
    return named_archive.compile_registry(
        root,
        "campaign",
        terms(tables, params),
        original=ORIGINAL,
        groups=GROUPS,
        aliases=aliases,
        validate=validate,
        out=out,
        save=publish,
        normalize=lambda row: {**row, "battle_action_energy": action_energy(row)},
        filename="campaign_terms.json",
    )
