"""Published achievement payouts and obstacle clearing terms."""

import named_archive
from registry import engine_ids
from validate import MAX_SECONDS, achievement_tiers, fields, integer, obstacle_rewards, require

ORIGINAL = "c830e3e2ddfb49662398cd00746b040ac9356d3d6d016eec53939d40a0bb6c6d"
GROUPS = {"achievements": "achievements", "obstacles": "obstacles"}


def terms(tables, params):
    return {
        "schema": 1,
        "obstacle_clear_seconds": params["obstacle_clear_seconds"],
        "achievements": tables["achievements"],
        "obstacles": tables["obstacles"],
    }


def validate(row):
    fields(row, "schema obstacle_clear_seconds achievements obstacles", "progression")
    integer(row["schema"], "schema", 1, 1)
    integer(row["obstacle_clear_seconds"], "obstacle_clear_seconds", 1, MAX_SECONDS)
    ids = engine_ids()
    for group in GROUPS:
        rows = row[group]
        require(type(rows) is dict and rows and rows.keys() <= set(ids[group]), group)
    for key, tiers in row["achievements"].items():
        achievement_tiers(key, tiers)
    for key, drops in row["obstacles"].items():
        obstacle_rewards(key, drops)


def archived(root):
    return named_archive.archived(root, "progression", GROUPS, validate)


def verify_release(root, current, previous=None):
    named_archive.verify_release(
        root, current, previous, domain="progression", original=ORIGINAL, reader=archived
    )


def compile_progression(root, tables, params, aliases, out, publish):
    return named_archive.compile_registry(
        root,
        "progression",
        terms(tables, params),
        original=ORIGINAL,
        groups=GROUPS,
        aliases=aliases,
        validate=validate,
        out=out,
        save=publish,
    )
