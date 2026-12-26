#!/usr/bin/env python3
"""Prepare the user's IPA, build release Rust and launch an isolated save."""

import argparse
import hashlib
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import textwrap
from collections import defaultdict
from pathlib import Path

from build import ROOT, build, cargo_target_dir

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument(
    "--profile",
    default="fresh-review101" if (ROOT / "saves/fresh-review101/state.json").is_file() else "main",
    help="Save name, or absolute directory; use a new name for a new game",
)
parser.add_argument("--no-build", action="store_true")
ai = parser.add_mutually_exclusive_group()
ai.add_argument("--ai-train", metavar="DIR", help="Train and save local PvP checkpoints")
ai.add_argument("--ai-lab", metavar="BASELINE_OR_JSON", help="Play a raid in a disposable profile")
ai.add_argument(
    "--ai-demo",
    action="store_true",
    help="Record your training raid locally, including deployment and attack orders",
)
parser.add_argument(
    "--ai-value",
    metavar="VALUE.json",
    help="Play the self-play policy from --ai-lab with this value network",
)
parser.add_argument("--ai-simulations", type=int, help="PUCT visits per defender turn (default 32)")
parser.add_argument(
    "--ai-scenario",
    metavar="SCENARIO",
    help="Use standard, crossfire, headquarters, flank, duel, switchback, breach, salient, screen or strongpoint",
)
puzzles = parser.add_mutually_exclusive_group()
puzzles.add_argument(
    "--ai-puzzle",
    metavar="ID|list|list-basic|list-intermediate|list-hard|list-advanced",
    help="Play a fixed tactical puzzle or list all puzzles",
)
puzzles.add_argument(
    "--ai-puzzle-check",
    metavar="ID|all|basic|intermediate|hard|advanced",
    help="Check a model against solved opening moves without SDL",
)
puzzles.add_argument(
    "--ai-puzzle-editor",
    nargs="?",
    const="mirror-guard-north",
    metavar="ID",
    help="Edit a copy of a puzzle on an isometric grid",
)
parser.add_argument("--puzzle-file", type=Path, help="Open a local puzzle draft JSON")
parser.add_argument(
    "--puzzle-json", action="store_true", help="Print the machine-readable puzzle exam"
)
parser.add_argument(
    "--play-as",
    choices=("attack", "defence"),
    help="Side controlled with the mouse in a tactical puzzle (default: side named in the puzzle)",
)
parser.add_argument("--ai-mode", choices=("headquarters", "raid", "elimination", "pvp"))
args, extra = parser.parse_known_args()
if "--ai-demo-log" in extra or (args.ai_demo and "--ai-demo" not in sys.argv[1:]):
    parser.error("Use the full --ai-demo switch to record a local training raid")
if args.ai_demo:
    if (
        args.ai_puzzle
        or args.ai_puzzle_check
        or args.ai_puzzle_editor
        or args.puzzle_file
        or args.ai_value
        or args.ai_mode not in (None, "pvp")
    ):
        parser.error("--ai-demo uses its own PvP matchup outside puzzles")
    args.ai_lab = str(ROOT / "training/matchups/policy.json")
    args.ai_value = str(ROOT / "training/matchups/value.json")
    args.ai_scenario = args.ai_scenario or "strongpoint"
    args.ai_mode = "pvp"
    if args.ai_simulations is None:
        args.ai_simulations = 24
draft = None
if args.puzzle_file:
    try:
        draft = json.loads(args.puzzle_file.read_text())
        if not isinstance(draft, dict) or not isinstance(draft.get("id"), str):
            parser.error("A puzzle file must contain one position with an ID")
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
    if not (args.ai_puzzle or args.ai_puzzle_check or args.ai_puzzle_editor):
        args.ai_puzzle = draft["id"]
    os.environ["WARZONE_AI_PUZZLE_FILE"] = str(args.puzzle_file.resolve())
if args.ai_puzzle_editor:
    sys.path.insert(0, str(ROOT / "tools/ai"))
    from puzzle_editor import edit_position

    catalog = json.loads((ROOT / "training/tactical-puzzles.json").read_text())
    template = draft or next((r for r in catalog if r["id"] == args.ai_puzzle_editor), None)
    if template is None:
        parser.error("Unknown editor template. Use --ai-puzzle list")
    if args.ai_train or args.ai_scenario or args.ai_mode or args.puzzle_json:
        parser.error("Choose a puzzle template to edit")
    play_args = []
    for flag, value in [
        ("--ai-lab", args.ai_lab),
        ("--ai-value", args.ai_value),
        ("--ai-simulations", args.ai_simulations),
        ("--play-as", args.play_as),
    ]:
        if value is not None:
            play_args.extend((flag, str(value)))
    if args.no_build:
        play_args.append("--no-build")
    edit_position(ROOT, template, args.puzzle_file, play_args)
    sys.exit(0)
puzzle = args.ai_puzzle or args.ai_puzzle_check
levels = {"basic": "Базовые", "intermediate": "Средние", "hard": "Сложные"}
listing = args.ai_puzzle in ("list", "list-advanced", *(f"list-{level}" for level in levels))
if args.play_as and (not args.ai_puzzle or listing):
    parser.error("--play-as requires a playable --ai-puzzle ID")
if args.puzzle_json and not args.ai_puzzle_check:
    parser.error("--puzzle-json requires --ai-puzzle-check")
if puzzle:
    if args.ai_train or args.ai_scenario or args.ai_mode:
        parser.error("A puzzle defines its own map and objective")
    catalog = json.loads((ROOT / "training/tactical-puzzles.json").read_text())
    if draft:
        catalog = [row for row in catalog if row["id"] != draft["id"]] + [draft]
    if listing:
        if hasattr(signal, "SIGPIPE"):
            signal.signal(signal.SIGPIPE, signal.SIG_DFL)
        for level, label in levels.items():
            if args.ai_puzzle not in ("list", "list-advanced", f"list-{level}"):
                continue
            rows = [
                row
                for row in catalog
                if row["difficulty"] == level
                and (args.ai_puzzle != "list-advanced" or row.get("advanced"))
            ]
            if not rows:
                continue
            names = {
                "range": "Дальность",
                "volley": "Совместный залп",
                "charge": "Рывок",
                "escort": "Прикрытие",
                "headquarters": "Штаб",
                "target": "Выбор цели",
                "crossfire": "Перекрёстный огонь",
                "terrain": "Местность",
                "pursuit": "Преследование",
                "perimeter": "Периметр",
                "deployment": "Высадка",
                "objective": "Цель боя",
            }
            iw = max(2, max(len(r["id"]) for r in catalog))
            columns = f"  {{:<{iw}}}  {{:<7}}  {{:<10}}  "
            indent = " " * len(columns.format("", "", ""))
            available = max(24, shutil.get_terminal_size((120, 24)).columns - len(indent))
            print(f"\n{label}\n" + columns.format("ID задачи", "Сторона", "Срок") + "Условие")
            family = None
            series = None
            for row in sorted(rows, key=lambda row: (row["family"], row.get("series", ""))):
                if (row["family"], row.get("series")) != (family, series):
                    family, series = row["family"], row.get("series")
                    group = names.get(family, family)
                    print("\n" + (f"{group} / {series}" if series else group))
                side = "атака" if row["side"] == "attack" else "оборона"
                mode = "полный бой" if row["plies"] is None else f"{row['plies']} п/х"
                lines = textwrap.wrap(row["task"], width=available) or [""]
                print(columns.format(row["id"], side, mode) + ("\n" + indent).join(lines))
        sys.exit(0)
    if puzzle not in {row["id"] for row in catalog} and args.ai_puzzle_check not in (
        "all",
        "advanced",
        "basic",
        "intermediate",
        "hard",
    ):
        parser.error(f"Unknown puzzle {puzzle}. Use --ai-puzzle list")
    if args.ai_lab == "baseline":
        parser.error("The puzzle exam needs a self-play policy and value network")
    args.ai_lab = args.ai_lab or str(ROOT / "training/matchups/policy.json")
    args.ai_value = args.ai_value or str(ROOT / "training/matchups/value.json")
    if args.ai_simulations is None:
        args.ai_simulations = 64
    if args.ai_puzzle:
        args.play_as = args.play_as or next(r["side"] for r in catalog if r["id"] == puzzle)
        if args.play_as == "defence":
            extra = ["--ai-puzzle-defence", *extra]
    args.ai_scenario = args.ai_puzzle
if args.ai_value is not None:
    if args.ai_lab in (None, "baseline"):
        parser.error("--ai-value requires --ai-lab POLICY.json")
    extra = ["--ai-value", args.ai_value, *extra]
if args.ai_simulations is not None:
    if args.ai_value is None or args.ai_simulations < 1:
        parser.error("--ai-simulations requires --ai-value and a positive budget")
    extra = ["--ai-simulations", str(args.ai_simulations), *extra]
if args.ai_lab is None and (args.ai_scenario is not None or args.ai_mode is not None):
    parser.error("--ai-scenario and --ai-mode require --ai-lab")
if args.ai_scenario is not None:
    extra = ["--ai-scenario", args.ai_scenario, *extra]
if args.ai_mode is not None:
    extra = ["--ai-mode", args.ai_mode, *extra]
binary = cargo_target_dir() / "release/warzone-app-client" if args.no_build else build()
if puzzle:
    # The same binary, rules and checkpoint run the exam and the interactive raid.
    exam = subprocess.check_output(
        [
            str(binary),
            "--pack",
            str(ROOT / "assets/pack"),
            "--ai-puzzle-exam",
            puzzle,
            "--ai-lab",
            args.ai_lab,
            "--ai-value",
            args.ai_value,
            "--ai-simulations",
            str(args.ai_simulations),
        ],
        text=True,
    )
    rows = json.loads(exam)
    categories = defaultdict(
        lambda: dict(passed=0, completed=0, tested=0, forced=0, automatic=0, practice=0)
    )
    for row in rows:
        counts = categories[row["family"]]
        if row["status"] == "practice":
            counts["practice"] += 1
        elif row["status"] == "no_solution":
            counts["forced"] += 1
        elif len(row["correct"]) == row["legal"]:
            counts["automatic"] += 1
        else:
            counts["tested"] += 1
            counts["passed"] += int(row["status"] == "pass")
            counts["completed"] += int(
                row["played_result"] == "pass" or row["played_result"] == row["ideal"] == "draw"
            )
    if args.puzzle_json:

        def checksum(path):
            with Path(path).open("rb") as file:
                return hashlib.file_digest(file, "sha256").hexdigest()

        print(
            json.dumps(
                {
                    "format": "warzone-tactical-exam-v1",
                    "simulations": args.ai_simulations,
                    "sha256": {
                        "binary": checksum(binary),
                        "scene": checksum(ROOT / "assets/pack/scene.json"),
                        "policy": checksum(args.ai_lab),
                        "value": checksum(args.ai_value),
                        **({"draft": checksum(args.puzzle_file)} if args.puzzle_file else {}),
                    },
                    "puzzles": rows,
                    "categories": categories,
                },
                ensure_ascii=False,
            )
        )
        sys.exit(0)

    def describe(action, units):
        if action == "hold":
            return "пропуск"
        kind, move = next(iter(action.items()))
        names = {
            1000: "штаб",
            1003: "палатка",
            2001: "штурмовик",
            2005: "командос",
            2007: "Молот",
            2009: "БМП",
            2011: "СТ-105",
            2015: "СА-1000",
            2017: "снайпер",
        }

        def unit(i):
            u = units[i]
            return f"{names.get(u['type'], u['type'])} {u['cell']}"

        actor = unit(move["actor"])
        if kind == "move":
            return f"{actor} → {move['cell']}"
        target = unit(move["target"])
        landing = f" с выходом на {move['cell']}" if kind == "charge" else ""
        return f"{actor} атакует {target}{landing}"

    for row in rows:
        if row["status"] == "practice":
            print(f"{row['id']}  Свободный бой  ·  {row['task']}")
            print(f"  Первый ход ИИ — {describe(row['selected'], row['units'])}.")
            continue
        status = {
            "pass": "Выполнено",
            "miss": "Промах",
            "no_solution": "Нет решения в заданный срок",
        }[row["status"]]
        print(f"{row['id']}  {status}  ·  {row['task']}")
        print(
            f"  ИИ — {describe(row['selected'], row['units'])}. Подходящих ходов {len(row['correct'])}/{row['legal']}."
        )
        ideal = {"attack": "атака", "defence": "оборона", "draw": "ничья"}[row["ideal"]]
        print(f"  Идеальный исход по условию — {ideal}. Срок — {row['plies']} полуход(а).")
        if proof := row.get("endgame"):
            outcome = {"attack": "атака", "defence": "оборона", "draw": "ничья"}[proof["ideal"]]
            print(f"  Без лимита ходов — {outcome}, полный граф из {proof['positions']} позиций.")
        if outcome := row.get("played_result"):
            label = {"pass": "выполнено", "draw": "ничья", "miss": "сорвано"}[outcome]
            print(f"  Розыгрыш модели до конца — {label}, полуходов {len(row['played_line'])}.")
        if row["status"] == "miss":
            if row["continuation"]:
                # Only the selected actor may have changed cells on the first action.
                after = [dict(u) for u in row["units"]]
                if row["selected"] != "hold":
                    move = next(iter(row["selected"].values()))
                    if "cell" in move:
                        after[move["actor"]]["cell"] = move["cell"]
                print(f"  Ответ соперника — {describe(row['continuation'][0], after)}.")
            print(f"  Проверенный ход — {describe(row['correct'][0], row['units'])}.")
    if args.ai_puzzle_check:
        for family, counts in sorted(categories.items()):
            n = counts["tested"]
            k = counts["passed"]
            rate = f"{k}/{n} ({k / n:.0%})" if n else "—"
            print(
                f"{family:14} первый ход {rate:14} до конца {counts['completed']}/{n}  цель недостижима {counts['forced']}, "
                f"любые ходы {counts['automatic']}, свободные {counts['practice']}"
            )
        sys.exit(0)
    print(
        "Ты играешь за оборону. Выбери бойца гарнизона мышью. F8 — ход модели за тебя."
        if args.play_as == "defence"
        else "Ты играешь за атаку. F8 — показать ход модели на карте.",
        flush=True,
    )
if args.ai_train is not None:
    os.execv(
        binary, [str(binary), "--pack", str(ROOT / "assets/pack"), "--ai-train", args.ai_train]
    )
if args.ai_lab is not None:
    if args.ai_demo:
        if args.no_build:
            try:
                options = subprocess.check_output([binary, "--help"], stderr=subprocess.STDOUT)
            except (OSError, subprocess.CalledProcessError):
                options = b""
            if b"--ai-demo-log" not in options:
                parser.error("Обнови клиент запуском --ai-demo без --no-build")
        # A demonstration has one recorder. The usual playtest logs contain
        # the garrison's choices and cannot stand in for the player's orders.
        os.environ.pop("WARZONE_AI_RECORD", None)
        records = ROOT / ".local/ai-lab/demos"
        try:
            records.mkdir(parents=True, exist_ok=True)
            path = Path(tempfile.mkdtemp(dir=records, prefix="raid-")) / "orders.jsonl"
            extra = ["--ai-demo-log", str(path), *extra]
        except OSError as error:
            print(f"Запись атаки недоступна, игра продолжится без неё. {error}", file=sys.stderr)
    else:
        os.environ.setdefault("WARZONE_AI_TRACE", "1")
    if not args.ai_demo and args.ai_lab != "baseline":
        records = ROOT / ".local/ai-lab/playtests"
        records.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(
            dir=records, prefix="raid-", suffix=".jsonl", delete=False
        ) as record:
            os.environ["WARZONE_AI_RECORD"] = record.name
        print(f"AI playtest: {record.name}", flush=True)
    with tempfile.TemporaryDirectory(prefix="warzone-ai-lab-") as scratch:
        sys.exit(
            subprocess.call(
                [
                    str(binary),
                    "--pack",
                    str(ROOT / "assets/pack"),
                    "--profile",
                    scratch,
                    "--ai-lab",
                    args.ai_lab,
                    *extra,
                ]
            )
        )
profile = Path(args.profile)
if not profile.is_absolute():
    if profile.name != args.profile or args.profile in (".", ".."):
        parser.error("Use a simple save name or absolute directory")
    profile = ROOT / "saves" / profile
pack = ROOT / "assets/pack"
if profile == ROOT / "saves/main" and (ROOT / "assets/legacy-main/scene.json").is_file():
    pack = ROOT / "assets/legacy-main"
if profile.name == "fresh-review101" or pack.name == "legacy-main":
    # Keep historical profiles readable, but make an implicit choice visible.
    scene_id = hashlib.sha256((pack / "scene.json").read_bytes()).hexdigest()[:12]
    print(f"Local profile {profile} uses {pack} (scene {scene_id})", file=sys.stderr)
os.environ["SDL_VIDEO_X11_WMCLASS"] = "warzone-client"
os.environ["SDL_VIDEO_WAYLAND_WMCLASS"] = "warzone-client"
os.execv(binary, [str(binary), "--pack", str(pack), "--profile", str(profile), *extra])
