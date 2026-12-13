#!/usr/bin/env python3
"""Render a saved ai_arena battle to a turn-by-turn GIF."""

import argparse
import json
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
from matplotlib import pyplot as plt
from matplotlib.animation import FuncAnimation, PillowWriter
from matplotlib.lines import Line2D
from matplotlib.patches import Rectangle

LABELS = {
    1000: "Штаб",
    1021: "Турель",
    2001: "Штурм",
    2005: "Ком.",
    2007: "Молот",
    2009: "БМП",
    2011: "СТ-105",
    2015: "СА-1000",
    2017: "Снайп.",
}
ATTACKER = "#4dbaf0"
DEFENDER = "#ff9e55"
TERRAIN = "#273343"


def unit_color(unit):
    if unit.get("own") or unit.get("profile"):
        return ATTACKER
    if unit.get("enemy") or unit.get("fraction") == "enemy":
        return DEFENDER
    return "#a8b4c4"


def plot_unit(ax, unit, offset, fallen):
    x, y = unit["x"] - offset, unit["y"] - offset
    color = unit_color(unit)
    if unit["id"] == 3002:
        ax.add_patch(Rectangle((x - 0.5, y - 0.5), 1, 1, color="#87919f", alpha=0.42))
        return
    if unit["kind"] == "building":
        w, h = unit["w"], unit["h"]
        ax.add_patch(Rectangle((x - w / 2, y - h / 2), w, h, color=color, alpha=0.22))
    else:
        ax.scatter(x, y, color=color, marker="x" if fallen else "o", s=40, zorder=5)
    if fallen:
        return
    label = LABELS.get(unit["id"])
    if label is None and unit["kind"] != "unit":
        return
    ax.text(
        x,
        y - 0.55,
        f"{label or unit['id']} · {unit['hp']}",
        color=color,
        ha="center",
        va="bottom",
        fontsize=8,
        weight="bold",
        zorder=6,
    )


def render(replay, output, fps):
    offset = replay["coordinate_offset"]
    frames = [{"state": replay["initial"], "events": []}, *replay["turns"]]
    all_units = [unit for frame in frames for unit in frame["state"]["units"]]
    xs, ys = ([unit[axis] - offset for unit in all_units] for axis in ("x", "y"))
    bounds = int(min(xs)) - 3, int(max(xs)) + 4, int(min(ys)) - 3, int(max(ys)) + 4
    water = [
        (x - offset, y - offset)
        for x, y, tile in replay["mission"]["map_data"]
        if tile == 7000
        and bounds[0] <= x - offset <= bounds[1]
        and bounds[2] <= y - offset <= bounds[3]
    ]
    fig, ax = plt.subplots(figsize=(9, 6), facecolor="#1c2430", layout="constrained")

    def draw(index):
        ax.clear()
        ax.set_facecolor(TERRAIN)
        frame = frames[index]
        state = frame["state"]
        units = {unit["uid"]: unit for unit in state["units"]}
        deaths = {event["Death"]["uid"] for event in frame["events"] if "Death" in event}
        for x, y in water:
            ax.add_patch(Rectangle((x - 0.5, y - 0.5), 1, 1, color="#30586f"))
        for unit in state["units"]:
            if unit["hp"] > 0 or unit["uid"] in deaths:
                plot_unit(ax, unit, offset, unit["uid"] in deaths)
        for event in frame["events"]:
            if move := event.get("Move"):
                if (unit := units.get(move["uid"])) is not None and move["route"]:
                    path_x, path_y = zip(*move["route"], strict=True)
                    ax.plot(
                        [x - offset for x in path_x],
                        [y - offset for y in path_y],
                        color=unit_color(unit),
                        alpha=0.8,
                        linewidth=1.9,
                        zorder=3,
                    )
            elif (shot := event.get("Attack")) and shot["damage"] > 0:
                attacker, target = units.get(shot["uid"]), units.get(shot["target"])
                if attacker is not None and target is not None:
                    ax.annotate(
                        "",
                        (target["x"] - offset, target["y"] - offset),
                        (attacker["x"] - offset, attacker["y"] - offset),
                        arrowprops={"arrowstyle": "->", "color": "#ffd56b", "alpha": 0.78},
                        zorder=4,
                    )
        xmin, xmax, ymin, ymax = bounds
        ax.set(
            xlim=(xmin, xmax),
            ylim=(ymax, ymin),
            aspect="equal",
            xticks=range(xmin, xmax + 1, 2),
            yticks=range(ymin, ymax + 1, 2),
        )
        ax.tick_params(colors="#acb9c7", labelsize=8)
        ax.grid(alpha=0.22)
        title = "Высадка завершена" if not index else f"Ход {state['energy']}"
        side = {"attack": "атака", "defence": "оборона"}.get(frame.get("side"))
        if side:
            title = f"{title} · {side}"
        if index + 1 == len(frames):
            result = {
                "lose": "победа обороны",
                "win": "победа атаки",
                "repetition": "ничья по повторению",
            }.get(replay["result"], "достигнут лимит ходов")
            title = f"{title} · {result}"
        ax.set_title(title, color="#eef3fa", pad=12, loc="left")
        ax.legend(
            handles=[
                Line2D([], [], color=ATTACKER, label="Атака"),
                Line2D([], [], color=DEFENDER, label="Оборона"),
            ],
            loc="upper right",
            facecolor=TERRAIN,
            labelcolor="#eef3fa",
            framealpha=0.87,
        )

    animation = FuncAnimation(fig, draw, frames=len(frames), repeat=False, cache_frame_data=False)
    output.parent.mkdir(parents=True, exist_ok=True)
    animation.save(output, writer=PillowWriter(fps=fps), dpi=105)
    plt.close(fig)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("replay", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--fps", type=float, default=1)
    args = parser.parse_args()
    if not 0 < args.fps <= 12 or args.output.suffix.lower() != ".gif":
        parser.error("Provide a GIF path and a frame rate between 0 and 12")
    replay = json.loads(args.replay.read_text(encoding="utf-8"))
    if replay.get("format") != "warzone-native-raid-replay-v1" or not replay.get("turns"):
        parser.error("Use a battle file recorded by ai_arena")
    render(replay, args.output, args.fps)


if __name__ == "__main__":
    main()
