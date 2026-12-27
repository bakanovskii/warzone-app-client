"""Keep compiler and browser inputs outside the runtime pack and save identity."""

import hashlib
import json
import shutil
import tempfile
import zipfile
from pathlib import Path

import bindings

LEGACY_LOADING = "data/ui/progress/progressscreen.json"

BACKGROUNDS = {
    "loading-background": "data/ui/progress/progressscreen_long_child0.png",
    "loading-phone": "data/ui/progress/progressscreen_child0.png",
    "loading-ipad": "data/ui/progress/progressscreen_ipad_child0.png",
}


def web_files():
    return {
        "loading-logo.png": "data/ui/progress/progressscreen_logo_ru.png",
        "loading-track.png": "data/ui/progress/progressscreen_progress_group_child0.png",
        "loading-studio.png": "data/ui/progress/progressscreen_child3.png",
        "loading-bar.png": "data/ui/progress/progressscreen_progress_group_bar.png",
        "button-green.png": "data/ui/messagebox/bcm_gui_messagebox_ok_btn.png",
        "nickname-frame.png": "data/ui/messagebox/bcm_gui_messagebox_child0.png",
        "button-close.png": "data/ui/messagebox/bcm_gui_messagebox_close_btn.png",
        "button-settings.png": "data/ui/hud_bottom/bc_gui_001_hud_menu_settingsbtn_settings.png",
        "menu-click.mp3": "data/audio/sounds/click1.mp3",
        "offline-check.png": "data/ui/quests/bcm_gui_quests_item_complete_icon.png",
        **bindings.web_fonts(),
    }


def directory(pack):
    return pack.with_name(pack.name + "-inputs")


def required(pack):
    fonts = bindings.fonts()["client"]
    paths = {
        *web_files().values(),
        *fonts.values(),
        *BACKGROUNDS.values(),
    }
    for icon in ("headquarters", "cannon_turret"):
        paths.add(
            "data/ui/icons/bc_gui_011_custom_quest_icon/exercises_x/"
            f"bc_gui_011_custom_quest_icon_{icon}_i.png"
        )
    files = dict.fromkeys(paths)
    scene = json.loads((pack / "scene.json").read_bytes())
    for clip in scene["audio"]["clips"].values():
        name = clip["source"]
        if not isinstance(name, str) or not name.startswith("audio/") or not name.endswith(".mp3"):
            raise ValueError(f"Invalid audio source: {name}")
        if ".." in Path(name).parts or "\\" in name:
            raise ValueError(f"Unsafe audio source: {name}")
        files["data/" + name] = clip["source_sha256"]
    return files


def checksum(data):
    return hashlib.sha256(data).hexdigest()


def checked_path(root, name):
    path = root / name
    if not path.resolve().is_relative_to(root.resolve()):
        raise ValueError(f"Unsafe compiler input: {name}")
    return path


def update(root, name, data):
    path = checked_path(root, name)
    if path.is_file() and path.read_bytes() == data:
        return False
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        staged = Path(tmp) / "new"
        staged.write_bytes(data)
        staged.replace(path)
    return True


def stage(ipa, pack, root, previous):
    """Select files only from the already authenticated archive, never its entire data tree."""
    if previous.is_symlink():
        raise ValueError(f"Unsafe compiler input directory: {previous}")
    changed = False
    if previous.exists():
        legacy = previous / LEGACY_LOADING

        def omit_layout(folder, names):
            nonlocal changed
            if Path(folder) == legacy.parent and legacy.name in names:
                changed = True
                return {legacy.name}
            return set()

        shutil.copytree(previous, root, symlinks=True, ignore=omit_layout)
    else:
        root.mkdir()
    records = {}
    with zipfile.ZipFile(ipa) as bundle:
        for name, expected in required(pack).items():
            data = bundle.read("Payload/warzone.app/" + name)
            records[name] = checksum(data)
            if expected is not None and records[name] != expected:
                raise ValueError(f"Audio source checksum mismatch: {name}")
            changed |= update(root, name, data)
    # Write the index last. A failed import cannot bless a partially written set.
    content = json.dumps(records, sort_keys=True, indent=2) + "\n"
    changed |= update(root, "index.json", content.encode())
    verify(pack, root=root)
    return changed


def verify(pack, *, root=None):
    root = root or directory(pack)
    records = json.loads(checked_path(root, "index.json").read_bytes())
    files = required(pack)
    # Older companions still promise the archive layout in their checksum index.
    # The next successful import retires it. New builds use the reviewed YAML.
    if LEGACY_LOADING in records or checked_path(root, LEGACY_LOADING).exists():
        files[LEGACY_LOADING] = None
    for name, expected in files.items():
        digest = checksum(checked_path(root, name).read_bytes())
        if digest != records.get(name) or (expected is not None and digest != expected):
            raise ValueError(f"Invalid compiler input: {name}")
