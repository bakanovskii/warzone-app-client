"""Saved gathering and automatic pickup deadlines for both clock precisions."""

import named_archive
from validate import fields, integer

ORIGINAL = "f74e0bbac01958908b1c26140e294597f906ef1296fdc3f520e51d416b2e2df8"
DELAYS = (
    "production_gather_seconds",
    "upgrade_gather_seconds",
    "bonus_flight_delay_millis",
    "legacy_production_gather_seconds",
    "legacy_bonus_flight_seconds",
)


def terms(params):
    return {"schema": 1, **{key: params[key] for key in DELAYS}}


def validate(row):
    fields(row, "schema " + " ".join(DELAYS), "callbacks")
    integer(row["schema"], "schema", 1, 1)
    for key in DELAYS:
        integer(row[key], key, 1, 2**31 - 1)


def archived(root):
    return named_archive.archived(root, "callbacks", {}, validate)


def verify_release(root, params, previous=None):
    named_archive.verify_release(
        root, terms(params), previous, domain="callbacks", original=ORIGINAL, reader=archived
    )


def compile_callbacks(root, params, out, publish):
    return named_archive.compile_registry(
        root,
        "callbacks",
        terms(params),
        original=ORIGINAL,
        groups={},
        aliases={},
        validate=validate,
        out=out,
        save=publish,
    )
