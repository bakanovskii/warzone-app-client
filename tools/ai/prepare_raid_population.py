"""Freeze chronological, family-disjoint native arena starts from anonymous raid exports.

Pass export directories in completion order. The exporter numbers raids by finish time
within each non-overlapping window. Reserve the latest window for selection and test.
Use --archive for previous training/tuning inputs and --reviewed for evaluation-only
inputs. Repeated NAME=PATH arguments are aggregated under the same report label.
"""

import argparse
import gzip
import hashlib
import json
import re
from collections import Counter, defaultdict
from pathlib import Path
from statistics import median

MINI = "siege-mini-v2-puct24"
# Match the historical layout audit. Ignore frequently edited scenery and barriers.
EXCLUDED = {3001, 3002, 3010, 3011, 1026, 1028}
ALIAS = re.compile(r"(?:unit_[0-9]{6}|player_[1-9][0-9]{0,3})")
FIELDS = frozenset(
    """
ability alias appropriate attack attackers by_trigger construction_stages contents d damaged
destruction_percent direction distance enemy energy entities entropy finish_hint_acknowledged
first_star_shown fog fraction fractions group h headquarters_destroyed health heavy height honor hp
hp_max id inactive_buildings intro kind last_stars level locked log loot loot_divisor map_data messages
min_descent mission mission_id mode model name no_bonuses obstacles opponent own pending pending_deaths
phase profile pvp queue resources result roster route_shortest speed stolen target title triggers type
type_id uid unfinished_buildings units unit_balance_v2 unit_balance_v3 unit_balance_v4 unit_balance_v5
upgraded_guards w width x y zone zones vehicle_skills artillery_blind maneuver_after_shot
""".split()
)
TOKENS = {
    "",
    "online_raid",
    "battle",
    "player",
    "enemy",
    "neutral",
    "unit",
    "building",
    "decor",
    "obstacle",
    "se",
    "sw",
    "ne",
    "nw",
}


def rows(path):
    with (gzip.open if path.suffix == ".gz" else open)(path, "rt") as source:
        yield from map(json.loads, source)


def check_projection(obj, field=None):
    """Fail closed on additions to the anonymous tactical schema."""
    if isinstance(obj, dict):
        for key, value in obj.items():
            if field == "upgraded_guards":
                valid_key = re.fullmatch(r"[0-9]{1,5}", key)
            elif field == "construction_stages":
                valid_key = ALIAS.fullmatch(key)
            else:
                valid_key = key in FIELDS
            if not valid_key:
                raise ValueError("Unexpected field in anonymous projection")
            if (
                key in {"vehicle_skills", "artillery_blind", "maneuver_after_shot"}
                and type(value) is not bool
            ):
                raise ValueError("Invalid vehicle rule flag")
            if (
                key in {"uid", "target", "profile"}
                and value is not None
                and not (isinstance(value, str) and ALIAS.fullmatch(value))
            ):
                raise ValueError("Non-anonymous tactical reference")
            check_projection(value, key)
    elif isinstance(obj, list):
        for item in obj:
            check_projection(item)
    elif (
        isinstance(obj, str)
        and obj not in TOKENS
        and not (ALIAS.fullmatch(obj) or re.fullmatch(r"landing_-?[0-9]{1,3}_-?[0-9]{1,3}", obj))
    ):
        raise ValueError("Unexpected text in anonymous projection")


def validate(position, mission):
    pvp = position["pvp"]
    if (
        mission["title"]
        or mission["opponent"]["name"]
        or pvp["messages"]
        or pvp["attackers"]
        or position["log"]
        or position["triggers"]
        or mission["triggers"]
    ):
        raise ValueError("Non-empty private or scripted fields")
    check_projection(position)
    check_projection(mission)
    units = position["units"]
    alive = [u for u in units if u["hp"] > 0 and not u["pending"]]
    if not (
        mission["mission"] == position["mission"] == "online_raid"
        and position["phase"] == "battle"
        and position["result"] is None
        and position["energy"] == 0
        and not position["queue"]
        and not position["pending_deaths"]
        and position["unit_balance_v2"]
        and position["unit_balance_v3"]
        and pvp["intro"] == 14
        and pvp["destruction_percent"] == 50
        and not pvp["headquarters_destroyed"]
        and any(u["own"] for u in alive)
        and sum(not u["own"] and u["id"] == 1000 for u in alive) == 1
        and len({u["uid"] for u in units}) == len(units)
    ):
        raise ValueError("Expected a complete current-rules start after deployment")


def verified(directory):
    report = json.loads((directory / "verification.json").read_text())
    source = rows(directory / "production-replays.jsonl.gz")
    manifest = next(source)
    if manifest != report["manifest"] or manifest["kind"] != "manifest":
        raise ValueError("Verification manifest does not match export")
    status_path = directory / "statuses.jsonl"
    statuses = list(rows(status_path)) if status_path.exists() else None
    expected_count = manifest["statuses"]["exported"]
    if statuses is not None and len(statuses) != expected_count:
        raise ValueError("Incomplete verification statuses")
    rejected = set(report["mismatched_raid_numbers"])
    results = report["verification"][MINI]
    # The early aggregate-only verifier omitted honor-floor exceptions from its rejection list.
    if statuses is None and results.get("compatible_honor_floor", 0):
        raise ValueError("Exact Mini replays require individual verification statuses")
    ids, cases = [], []
    counts = Counter()
    for row in source:
        raid = row["raid"]
        ids.append(raid)
        if len(ids) > expected_count:
            raise ValueError("More replays than declared")
        if statuses is not None:
            number, status = statuses[len(ids) - 1]
            if (
                raid != number
                or status
                not in {"exact", "compatible_honor_floor", "native_mismatch", "payout_mismatch"}
                or (raid in rejected) != (status in {"native_mismatch", "payout_mismatch"})
            ):
                raise ValueError("Verification status does not match replay")
        if row["recorded_defender"] != MINI:
            continue
        if statuses is not None:
            exact = statuses[len(ids) - 1][1] == "exact"
        else:
            exact = raid not in rejected
        counts["mini"] += 1
        counts["exact"] += exact
        if exact and row["bot"] is True:
            validate(row["start"], row["mission"])
            cases.append({"position": row["start"], "mission": row["mission"]})
    if (
        len(ids) != expected_count
        or ids != sorted(set(ids))
        or not rejected.issubset(ids)
        or counts["mini"] != sum(results.values())
        or counts["exact"] != results["exact"]
    ):
        raise ValueError("Export order or verification counts disagree")
    return manifest, cases


def layout(position):
    units = position["units"]
    hq = next(u for u in units if not u["own"] and u["id"] == 1000)
    return frozenset(
        (u["id"], int(u["x"]) - int(hq["x"]), int(u["y"]) - int(hq["y"]), u["w"], u["h"])
        for u in units
        if not u["own"] and u["kind"] in {"building", "decor"} and u["id"] not in EXCLUDED
    )


def views(markers):
    for sx in (-1, 1):
        for sy in (-1, 1):
            yield frozenset((k, sx * x, sy * y, w, h) for k, x, y, w, h in markers)
            yield frozenset((k, sx * y, sy * x, h, w) for k, x, y, w, h in markers)


def footprint_views(markers):
    """Reflect building footprints around the HQ, including mixed odd/even sizes."""
    anchors = [(w, h) for k, x, y, w, h in markers if k == 1000 and x == y == 0]
    if len(anchors) != 1:
        return
    cw, ch = anchors[0]
    for sx, sy in ((1, -1), (-1, 1), (-1, -1)):
        flipped = frozenset(
            (k, x if sx == 1 else cw - w - x, y if sy == 1 else ch - h - y, w, h)
            for k, x, y, w, h in markers
        )
        yield flipped
        yield frozenset((k, y, x, h, w) for k, x, y, w, h in flipped)


def families(layouts):
    """Connected components under any reflected/rotated Jaccard similarity >= 0.8."""
    parent = {}
    index = defaultdict(list)

    def root(key):
        while parent[key] != key:
            parent[key] = parent[parent[key]]
            key = parent[key]
        return key

    for key in dict.fromkeys(layouts):
        parent[key] = key
        for view in (*views(key), *footprint_views(key)):
            # At most floor(size/5) markers can be missing. Probe the rarest ones first.
            rare = sorted(view, key=lambda x: len(index.get(x, ())))[: len(view) // 5 + 1]
            candidates = {old for marker in rare for old in index.get(marker, ())}
            for old in candidates:
                if 9 * len(view & old) >= 4 * (len(view) + len(old)):
                    a, b = root(key), root(old)
                    if a != b:
                        parent[b] = a
        for marker in key:
            index[marker].append(key)
    names = {}
    for key in parent:
        canonical = min(tuple(sorted(v)) for v in views(key))
        label = hashlib.sha256(repr(canonical).encode()).hexdigest()[:16]
        group = root(key)
        names[group] = min(label, names.get(group, label))
    return {key: names[root(key)] for key in parent}


def features(case):
    units = [u for u in case["position"]["units"] if u["hp"] > 0 and not u["pending"]]
    own = [u for u in units if u["own"]]
    xs, ys = [u["x"] for u in own], [u["y"] for u in own]
    return (
        len(own),
        sum(u["hp"] for u in own),
        sum(not u["own"] and u["kind"] == "unit" for u in units),
        max(max(xs) - min(xs), max(ys) - min(ys)),
        case["mission"]["opponent"]["level"],
        tuple(sorted(u["id"] for u in own)),
    )


def deployment(position):
    """Compare placed units, including type, location and upgrades, ignoring alias names."""
    fields = ("own", "id", "x", "y", "w", "h", "hp", "attack", "speed", "distance", "direction")
    units = sorted(tuple(u[k] for k in fields) for u in position["units"])
    return hashlib.sha256(repr(units).encode()).digest()


def summary(metrics):
    n = len(metrics)
    if not n:
        return {"starts": 0}
    columns = list(zip(*metrics, strict=True))
    over = sum(size > 8 for size in columns[0])
    return {
        "starts": n,
        "over_eight": over,
        "over_eight_fraction": over / n,
        "armies": len(set(columns[-1])),
        "medians": dict(
            zip(
                ("attackers", "hp", "guards", "spread", "level"),
                map(median, columns[:-1]),
                strict=True,
            )
        ),
    }


def prepare(exports, archives, reviewed):
    if len(exports) < 2:
        raise ValueError("Need at least two successive export windows")
    windows, samples = [], []
    for path in exports:
        m, cases = verified(path)
        if m["cutoff_ms"] >= m["through_ms"] or (
            windows and windows[-1]["through_ms"] > m["cutoff_ms"]
        ):
            raise ValueError("Export windows overlap or are out of order")
        windows.append(
            {**{k: m[k] for k in ("cutoff_ms", "through_ms")}, "exact_mini_bots": len(cases)}
        )
        samples.extend(cases)
    prior = defaultdict(list)
    deployments = defaultdict(set)
    metrics = defaultdict(list)
    blocked = set()
    for is_training, files in ((True, archives), (False, reviewed)):
        for name, path in files:
            if is_training:
                blocked.add(name)
            elif name in blocked:
                raise ValueError("Archive and review labels must differ")
            previous_count = len(prior[name])
            for row in rows(path):
                old = row.get("c", row)
                prior[name].append(layout(old["position"]))
                deployments[name].add(deployment(old["position"]))
                metrics[name].append(features(old))
            if len(prior[name]) == previous_count:
                raise ValueError("Empty archive")
    keys = [layout(c["position"]) for c in samples]
    group = families([*keys, *(k for seq in prior.values() for k in seq)])
    old_groups = {n: {group[k] for k in seq} for n, seq in prior.items()}
    excluded = set().union(*(old_groups[n] for n in blocked))
    size = windows[-1]["exact_mini_bots"]
    start = len(samples) - size
    middle = start + size // 2
    splits = {}
    used = set()
    drops = Counter()
    # Reserve held-out families before thinning earlier starts. Prior training geometry
    # may recur only in train. Neither steps nor payouts take part in the split.
    for name, lo, hi in (
        ("test", middle, len(samples)),
        ("valid", start, middle),
        ("train", 0, start),
    ):
        splits[name] = []
        for i in range(lo, hi):
            family = group[keys[i]]
            if name != "train" and family in excluded:
                drops[name + "_archive"] += 1
            elif family in used:
                drops[name + "_repeated_family"] += 1
            else:
                used.add(family)
                splits[name].append(
                    dict(
                        samples[i],
                        family=family,
                        raid=int(family[:12], 16),
                        placement="original",
                        split=name,
                    )
                )
        if not splits[name]:
            raise ValueError(f"No independent starts in {name}")
    if len({c["raid"] for s in splits.values() for c in s}) != len(used):
        raise ValueError("Synthetic raid number collision")
    placed = {n: {deployment(c["position"]) for c in s} for n, s in splits.items()}
    report = dict(
        windows=windows,
        dropped=drops,
        population=summary(list(map(features, samples))),
        splits={n: summary(list(map(features, s))) for n, s in splits.items()},
        archives={
            name: dict(
                blocked=name in blocked,
                distribution=summary(metrics[name]),
                overlaps={n: sum(c["family"] in old for c in s) for n, s in splits.items()},
                same_deployment={n: len(cases & deployments[name]) for n, cases in placed.items()},
            )
            for name, old in old_groups.items()
        },
    )
    return splits, report


def write(out, splits, report):
    out.mkdir(mode=0o700, parents=True, exist_ok=False)
    hashes = {}
    for name, records in splits.items():
        path = out / (name + ".gz")
        raw = b"".join(
            (json.dumps(c, separators=(",", ":"), sort_keys=True, allow_nan=False) + "\n").encode()
            for c in records
        )
        data = gzip.compress(raw, compresslevel=3, mtime=0)
        path.write_bytes(data)
        hashes[name] = hashlib.sha256(data).hexdigest()
    (out / "manifest.json").write_text(
        json.dumps(dict(report, sha256=hashes), indent=2, sort_keys=True) + "\n"
    )


def reference(arg):
    name, path = arg.split("=", 1)
    if not re.fullmatch("[a-zA-Z0-9_-]+", name):
        raise ValueError("Expected NAME=PATH")
    return name, Path(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exports", nargs="+", type=Path)
    parser.add_argument("--archive", action="append", type=reference, required=True)
    parser.add_argument("--reviewed", action="append", type=reference, default=[])
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    splits, report = prepare(args.exports, args.archive, args.reviewed)
    write(args.out, splits, report)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
