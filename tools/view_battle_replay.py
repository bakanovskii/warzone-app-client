#!/usr/bin/env python3
"""Package an arena replay and its interactive viewer into a standalone HTML file."""

import argparse
import json
import subprocess
from pathlib import Path


def search_rows(lines, replay):
    for line in lines:
        game = json.loads(line)
        if game.get("battle_number") != replay.get("battle_number"):
            continue
        fields = ("suite", "layout", "objective", "result", "coordinate_offset")
        if game.get("format") not in ("warzone-self-play-v1", "warzone-self-play-duel-v1"):
            continue
        if any(game.get(key) != replay.get(key) for key in fields):
            continue
        decisions = game["decisions"]
        if len(decisions) != len(replay["turns"]):
            continue
        rows = []
        for decision, turn in zip(decisions, replay["turns"], strict=True):
            actions, visits, chosen = (decision[key] for key in ("actions", "visits", "selected"))
            if (
                decision["side"] != turn.get("side")
                or len(actions) != len(visits)
                or not 0 <= chosen < len(actions)
                or actions[chosen] != turn.get("action")
            ):
                break
            ranked = sorted(
                range(len(visits)), key=lambda i: (visits[i], i == chosen), reverse=True
            )
            top = [i for i in ranked[:6] if visits[i] > 0]
            if top and chosen not in top:
                top[-1] = chosen
            rows.append(
                {
                    "visits": sum(visits),
                    "options": [
                        {"action": actions[i], "visits": visits[i], "played": i == chosen}
                        for i in top
                    ],
                }
            )
        else:
            return rows
    return None


def load_search(path, replay):
    if path.suffix != ".zst":
        with path.open("rb") as source:
            return search_rows(source, replay)
    with subprocess.Popen(["zstd", "-qdc", path], stdout=subprocess.PIPE) as source:
        rows = search_rows(source.stdout, replay)
        source.stdout.close()
        if source.wait() and rows is None:
            raise ValueError(f"Failed to decompress the search log: {path}")
        return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("replay", type=Path)
    parser.add_argument("--out", type=Path, help="Defaults to the replay path with an .html suffix")
    parser.add_argument("--frame", type=int, default=0, help="Start at this ply (0 is deployment)")
    parser.add_argument("--search-log", type=Path, help="Optional games.jsonl or games.jsonl.zst")
    args = parser.parse_args()
    try:
        replay = json.loads(args.replay.read_text(encoding="utf-8"))
        if replay["format"] != "warzone-native-raid-replay-v1":
            raise ValueError("Expected a native arena replay")
        if not 0 <= args.frame <= len(replay["turns"]):
            raise ValueError("The start frame is outside the replay")
        output = args.out or args.replay.with_suffix(".html")
        if output.suffix.lower() != ".html" or output.resolve() == args.replay.resolve():
            raise ValueError("Use a separate .html output path")
        log = args.search_log or next(
            (
                path
                for path in (
                    args.replay.with_name("games.jsonl"),
                    args.replay.with_name("games.jsonl.zst"),
                )
                if path.is_file()
            ),
            None,
        )
        search = (
            load_search(log, replay)
            if log is not None and any(turn.get("action") is not None for turn in replay["turns"])
            else None
        )
        if args.search_log is not None and search is None:
            raise ValueError("The search log has no matching battle")
        data = json.dumps(
            {"replay": replay, "file": args.replay.name, "frame": args.frame, "search": search},
            ensure_ascii=False,
            separators=(",", ":"),
        ).replace("<", r"\u003c")
        template = Path(__file__).with_name("replay_viewer.html").read_text(encoding="utf-8")
        marker = '<script id="embedded" type="application/json">null</script>'
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(
            template.replace(marker, marker.replace(">null<", f">{data}<")), encoding="utf-8"
        )
    except (OSError, KeyError, TypeError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    print(output.resolve())


if __name__ == "__main__":
    main()
