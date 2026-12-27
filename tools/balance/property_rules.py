"""Settlement terms for land purchases and repairs, independent of production."""

from struct import pack, unpack

import named_archive
from registry import engine_ids
from validate import amounts, bonus, fields, integer, require

ORIGINAL = "3f1c87b65dc1917dcc7a9987139571fae8791f1e16b28dc8621ddf027c549897"
GROUPS = {"plots": "plots", "repairs": "repairs"}


def terms(tables, params):
    return {
        "schema": 1,
        "playMoney": tables["exchange"]["playMoney"],
        "plot_payment_percent": params["plot_payment_percent"],
        "plots": tables["plots"],
        "building_repair_millis": params["building_repair_millis"],
        "repairs": tables["repairs"],
    }


def validate(row):
    fields(
        row,
        "schema playMoney plot_payment_percent plots building_repair_millis repairs",
        "property",
    )
    integer(row["schema"], "schema", 1, 1)
    integer(row["plot_payment_percent"], "plot_payment_percent", 1, 100)
    integer(row["building_repair_millis"], "building_repair_millis", 1)
    fields(row["playMoney"], "quantity price_real", "playMoney")
    for key, amount in row["playMoney"].items():
        integer(amount, key, 1)
    ids = engine_ids()
    amounts(row["plots"], set(ids["plots"]), "plots", required=True, low=1)

    # Check the whole price before discount. The client converts through f32
    # and rejects any result that rounds up to the signed 32-bit boundary.
    def single(n):
        return unpack("!f", pack("!f", n))[0]

    for key, cash in row["plots"].items():
        units = single(single(cash) * single(row["playMoney"]["quantity"]))
        require(
            single(units / single(row["playMoney"]["price_real"])) < 2**31,
            f"plot {key} coin conversion",
        )
    repairs = row["repairs"]
    require(type(repairs) is dict and repairs and repairs.keys() <= set(ids["repairs"]), "repairs")
    for key, reward in repairs.items():
        bonus(reward, f"repairs.{key}", {"experience"})


def archived(root):
    return named_archive.archived(root, "property", GROUPS, validate)


def verify_release(root, current, previous=None):
    named_archive.verify_release(
        root, current, previous, domain="property", original=ORIGINAL, reader=archived
    )


def compile_property(root, tables, params, aliases, out, publish):
    aliases = {"plots": aliases["plots"], "repairs": aliases["buildings"]}
    return named_archive.compile_registry(
        root,
        "property",
        terms(tables, params),
        original=ORIGINAL,
        groups=GROUPS,
        aliases=aliases,
        validate=validate,
        out=out,
        save=publish,
    )
