"""Validate the balance directory and emit the two Cargo build inputs."""

import argparse
import hashlib
import json
import tempfile
from contextlib import contextmanager
from copy import deepcopy
from pathlib import Path

import callback_rules
import campaign_rules
import history
import jobs
import progression_rules
import property_rules
import raid_rules
import registry
from names import TABLES, Names
from reader import read
from validate import OFFLINE_V2_PRICES, catalog, parameter, runtime, server_parameters

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1] / "config" / "balance"


def encode(value):
    return json.dumps(value, allow_nan=False, sort_keys=True, separators=(",", ":")).encode()


def exact(actual, expected, location):
    diff = set(actual) ^ set(expected)
    if diff:
        raise ValueError(f"{location}: missing or unknown keys {sorted(diff)}")


def documents(root, scope, files):
    directory = root / scope
    paths = {p.relative_to(root).as_posix() for p in directory.rglob("*.yml")}
    paths.discard("shared/ids.yml")
    for path in directory.rglob("*.yaml"):
        raise ValueError(f"{path}: use the .yml extension")
    catalogs = {p for p in paths if scope == "shared" and len(Path(p).parts) == 2}
    exact(paths - catalogs, files, scope)
    docs = {path: read(root / path) for path in sorted(paths)}
    names = Names()
    for path, data in docs.items():
        names.declare(data.pop("ids", {}), path)
        if path in catalogs:
            schema = data.pop("schema", None)
            if type(schema) is not int or schema != 1 or not data:
                raise ValueError(f"{path}: expected schema 1 and at least one table")
    return docs, names, sorted(catalogs)


def facility_constants(policy):
    yield "pub mod facility {"
    for role, number in policy["roles"].items():
        yield f"pub const {role.upper()}: u32 = {number};"
    yield f"pub const BLOCKED_SALES: &[u32] = &{policy['blocked_sales']};"
    pairs = ", ".join(f"({k},{v})" for k, v in policy["mercenary_sources"].items())
    yield f"pub const MERCENARY_SOURCES: &[(u32,u32)] = &[{pairs}];"
    yield "}"


@contextmanager
def validated_outputs(directory):
    """Leave every prior Cargo input intact if a later archive fails validation."""
    if directory is None:
        yield None
        return
    directory.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        staged = Path(tmp)
        yield staged
        for generated in sorted(staged.iterdir()):
            destination = directory / generated.name
            if not destination.exists() or destination.read_bytes() != generated.read_bytes():
                generated.replace(destination)


def compile_rules(
    root,
    scope,
    out=None,
    *,
    snapshot=None,
    labels=None,
    publish=False,
    publish_raid=False,
    publish_property=False,
    publish_progression=False,
    publish_callbacks=False,
    publish_campaign=False,
    publish_production=False,
    diff_baseline=False,
):
    private = scope == "server"
    types = json.loads((HERE / "types.json").read_bytes())
    files = {path for path in types if path.startswith(scope + "/")}
    docs, names, catalogs = documents(root, scope, files)
    params = {}
    constants = []
    for path in sorted(files):
        values = names.parameters(docs[path], path)
        # Older releases had a fixed set of v2 receipts. Reconstruct only
        # the previous catalog, and only if the entire schema predates history.
        if (
            diff_baseline
            and path == "shared/parameters/consumables.yml"
            and OFFLINE_V2_PRICES.keys().isdisjoint(values)
        ):
            values.update({key: [price] for key, price in OFFLINE_V2_PRICES.items()})
        if diff_baseline and path == "server/bots.yml":
            # Older builds extended the deployment contour around bot HQs.
            values.pop("bot_hq_min_landing_distance", None)
        if diff_baseline and path == "server/raid.yml":
            # Before 0.7.7 bot raids had a fixed cooldown.
            values.setdefault("auto_raid_bot_jitter_ms", 0)
        if diff_baseline and path == "shared/parameters/battle.yml":
            # Only the previous catalog may predate star-based revenge refunds.
            values.setdefault("revenge_refund_percent", [0, 100, 100, 100])
        exact(values, types[path], path)
        for key, value in values.items():
            if key in params:
                raise ValueError(f"{path}: duplicate {key}")
            kind = types[path][key]
            parameter(kind, value, f"{path}.{key}")
            params[key] = value
            literal = json.dumps(value)
            if kind.startswith("&["):
                literal = "&" + literal
            constants.append(f"pub const {key.upper()}: {kind} = {literal};")
    with validated_outputs(out) as staged:
        tables = {}
        if private:
            exact(names.groups, {"units"}, "server ids")
            server_parameters(params)
        else:
            for path in catalogs:
                data = docs[path]
                for key, values in data.items():
                    if key in tables:
                        raise ValueError(f"{path}: duplicate table {key}")
                    tables[key] = values
            exact(
                tables,
                [
                    *TABLES,
                    "levels",
                    "curve",
                    "exchange",
                    "resources",
                    "energy_recover_seconds",
                    "available",
                    "archived_quests",
                    "facilities",
                ],
                "tables",
            )
            # Published snapshots from before the YML registry have no ids.yml.
            # Only a read-only comparison can use the engine's approved baseline.
            contract = root / "shared/ids.yml"
            if diff_baseline and not contract.exists():
                ids = registry.engine_ids()
            else:
                ids = registry.resolve(contract, names, tables)
            names.bind(tables, ids)
            for table, keys in ids.items():
                exact(tables[table], keys, table)
            policy = tables["facilities"]
            constants.extend(facility_constants(policy))
            catalog(tables, params, allow_legacy_honor=diff_baseline)
            raid_versions = raid_rules.compile_raid(
                root, tables, params, names.groups["buildings"], staged, publish_raid
            )
            if staged:
                # The exact evaluator and tariff IDs compiled into both binaries
                # must participate in the save migration check, even at fixed prices.
                (staged / "raid_versions.rs").write_text("\n".join(raid_versions) + "\n")
                constants.append('include!(concat!(env!("OUT_DIR"), "/raid_versions.rs"));')
            constants.extend(
                property_rules.compile_property(
                    root, tables, params, names.groups, staged, publish_property
                )
            )
            constants.extend(
                campaign_rules.compile_campaign(
                    root, tables, params, names.groups, staged, publish_campaign
                )
            )
            constants.extend(
                callback_rules.compile_callbacks(root, params, staged, publish_callbacks)
            )
            constants.extend(
                progression_rules.compile_progression(
                    root, tables, params, names.groups, staged, publish_progression
                )
            )
            orders = jobs.terms(tables, params)
            if publish_production:
                print("Production archive", jobs.publish(root, orders, names.groups))
            constants.append(f'pub const PRODUCTION_RULESET: &str = "{history.version(orders)}";')
            constants.append(f'pub const LEGACY_PRODUCTION_RULESET: &str = "{jobs.LEGACY}";')
            tariff = history.construction(tables, params)
            if publish:
                print(
                    "Construction archive", history.archive(root, tariff, names.groups["buildings"])
                )
            constants.append(f'pub const CONSTRUCTION_RULESET: &str = "{history.version(tariff)}";')
            constants.append(
                f'pub const LEGACY_CONSTRUCTION_RULESET: &str = "{history.LEGACY_CONSTRUCTION}";'
            )
            constants.append(
                f"pub const ENERGY_RECOVER_SECONDS: i64 = {tables['energy_recover_seconds']};"
            )
            constants.append(f"pub const PLAYER_MAX_LEVEL: i64 = {len(tables['levels'])};")
        if labels is not None:
            labels.update(names.groups)
        if snapshot is not None:
            snapshot.update(tables, parameters=params)
        digest = hashlib.sha256(encode([1, tables, params])).hexdigest()
        constants.append(f'pub const BALANCE_HASH: &str = "{digest}";')
        if not private:
            constants.append(f'pub const BALANCE_MARKER: &str = "wz-balance-{digest}";')
        if staged:
            if not private:
                (staged / "production.json").write_bytes(jobs.registry(root, orders))
                (staged / "construction.json").write_bytes(encode(history.registry(root, tariff)))
                view = runtime(deepcopy(tables))
                view["mission_ids"] = ids["missions"]
                (staged / "balance.json").write_bytes(encode(view))
            (staged / "tuning.rs").write_text("\n".join(constants) + "\n", encoding="utf-8")
    return digest


def review_diff(before, after, scope, labels):
    # Compare resolved records by ID. Renaming a label alone has no effect.
    for table in sorted(before.keys() | after.keys()):
        path = f"{scope}.{table}"
        if table not in TABLES or table == "missions":
            yield from differences(before.get(table), after.get(table), path)
            continue
        by_id = {
            str(number): name
            for group in TABLES[table].split()
            for name, number in labels[group].items()
        }
        left, right = before[table], after[table]
        for key in sorted(left.keys() | right.keys()):
            yield from differences(left.get(key), right.get(key), f"{path}.{by_id.get(key, key)}")


def differences(before, after, path):
    if isinstance(before, dict) and isinstance(after, dict):
        for key in sorted(before.keys() | after.keys()):
            yield from differences(before.get(key), after.get(key), f"{path}.{key}")
    elif isinstance(before, list) and isinstance(after, list) and len(before) == len(after):
        for index, (left, right) in enumerate(zip(before, after, strict=True)):
            yield from differences(left, right, f"{path}[{index}]")
    elif encode(before) != encode(after):
        yield f"{path}  {json.dumps(before)} -> {json.dumps(after)}"


def quest_slots(quest):
    # Q{id}T{index} holds a count or flag, without the target identity.
    return [
        (e["kind"], e["item_id"], None if e["recipes"] is None else sorted(e["recipes"]))
        for e in quest["exercises"]
    ]


def review_transition(before, after, scope):
    """Report concrete replay risks and require evidence for saved variable timers."""
    if before == after:
        return []
    old, new = before["parameters"], after["parameters"]
    params = {name for name in new if old.get(name) != new[name]}
    if scope == "server":
        notes = []
        if any(name.startswith("bot_") for name in params):
            notes.append("Existing bot snapshots need a separate refresh.")
        return notes
    for key, quest in before["quests"].items():
        if key not in after["quests"] or quest_slots(quest) != quest_slots(after["quests"][key]):
            raise ValueError(
                f"quests.{key} changes saved objective slots. Migrate quest progress first"
            )
    # Truces already in inventory carry only the item ID. They may outlive
    # several releases. A price change is safe, a duration change is not.
    if old["truce_hours"] != new["truce_hours"]:
        raise ValueError(
            "truce_hours are fixed for issued inventory IDs. Use a new item ID "
            "or migrate purchased truces before changing their duration"
        )
    # The receipt encodes a one-based row number, including retired offers.
    bank = old["offline_bank_cash"]
    if new["offline_bank_cash"][: len(bank)] != bank:
        raise ValueError("offline_bank_cash is append-only for saved bank receipts")
    for current, prior in (
        ("plot_payment_percent", "plot_payment_history"),
        ("obstacle_clear_seconds", "obstacle_clear_history"),
        ("offline_skalov_price", "offline_skalov_price_history"),
        ("offline_zombie_price", "offline_zombie_price_history"),
        ("offline_scout_zombie_price", "offline_scout_zombie_price_history"),
    ):
        previous = old.get(prior, [])
        retained = new[prior]
        if retained[: len(previous)] != previous:
            raise ValueError(f"{prior} is append-only for saved receipts")
        if new[current] != old[current] and old[current] not in retained:
            raise ValueError(f"append {old[current]} to {prior} before changing {current}")

    if before["facilities"]["roles"] != after["facilities"]["roles"] or (
        before["facilities"]["mercenary_sources"] != after["facilities"]["mercenary_sources"]
    ):
        raise ValueError("A facility identity change requires a reviewed save migration")
    # Collection and cancellation still use today's building-to-recipe links.
    # Keep retired contracts addressable, even when moved off the active cards.
    for section in ("producers", "workshops"):
        for building, old_row in before[section].items():
            new_row = after[section].get(building, {})
            if section == "producers":
                old_row, new_row = old_row["recipes"], new_row.get("recipes", [])
            removed = set(old_row).difference(new_row)
            if removed:
                raise ValueError(
                    f"{section}.{building} cannot remove recipes {sorted(removed)} "
                    "without migrating saved orders"
                )
    changed = {key for key in after if key != "parameters" and after[key] != before.get(key)}
    notes = []
    if any(name.startswith("legacy_") for name in params):
        notes.append("Changed historical receipt values require a save migration review.")
    if changed & {
        "buildings",
        "facilities",
        "training",
        "recipes",
        "research",
        "upgrades",
        "shop",
        "special_items",
        "plots",
        "prices",
        "sales",
        "repairs",
        "curve",
        "exchange",
        "workshops",
    } or any(
        name.startswith(("recovery_", "speedup_", "truce_", "offline_", "legacy_"))
        or name.endswith("_coin_multipliers")
        or name
        in {
            "process_refund_percent",
            "sale_fallback_percent",
            "plot_payment_percent",
            "building_repair_millis",
            "laboratory_extra_unlock_cash",
            "wall_unlock_count",
            "building_limit_level",
        }
        for name in params
    ):
        notes.append("Check paid orders, cancellations and old receipts on a copy of the database.")
    if (
        changed
        & {
            "stats",
            "upgrades",
            "missions",
            "weights",
            "bonuses",
            "destroy",
            "campaign_drops",
        }
        or params.intersection(raid_rules.COMBAT + raid_rules.LOOT)
        or "revenge_refund_percent" in params
        or any(name.startswith("tutorial_raid_") for name in params)
    ):
        notes.append("Check active raids, historic loot distributions and replay results.")
    if changed & {"achievements", "quests", "levels"} or any(
        name.startswith(("league_", "daily_", "crate_")) for name in params
    ):
        notes.append("Check saved progression, active objectives and pending reward claims.")
    return notes


def compare_previous(previous, scope, snapshot, labels, report=None):
    before = {}
    compile_rules(previous, scope, snapshot=before, diff_baseline=True)
    notes = review_transition(before, snapshot, scope)
    if report:
        for change in review_diff(before, snapshot, scope, labels):
            report(change)
        for note in notes:
            report(f"Review: {note}")


def check_release(root, previous=None, *, shared_out=None, report=None):
    """Check both catalogs once. Optional output goes into a private staging directory."""
    exact((p.name for p in root.glob("*.y*ml")), {"manifest.yml"}, "balance root")
    manifest = read(root / "manifest.yml")
    exact(manifest, {"schema", "revision", "shared", "server"}, "manifest")
    if type(manifest["schema"]) is not int or manifest["schema"] != 1:
        raise ValueError("Invalid manifest schema")
    if not isinstance(manifest["revision"], str) or not manifest["revision"].strip():
        raise ValueError("Missing balance revision")
    public, private = {}, {}
    for scope, labels in (("shared", public), ("server", private)):
        snapshot = {}
        digest = compile_rules(
            root, scope, shared_out if scope == "shared" else None, labels=labels, snapshot=snapshot
        )
        if previous:
            compare_previous(previous, scope, snapshot, labels, report)
        if report:
            report(f"{scope} {digest}")
        if manifest[scope] != digest:
            raise ValueError(
                f"Unreviewed {scope} changes. Review the diff, historical receipts, "
                "active orders and replay compatibility before updating manifest.yml"
            )
        if scope == "shared":
            raid_rules.verify_release(root, snapshot, snapshot["parameters"], previous)
            history.verify_release(
                root, history.construction(snapshot, snapshot["parameters"]), previous
            )
            jobs.verify_release(root, jobs.terms(snapshot, snapshot["parameters"]), previous)
            callback_rules.verify_release(root, snapshot["parameters"], previous)
            progression_rules.verify_release(
                root, progression_rules.terms(snapshot, snapshot["parameters"]), previous
            )
            property_rules.verify_release(
                root, property_rules.terms(snapshot, snapshot["parameters"]), previous
            )
            campaign_rules.verify_release(root, snapshot, snapshot["parameters"], previous)
    for name, number in private["units"].items():
        if public["units"].get(name) != number:
            raise ValueError(f"server.ids.units.{name}: must match shared unit ID")
    return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--scope", choices=("shared", "server"))
    parser.add_argument("--out", type=Path)
    parser.add_argument("--diff", type=Path, metavar="OLD_BALANCE_DIR")
    parser.add_argument("--check-release", action="store_true")
    parser.add_argument(
        "--archive-construction",
        action="store_true",
        help="Record a new immutable construction tariff",
    )
    parser.add_argument(
        "--archive-production",
        action="store_true",
        help="Archive production, study and recovery terms",
    )
    parser.add_argument("--archive-raid", action="store_true", help="Archive PvP loot terms")
    parser.add_argument(
        "--archive-property", action="store_true", help="Archive plot and repair terms"
    )
    parser.add_argument(
        "--archive-progression",
        action="store_true",
        help="Archive achievements and obstacle rewards",
    )
    parser.add_argument(
        "--archive-callbacks", action="store_true", help="Archive collection timers"
    )
    parser.add_argument("--archive-campaign", action="store_true", help="Archive campaign terms")
    parser.add_argument(
        "--archive-all", action="store_true", help="Publish all changed settlement terms"
    )
    args = parser.parse_args()
    publish = any(name.startswith("archive_") and enabled for name, enabled in vars(args).items())
    if publish and (args.scope or args.out or args.diff or args.check_release):
        parser.error("archive commands take only --root")
    if args.check_release and (args.scope or args.out):
        parser.error("--check-release checks both scopes and cannot emit build artifacts")
    if args.out and args.diff:
        parser.error("--out and --diff cannot be combined")
    if args.out and not args.scope:
        parser.error("--out requires --scope")
    scopes = [args.scope] if args.scope else ["shared", "server"]
    if publish:
        scopes = ["shared"]
    if args.check_release:
        try:
            reviewed = check_release(args.root, args.diff, report=print if args.diff else None)
            print("Approved balance", reviewed["revision"])
        except (ValueError, KeyError, TypeError, OSError, OverflowError) as exc:
            parser.error(str(exc))
        return
    for scope in scopes:
        try:
            current, labels = {}, {}
            print(
                scope,
                compile_rules(
                    args.root,
                    scope,
                    args.out,
                    snapshot=current if args.diff else None,
                    labels=labels,
                    publish=args.archive_all or args.archive_construction,
                    publish_production=args.archive_all or args.archive_production,
                    publish_raid=args.archive_all or args.archive_raid,
                    publish_property=args.archive_all or args.archive_property,
                    publish_callbacks=args.archive_all or args.archive_callbacks,
                    publish_progression=args.archive_all or args.archive_progression,
                    publish_campaign=args.archive_all or args.archive_campaign,
                ),
            )
            if args.diff:
                compare_previous(args.diff, scope, current, labels, print)
        except (ValueError, KeyError, TypeError, OSError, OverflowError) as exc:
            parser.error(f"{scope}: {exc}")


if __name__ == "__main__":
    main()
