"""Find defence alternatives that turn a verified loss into a win with official settlement labels."""

import argparse
import gzip
import json
from collections import defaultdict
from pathlib import Path

if __package__:
    from .prepare_raid_choices import merge_decisions, records
else:
    from prepare_raid_choices import merge_decisions, records


def rescue_groups(rows, *, min_opponents=1, before_first_star=False):
    """Keep all tied winning actions. Require a win against every observed opponent.

    Input is a stream of native v4 menus enriched with start_digest(position, mission).
    Different command prefixes at the same reply are independent decisions. A group's
    y values are labels only, never features or evidence about a different prefix.
    """
    if type(min_opponents) is not int or min_opponents < 1:
        raise ValueError("Expected a positive opponent count")
    groups = defaultdict(dict)
    for row in rows:
        if row["split"] != "train":
            raise ValueError("Only training decisions are allowed")
        identity = tuple(row[k] for k in ("start_digest", "prefix", "continuation", "match_parent"))
        if not all(isinstance(v, str) and v.strip() for v in identity):
            raise ValueError("Incomplete decision identity")
        opponent = row["attack_sha256"]
        if not isinstance(opponent, str) or not opponent.strip() or opponent in groups[identity]:
            raise ValueError("Missing or repeated opponent checkpoint")
        n = len(row["actions"])
        played = row["played_index"]
        if (
            type(played) is not int
            or not 0 <= played < n
            or not row.get("local")
            or len(row["courses"]) != n
            or type(row["already_conceded"]) is not int
            or row["already_conceded"] not in range(4)
            or row.get("settled_at_stop") is not None
        ):
            raise ValueError("Invalid native defence decision")
        for stop, stars, immediate in zip(row["stops"], row["y"], row["terminal"], strict=True):
            if (
                stop not in ("terminal", "turn_limit", "repetition", "unplayed")
                or (stop == "terminal") != (stars is not None)
                or (immediate is not None and immediate != stars)
            ):
                raise ValueError("Expected official payouts for terminal actions only")
        (menu,) = merge_decisions([row])
        group = groups[identity]
        if group:
            other = next(iter(group.values()))
            for field in (
                "family",
                "placement",
                "layout_digest",
                "reply",
                "history",
                "x",
                "local",
                "actions",
                "courses",
                "terminal",
                "stock_index",
                "mix_action",
                "budget_before",
                "already_conceded",
                "played_index",
            ):
                if menu[field] != other[field]:
                    raise ValueError(f"Inconsistent {field} at a shared decision")
        group[opponent] = menu
    for group in groups.values():
        menus = list(group.values())
        first = menus[0]
        # Older engines could settle at zero after a star. Keep their recorded payouts.
        if (first["already_conceded"] and before_first_star) or len(menus) < min_opponents:
            continue
        played = first["played_index"]
        before = [m["y"][played] for m in menus]
        if None in before or not any(before):
            continue
        # The native scorer keeps the Mix anchor when it immediately wins.
        if first["terminal"][0] == 0:
            continue
        winners = [i for i in range(len(first["actions"])) if all(m["y"][i] == 0 for m in menus)]
        if winners:
            yield dict(menus=menus, winning_indices=winners)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path, nargs="+")
    parser.add_argument(
        "--before-first-star",
        action="store_true",
        help="Restrict to positions before the first star",
    )
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--min-opponents", type=int, default=1)
    args = parser.parse_args()
    groups = list(
        rescue_groups(
            records(args.inputs),
            min_opponents=args.min_opponents,
            before_first_star=args.before_first_star,
        )
    )
    with gzip.open(args.out, "xt") as out:
        for group in groups:
            print(json.dumps(group, allow_nan=False, separators=(",", ":")), file=out)
    print(f"{len(groups)} decisions with a verified rescue")


if __name__ == "__main__":
    main()
