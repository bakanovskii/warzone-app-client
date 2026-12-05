"""Local isometric formation editor for the native tactical puzzle catalogue."""

import json
import math
import os
import subprocess
import sys
import tempfile
import tkinter as tk
from copy import deepcopy
from pathlib import Path
from tkinter import messagebox, ttk

FIELDS = {
    "hp": "Текущие HP",
    "health": "Макс. HP",
    "attack": "Урон",
    "distance": "Дальность",
    "speed": "Скорость",
    "ability": "Способность",
}
PAPER, INK, BLUE = "#f7f7f8", "#21222a", "#002fa7"


def pieces(board):
    for side in ("attack", "defence", "rocks"):
        for i, unit in enumerate(board.get(side, [])):
            if side == "rocks":
                yield (side, i), 8000, *unit
            else:
                yield (side, i), *unit[:3]


def footprint(x, y, definition):
    w, h = definition["width"], definition["height"]
    return {
        (cx, cy)
        for cx in range(x - w // 2, x - w // 2 + w)
        for cy in range(y - h // 2, y - h // 2 + h)
    }


def occupancy(board, defs):
    occupied = {}
    w, h = board["size"]
    for key, tid, x, y in pieces(board):
        for cx, cy in footprint(x, y, defs[str(tid)]):
            if not (0 <= cx < w and 0 <= cy < h):
                raise ValueError("Отряд или препятствие выходит за край поля")
            if (cx, cy) in occupied:
                raise ValueError("Клетка уже занята")
            occupied[cx, cy] = key
    return occupied


def save_copy(path, board):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile("w", dir=path.parent, encoding="utf-8", delete=False) as f:
        temp = Path(f.name)
        try:
            json.dump(board, f, indent=2, ensure_ascii=False)
            f.write("\n")
            f.flush()
            os.fsync(f.fileno())
        except BaseException:
            temp.unlink(missing_ok=True)
            raise
    try:
        temp.replace(path)
    finally:
        temp.unlink(missing_ok=True)


def edit_position(root, template, draft, play_args):
    directory = root / ".local/ai-lab/positions"
    name = Path(template["id"]).name
    path = draft.resolve() if draft else directory / f"{name}.json"
    board = json.loads(path.read_text()) if path.is_file() else deepcopy(template)
    scene = json.loads((root / "assets/pack/scene.json").read_text())
    defs = scene["combat"]["defs"]
    ratio = scene["projection"]["half_height"] / scene["projection"]["half_width"]
    window = tk.Tk()
    window.title(f"Редактор позиций · {board['id']}")
    window.geometry("980x660")
    window.minsize(700, 560)
    window.configure(bg=PAPER)
    window.columnconfigure(0, weight=1)
    window.rowconfigure(1, weight=1)
    ttk.Label(window, text=board["id"], font=("Helvetica", 19, "bold"), background=PAPER).grid(
        row=0, column=0, sticky="w", padx=18, pady=12
    )
    panel = ttk.Frame(window, padding=14)
    panel.grid(row=1, column=1, sticky="ns")
    canvas = tk.Canvas(window, bg=PAPER, highlightthickness=0)
    canvas.grid(row=1, column=0, sticky="nsew")
    footer = ttk.Frame(window, padding=10)
    footer.grid(row=2, column=0, columnspan=2, sticky="ew")
    status = tk.StringVar(
        value="Перетащи отряд на клетку. Контур показывает дальность прямого выстрела."
    )
    title = tk.StringVar()
    ttk.Label(panel, textvariable=title, wraplength=220, font=("Helvetica", 12, "bold")).pack(
        anchor="w", pady=(0, 12)
    )
    fields = {}
    for key, label in FIELDS.items():
        row = ttk.Frame(panel)
        row.pack(fill="x", pady=2)
        ttk.Label(row, text=label).pack(side="left")
        fields[key] = ttk.Entry(row, width=7)
        fields[key].pack(side="right")
    heavy = tk.BooleanVar()
    heavy_button = ttk.Checkbutton(panel, text="Тяжёлый тип движения", variable=heavy)
    heavy_button.pack(anchor="w", pady=5)
    entries = ttk.Frame(panel)
    entries.pack(fill="x")
    ttk.Separator(panel).pack(fill="x", pady=13)
    ttk.Label(panel, text="Добавить на поле").pack(anchor="w")
    choice = tk.StringVar(value="Атака")
    category = ttk.Combobox(
        panel,
        textvariable=choice,
        values=["Атака", "Оборона", "Здание", "Камень"],
        state="readonly",
        width=24,
    )
    category.pack(fill="x", pady=3)
    types = {
        group: {
            f"{k} · {v['alias']}": int(k)
            for k, v in defs.items()
            if v["group"] == group and v["health"] > 0
        }
        for group in ("units", "buildings")
    }
    kind = ttk.Combobox(panel, state="readonly", width=24)
    kind.pack(fill="x", pady=3)

    def update_types(*_):
        if choice.get() == "Камень":
            kind.set("")
            kind.configure(values=(), state="disabled")
            return
        building = choice.get() == "Здание"
        options = types["buildings" if building else "units"]
        kind.configure(values=list(options), state="readonly")
        if kind.get() not in options:
            kind.set(
                next(label for label, tid in options.items() if tid == (1000 if building else 2001))
            )

    category.bind("<<ComboboxSelected>>", update_types)
    update_types()
    ttk.Label(panel, text=board["task"], wraplength=216, justify="left").pack(side="bottom", pady=9)
    for side, colour in (("Атака", INK), ("Оборона", BLUE)):
        ttk.Label(panel, text=side, foreground=colour).pack(side="bottom", anchor="w")

    selected = ("defence", 0) if board["defence"] else ("attack", 0)
    history = []
    adding = False
    dirty = False
    dragging = None
    start = None

    def changed(candidate):
        nonlocal board, dirty
        occupancy(candidate, defs)
        if candidate != board:
            history.append(board)
            board = candidate
            dirty = True

    def geometry():
        w, h = board["size"]
        cw, ch = canvas.winfo_width(), canvas.winfo_height()
        sx = max(1, min((cw - 36) / (w + h), (ch - 48) / ((w + h) * ratio)))
        return sx, sx * ratio, (cw + (h - w) * sx) / 2, (ch - (w + h) * sx * ratio) / 2

    def point(x, y):
        sx, sy, ox, oy = geometry()
        return ox + (x - y) * sx, oy + (x + y) * sy

    def cell(event):
        sx, sy, ox, oy = geometry()
        a, b = (event.x - ox) / sx, (event.y - oy) / sy
        return math.floor((a + b) / 2), math.floor((b - a) / 2)

    def draw(*_):
        canvas.delete("all")
        w, h = board["size"]
        if selected and selected[0] != "rocks":
            side, i = selected
            tid, x, y, _ = board[side][i]
            spec = defs[str(tid)] | board.get("stats", {}).get(f"{side[0]}{i}", {})
            if spec["group"] == "units" and spec["attack"] > 0 and spec["ability"] != 10:
                radius = spec["distance"]
                left, top = max(0, x - radius), max(0, y - radius)
                right, bottom = min(w, x + radius + 1), min(h, y + radius + 1)
                canvas.create_polygon(
                    *point(left, top),
                    *point(right, top),
                    *point(right, bottom),
                    *point(left, bottom),
                    fill="#e7edf8",
                    outline=BLUE,
                    tags="range",
                )
        for x in range(w + 1):
            canvas.create_line(*point(x, 0), *point(x, h), fill="#c9cbd1")
        for y in range(h + 1):
            canvas.create_line(*point(0, y), *point(w, y), fill="#c9cbd1")
        sx, sy, _, _ = geometry()
        for key, tid, x, y in pieces(board):
            side, i = key
            d = defs[str(tid)]
            x0, y0 = x - d["width"] // 2, y - d["height"] // 2
            x1, y1 = x0 + d["width"], y0 + d["height"]
            colour = INK if side == "attack" else BLUE if side == "defence" else "#747780"
            canvas.create_polygon(
                *point(x0, y0),
                *point(x1, y0),
                *point(x1, y1),
                *point(x0, y1),
                fill=colour,
                outline="black" if key == selected else PAPER,
                width=3 if key == selected else 1,
            )
            slot = f"{side[0]}{i}"
            label = "" if side == "rocks" else slot
            if d["group"] == "buildings":
                label = d["alias"]
                goal = board["goal"]
                if isinstance(goal, dict):
                    if goal.get("building_opposition", [])[-1:] == [slot]:
                        label += "\nЦель обороны"
                    elif goal.get("building_pressure", [])[-1:] == [slot]:
                        label += "\nЦель атаки"
            canvas.create_text(
                *point((x0 + x1) / 2, (y0 + y1) / 2),
                text=label,
                font=("Helvetica", max(7, min(13, int(sy))), "bold"),
                fill="white",
            )

    def pick(key):
        nonlocal selected
        selected = key
        real = key and key[0] != "rocks"
        title.set("Камень" if key else "Выбери отряд")
        vals = {}
        if real:
            side, i = key
            tid, x, y, hp = board[side][i]
            vals = defs[str(tid)] | board.get("stats", {}).get(f"{side[0]}{i}", {}) | {"hp": hp}
            title.set(f"{vals['alias']} · {side[0]}{i}\nКлетка ({x}, {y})")
        for k, entry in fields.items():
            entry.configure(state="normal")
            entry.delete(0, "end")
            if real:
                entry.insert(0, str(vals[k]))
            else:
                entry.configure(state="disabled")
        if target_button is not None:
            eligible = real and selected[0] == "defence" and vals["group"] == "buildings"
            target_button.configure(state="normal" if eligible else "disabled")
        heavy.set(vals.get("heavy", False))
        heavy_button.configure(state="normal" if real else "disabled")
        draw()

    def apply_stats():
        if not selected or selected[0] == "rocks":
            return True
        side, i = selected
        candidate = deepcopy(board)
        unit = candidate[side][i]
        try:
            vals = {k: int(e.get()) for k, e in fields.items()}
            if (
                not 1 <= vals["hp"] <= vals["health"] <= 10000
                or not 0 <= vals["attack"] <= 10000
                or not all(0 <= vals[k] <= 64 for k in ("speed", "distance"))
                or vals["ability"] < 0
            ):
                raise ValueError("Проверь HP, дальность, скорость и урон")
            unit[3] = vals.pop("hp")
            vals["heavy"] = heavy.get()
            base = defs[str(unit[0])]
            slot = f"{side[0]}{i}"
            previous = candidate.get("stats", {}).get(slot, {})
            overrides = {k: v for k, v in vals.items() if v != base[k] or k in previous}
            if overrides:
                candidate.setdefault("stats", {})[slot] = overrides
            else:
                candidate.get("stats", {}).pop(slot, None)
            changed(candidate)
            draw()
        except ValueError as exc:
            status.set(str(exc))
            return False
        return True

    def press(event):
        nonlocal dragging, start, adding
        if not apply_stats():
            return
        xy = cell(event)
        if adding:
            candidate = deepcopy(board)
            group = choice.get()
            side = {
                "Камень": "rocks",
                "Атака": "attack",
                "Оборона": "defence",
                "Здание": "defence",
            }[group]
            units = candidate.setdefault(side, [])
            if group == "Камень":
                units.append(list(xy))
            else:
                tid = types["buildings" if group == "Здание" else "units"][kind.get()]
                if tid == 1000 and any(u[0] == tid for u in units):
                    status.set("На поле уже есть штаб. Его можно перетащить.")
                    return
                units.append([tid, *xy, defs[str(tid)]["health"]])
            try:
                changed(candidate)
            except ValueError as exc:
                status.set(str(exc))
                return
            adding = False
            pick((side, len(units) - 1))
            status.set("Объект добавлен.")
            return
        key = occupancy(board, defs).get(xy)
        pick(key)
        dragging, start = key, xy

    def preview(event):
        canvas.delete("destination")
        if dragging is None:
            return
        side, i = dragging
        unit = board[side][i]
        x, y = cell(event)
        ox, oy = unit if side == "rocks" else unit[1:3]
        spec = defs[str(8000 if side == "rocks" else unit[0])]
        x0 = ox + x - start[0] - spec["width"] // 2
        y0 = oy + y - start[1] - spec["height"] // 2
        x1, y1 = x0 + spec["width"], y0 + spec["height"]
        canvas.create_polygon(
            *point(x0, y0),
            *point(x1, y0),
            *point(x1, y1),
            *point(x0, y1),
            fill="",
            outline=BLUE,
            width=3,
            dash=(4, 2),
            tags="destination",
        )

    def release(event):
        nonlocal dragging
        if dragging is None:
            return
        side, i = dragging
        dragging = None
        x, y = cell(event)
        candidate = deepcopy(board)
        obj = candidate[side][i]
        offset = 0 if side == "rocks" else 1
        obj[offset] += x - start[0]
        obj[offset + 1] += y - start[1]
        try:
            changed(candidate)
        except ValueError as exc:
            status.set(str(exc))
        pick((side, i))

    def protect_building():
        if not apply_stats():
            return
        candidate = deepcopy(board)
        goal = candidate["goal"]
        key = "building_pressure" if "building_pressure" in goal else "building_opposition"
        pair = (goal.get(key) or goal["opposition"])[:2]
        slot = f"d{selected[1]}"
        candidate["goal"] = {key: [*pair, slot]}
        candidate["objective"] = "raid"
        changed(candidate)
        draw()
        status.set("Целевое здание выбрано.")

    def mark_add():
        nonlocal adding
        adding = True
        status.set("Щёлкни по свободной клетке для размещения.")

    def undo(*_):
        nonlocal board, dirty, adding
        adding = False
        if history:
            board = history.pop()
            dirty = True
            pick(None)
            status.set("Изменение отменено.")

    def remove():
        if not selected:
            return
        side, i = selected
        candidate = deepcopy(board)
        if side != "rocks":
            slot = f"{side[0]}{i}"

            # Preserve references in the goal and in the prescribed opening.
            def remap(obj):
                if isinstance(obj, list):
                    return [remap(v) for v in obj]
                if isinstance(obj, dict):
                    return {k: remap(v) for k, v in obj.items()}
                if obj == slot:
                    raise ValueError("Этот отряд указан в условии или в начальном ходе.")
                if (
                    isinstance(obj, str)
                    and obj.startswith(side[0])
                    and obj[1:].isdigit()
                    and int(obj[1:]) > i
                ):
                    return f"{side[0]}{int(obj[1:]) - 1}"
                return obj

            try:
                if len(candidate[side]) <= 1:
                    raise ValueError("У каждой стороны должен остаться отряд.")
                for k in ("goal", "attack_moves"):
                    if k in candidate:
                        candidate[k] = remap(candidate[k])
                if "stats" in candidate:
                    candidate["stats"] = {
                        remap(k): v for k, v in candidate["stats"].items() if k != slot
                    }
            except ValueError as exc:
                status.set(str(exc))
                return
        candidate[side].pop(i)
        changed(candidate)
        pick(None)
        status.set("Объект удалён.")

    def save(*_):
        nonlocal dirty
        if not apply_stats():
            return False
        try:
            save_copy(path, board)
        except OSError as exc:
            status.set(str(exc))
            return False
        dirty = False
        status.set(f"Сохранено · {path.name}")
        return True

    def play():
        if save():
            process = subprocess.Popen(
                [
                    sys.executable,
                    "-B",
                    str(root / "run.py"),
                    "--puzzle-file",
                    str(path),
                    *play_args,
                ],
                cwd=root,
            )

            def poll():
                code = process.poll()
                if code is None:
                    window.after(500, poll)
                elif code:
                    status.set("Игра завершилась с ошибкой. Подробности в терминале.")

            window.after(500, poll)

    def close():
        if not apply_stats():
            return
        if dirty:
            answer = messagebox.askyesnocancel(
                "Редактор позиций", "Сохранить изменения?", parent=window
            )
            if answer is None or (answer and not save()):
                return
        window.destroy()

    ttk.Button(entries, text="Применить", command=apply_stats).pack(side="left")
    ttk.Button(entries, text="Удалить", command=remove).pack(side="right")
    ttk.Button(panel, text="Поставить на клетку", command=mark_add).pack(fill="x")
    target_button = None
    if isinstance(board["goal"], dict) and board["goal"].keys() & {
        "opposition",
        "building_opposition",
        "building_pressure",
    }:
        target_button = ttk.Button(panel, text="Сделать здание целью", command=protect_building)
        target_button.pack(fill="x", pady=3)
    ttk.Label(footer, textvariable=status, wraplength=410).pack(side="left", fill="x", expand=True)
    for name, callback in (("Отменить", undo), ("Сохранить", save), ("Играть", play)):
        ttk.Button(footer, text=name, command=callback).pack(side="left", padx=3)
    canvas.bind("<Configure>", draw)
    canvas.bind("<Button-1>", press)
    canvas.bind("<B1-Motion>", preview)
    canvas.bind("<ButtonRelease-1>", release)
    window.bind("<Control-z>", undo)
    window.bind("<Control-s>", save)
    window.protocol("WM_DELETE_WINDOW", close)
    pick(selected)
    window.mainloop()
