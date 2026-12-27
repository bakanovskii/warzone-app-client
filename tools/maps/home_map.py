"""Bake the home terrain into a new scene and check it on pack reuse."""

import re
from copy import deepcopy
from dataclasses import dataclass, field

from compare_scenes import GRID, OFFSET, home_fingerprint, same_json
from home import CONFIG, Starter, fields, parse_home, read
from migrations import compile_migrations, coordinate


def document(doc, keys, label):
    fields(doc, "schema " + keys, label)
    if type(doc["schema"]) is not int or doc["schema"] != 1:
        raise ValueError(f"{label}: expected schema 1")


def water_mask(doc):
    document(doc, "water", "water.yml")
    if type(doc["water"]) is not list:
        raise ValueError("water: expected a list of rectangles")
    # World placement indexes the outer array by x. Both ends are inclusive.
    mask = [bytearray(b"0" * GRID) for _ in range(GRID)]
    for i, rect in enumerate(doc["water"]):
        label = f"water[{i}]"
        fields(rect, "x_from x_to y_from y_to", label)
        for key, value in rect.items():
            coordinate(value, f"{label}.{key}")
        if rect["x_from"] > rect["x_to"] or rect["y_from"] > rect["y_to"]:
            raise ValueError(f"{label}: reversed bounds")
        for x in range(rect["x_from"], rect["x_to"] + 1):
            for y in range(rect["y_from"], rect["y_to"] + 1):
                row = mask[x + OFFSET]
                if row[y + OFFSET] == ord("1"):
                    raise ValueError(f"{label}: overlapping water at ({x}, {y})")
                row[y + OFFSET] = ord("1")
    return [row.decode("ascii") for row in mask]


@dataclass(frozen=True)
class Placement:
    kind: str
    type_id: int
    x: int
    y: int
    side: int


def footprint(p, width, height):
    left, top = p.x - width // 2, p.y - height // 2
    for x in range(left, left + width):
        for y in range(top, top + height):
            yield x, y


def require_land(water, uid, x, y):
    coordinate(x, uid)
    coordinate(y, uid)
    if water[x + OFFSET][y + OFFSET] == "1":
        raise ValueError(f"{uid}: footprint on water at ({x}, {y})")


@dataclass
class HomeMap:
    water: list[str]
    fixed: dict[str, Placement]
    starters: dict[str, Starter]
    migrations: dict = field(default_factory=dict)

    def bind(self, scene):
        """Keep archive order, art and identity. Reject missing or retyped objects."""
        if (
            scene["world"]["grid_size"] != GRID
            or scene["provenance"]["archive_coordinate_offset"] != OFFSET
        ):
            raise ValueError("Home map grid or archive offset changed")
        occupied = {cell for p in self.fixed.values() for cell in footprint(p, p.side, p.side)}
        remaining = self.fixed.keys() | self.starters.keys()
        for row in scene["entities"]:
            uid = row["uid"]
            if uid not in remaining:
                raise ValueError(f"Unknown or repeated home UID {uid}")
            remaining.remove(uid)
            archive = row["archived"]
            if (
                archive["uid"] != uid
                or archive["type"] != row["type_id"]
                or archive["direction"] != row["direction"]
            ):
                raise ValueError(f"Home archive identity mismatch for {uid}")
            if uid in self.starters:
                starter = self.starters[uid]
                if (row["kind"], row["type_id"]) != (starter.kind, starter.type_id):
                    raise ValueError(f"Starter type mismatch for {uid}")
                # Use the configured facing and the archive dimensions, as world::footprint does.
                width, height = row["width"], row["height"]
                if any(
                    type(n) not in (int, float) or not 1 <= n <= 32 or int(n) != n
                    for n in (width, height)
                ):
                    raise ValueError(f"Invalid starter footprint for {uid}")
                if starter.facing in ("sw", "ne"):
                    width, height = height, width
                for cell in footprint(starter, int(width), int(height)):
                    require_land(self.water, uid, *cell)
                    if cell in occupied:
                        raise ValueError(f"Overlapping starter footprint at {cell}")
                    occupied.add(cell)
                continue
            p = self.fixed[uid]
            if (row["kind"], row["type_id"]) != (p.kind, p.type_id) or (
                row["width"],
                row["height"],
            ) != (p.side, p.side):
                raise ValueError(f"Fixed type or footprint mismatch for {uid}")
        if remaining:
            raise ValueError(f"Missing home UID {min(remaining)}")

    def apply(self, scene):
        """Only for a fresh import. Never patch a prepared scene or a profile."""
        self.bind(scene)
        if self.migrations:
            scene["provenance"]["home_migrations"] = deepcopy(self.migrations)
            scene["provenance"]["compatible_native_seeds"] = list(self.migrations)
        scene["world"]["water"] = self.water.copy()
        for row in scene["entities"]:
            if p := self.fixed.get(row["uid"]):
                row.update(x=p.x, y=p.y)
                row["archived"].update(x=p.x + OFFSET, y=p.y + OFFSET)
        self.check_unchanged_sources(scene)

    def check_unchanged_sources(self, scene):
        # A later terrain edit must invalidate *all* older cosmetic entries,
        # including native saves older than the last deployed release.
        actual = None
        for seed, plan in self.migrations.items():
            if "unchanged_home" in plan:
                actual = actual or home_fingerprint(scene)
                if plan["unchanged_home"] != actual:
                    raise ValueError(f"{seed}: unchanged_home does not match the target map")

    def verify(self, scene):
        self.bind(scene)
        provenance = scene["provenance"]
        if (
            ("home_migrations" in provenance) != bool(self.migrations)
            or not same_json(provenance.get("home_migrations", {}), self.migrations)
            or (
                self.migrations
                and provenance.get("compatible_native_seeds") != list(self.migrations)
            )
        ):
            raise ValueError(
                "Scene differs from config/maps/migrations.yml. Prepare a new --output"
            )
        if scene["world"]["water"] != self.water:
            raise ValueError("Scene differs from config/maps/water.yml. Prepare a new --output")
        self.check_unchanged_sources(scene)
        for row in scene["entities"]:
            if p := self.fixed.get(row["uid"]):
                archive = row["archived"]
                if (row["x"], row["y"]) != (p.x, p.y) or (archive["x"], archive["y"]) != (
                    p.x + OFFSET,
                    p.y + OFFSET,
                ):
                    raise ValueError(
                        f"Scene differs from config/maps/fixed.yml at {row['uid']}. "
                        "Prepare a new --output"
                    )


def compile_map(water, fixed, home, migrations=None):
    mask = water_mask(water)
    _, starters, stacks = parse_home(home)
    document(fixed, "crystal_fields obstacles", "fixed.yml")
    shared = CONFIG / "balance/shared"
    buildings = read(shared / "buildings.yml")["ids"]["buildings"]
    obstacles = read(shared / "land.yml")["ids"]["obstacles"]
    occupied = {}
    objects = {}

    for uid, starter in starters.items():
        require_land(mask, uid, starter.x, starter.y)

    def add(row, kind, type_id, side):
        uid = row["uid"]
        if (
            type(uid) is not str
            or not re.fullmatch("[0-9A-F]{20}", uid)
            or uid in objects
            or uid in starters
        ):
            raise ValueError(f"Invalid or repeated fixed UID {uid!r}")
        p = Placement(kind, type_id, coordinate(row["x"], uid), coordinate(row["y"], uid), side)
        for cell in footprint(p, side, side):
            require_land(mask, uid, *cell)
            occupied.setdefault(cell, set()).add(uid)
        objects[uid] = p

    for key in ("crystal_fields", "obstacles"):
        if type(fixed[key]) is not dict:
            raise ValueError(f"{key}: expected a mapping")
    for label, row in fixed["crystal_fields"].items():
        fields(row, "type uid x y", label)
        name = row["type"]
        if type(name) is not str or name not in buildings or not name.startswith("crystal_field_"):
            raise ValueError(f"{label}: unknown crystal field {name!r}")
        add(row, "buildings", buildings[name], 5)
    for name, rows in fixed["obstacles"].items():
        if name not in obstacles or type(rows) is not list or not rows:
            raise ValueError(f"Unknown or empty obstacle group {name!r}")
        for row in rows:
            fields(row, "uid x y", name)
            add(row, "obstacles", obstacles[name], 1)
    pairs = {}
    for cell, pair in stacks.items():
        ids = set(pair)
        if any(uid not in objects or objects[uid].kind != "obstacles" for uid in ids):
            raise ValueError("Stack must contain two known obstacles")
        pairs[cell] = ids
    for cell, ids in occupied.items():
        if len(ids) > 1 and pairs.pop(cell, None) != ids:
            raise ValueError(f"Unexpected overlapping home objects at {cell}")
    if pairs:
        raise ValueError(f"Missing stacked obstacles at {min(pairs)}")
    terrain = HomeMap(mask, objects, starters)
    if migrations is not None:
        terrain.migrations = compile_migrations(migrations, terrain, stacks)
    return terrain


def load():
    return compile_map(
        *(
            read(CONFIG / "maps" / name)
            for name in ("water.yml", "fixed.yml", "home.yml", "migrations.yml")
        )
    )
