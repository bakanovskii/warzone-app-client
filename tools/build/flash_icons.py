"""Render only Flash symbols used by the mobile layouts, keeping their registration."""

import json
import re
import tempfile
from pathlib import Path

from battle_art import register_texture

RANKS = "bc_gui_icons_004_ranks.swf"
STRAPS = "bc_gui_050_rank_icons.swf"
ABILITIES = "bc_gui_icons_005_abilities.swf"
SKILLS = "bc_gui_063_ability_icons.swf"
ITEMS = "bc_gui_icons_001_items.swf"
UPGRADES = "bc_gui_022_upgrade_items.swf"
QUESTS = "bc_gui_icons_011_custom_quest.swf"
MAIN = "bc_gui_icons_000_main.swf"
SHOP = "bc_gui_002_shop.swf"
LIBRARIES = {RANKS, STRAPS, ABILITIES, SKILLS, ITEMS, UPGRADES, QUESTS, MAIN, SHOP}

# 004 and 050 have identical straps. Keep the IPA rank order and separate grades.
RANK_NAMES = """
private lancecorporal lancesergeant sergeant staffsergeant petty_officer ensign seniorensign
sublieutenant lieutenant juniot_lieutenant captain major ltcol colonel majorgeneral ltgeneral
colonelgeneral armylgeneral
""".split()

# Individually compared against the IPA. 022 has larger masters for these.
# For instance the 022 bandage, manuals and beaker are different drawings.
LARGE = {
    "ambulance_box",
    "ammunition_storage_equipment",
    "cab_automation",
    "cost_optimization",
    "flak_jacket",
    "helmet_sighting",
    "lead_105",
    "lightweight_shoes",
    "supercharger",
    "weight",
}

HUD = "bc_gui_001_main_hud_top_panel2_"
MAIN_ICONS = {
    HUD + "child8": "honor",
    HUD + "iron_icon": "iron",
    HUD + "oil_icon": "fuel",
    HUD + "real_counter_child2": "realmoney",
    HUD + "exp_icon_child0": "experience",
    HUD + "energy_counter_energy_icon": "energy",
    # The HUD's three coins differ from the single falling coin.
    "bc_gui_map_icons_playmoney_child1": "playmoney",
    "bc_gui_map_icons_experience_child1": "experience",
    "bc_gui_map_icons_fuel_child1": "fuel",
    "bc_gui_map_icons_iron_child1": "iron",
    "bcm_gui_production_child2_contingent_icon": "population_icon",
    "bcm_gui_info_unit_bcm_gui_info_unit_ext_attack_ext_child1": "attack_icon",
    "bcm_gui_info_unit_bcm_gui_info_unit_ext_health_ext_child1": "health_icon",
    "bcm_gui_001_battleend_exp_exp_icon": "experience",
    "bcm_gui_001_battleend_fuel_child0": "fuel",
    "bcm_gui_001_battleend_iron_icon": "iron",
    "bcm_gui_001_battleend_realmoney_realmoney_icon": "realmoney",
    "bcm_gui_battlestate_big2_icon_play_money": "playmoney",
    "bcm_gui_battlestate_big2_icon_iron": "iron",
    "bcm_gui_battlestate_big2_icon_oil": "fuel",
    "bcm_ui_pvp_intro_honor_icon": "honor",
}
for i, stat in enumerate(("attack", "area", "move", "health")):
    MAIN_ICONS[f"bcm_gui_upgrades_bcm_gui_upgradeunit_template_icons_info_child{i}"] = (
        stat + "_icon"
    )


# These individual dialog layers share main symbols with the map and HUD.
# Composites (e.g. iron + lightning), recipe shifts and disabled resource
# overlays have their own artwork and must not match by suffix alone.
DIALOG_ICONS = {
    "bc_gui_001_characters_alice_comm_balloon_real_money_child0": "realmoney",
    # Static fallbacks only. Animated collection marks are separate tracks.
    "bc_gui_020_hint_metal_iron_child1": "iron",
    "bc_gui_020_hint_oil_child1": "fuel",
    "bc_gui_020_hint_revenue_child1": "playmoney",
    "bcm_achievements_item_template_achiev_award_group_child3": "realmoney",
    "bcm_gui_001_battleend_energymax_child1": "energy",
    "bcm_gui_001_battleend_logodefeat_honor_loose_icon": "honor",
    "bcm_gui_001_battleend_logowin_honor_win_icon": "honor",
    "bcm_gui_001_battleend_playmoney_child0": "playmoney",
    "bcm_gui_battlestate_big2_icon_honor_child0": "honor",
    "bcm_gui_inventory_metal_bar_icon": "iron",
    "bcm_gui_laboratory_child15": "iron",
    "bcm_gui_laboratory_child16": "realmoney",
    "bcm_gui_laboratory_item_locked_iron_icon": "iron",
    "bcm_gui_laboratory_item_locked_oil_icon": "fuel",
    "bcm_gui_laboratory_item_locked_play_money_icon": "playmoney",
    "bcm_gui_laboratory_item_normal_iron_icon": "iron",
    "bcm_gui_laboratory_item_normal_oil_icon": "fuel",
    "bcm_gui_laboratory_item_normal_play_money_icon": "playmoney",
    "bcm_gui_levelup_full_child12_child0": "experience",
    "bcm_gui_levelup_full_child3": "realmoney",
    "bcm_gui_levelup_full_child4": "energy",
    "bcm_gui_levelup_short_child5": "experience",
    "bcm_gui_maptooltips_unit_child3": "attack_icon",
    "bcm_gui_noresources_buttoncontext_money_img": "realmoney",
    "bcm_gui_noresources_itemfuel_child0": "fuel",
    "bcm_gui_noresources_itemres_item_iron": "iron",
    "bcm_gui_production_child2_child5": "realmoney",
    "bcm_gui_production_child2_icon": "iron",
    "bcm_gui_production_item_normal_child7": "population_icon",
    "bcm_gui_production_item_normal_iron_icon": "iron",
    "bcm_gui_production_item_normal_oil_icon": "fuel",
    "bcm_gui_production_item_normal_play_money_icon": "playmoney",
    "bcm_gui_production_item_real_money_child13": "realmoney",
    "bcm_gui_production_speedup_child15_iron_icon": "iron",
    "bcm_gui_production_speedup_child15_money_icon": "playmoney",
    "bcm_gui_production_speedup_child15_oil_icon": "fuel",
    "bcm_gui_productionr_slot1_price_group0_need_money0": "playmoney",
    "bcm_gui_productionr_slot1_res_oil0": "fuel",
    "bcm_gui_questcompleted_exp_exp_icon": "experience",
    "bcm_gui_questcompleted_iron_iron_icon": "iron",
    "bcm_gui_questcompleted_oil_oil_icon": "fuel",
    "bcm_gui_questcompleted_play_money_money_icon": "playmoney",
    "bcm_gui_researches_item00_access1_btn_icon1": "realmoney",
    "bcm_gui_researches_unit_iron_iron_icon": "iron",
    "bcm_gui_researches_unit_oil_oil_icon": "fuel",
    "bcm_gui_researches_unit_play_money_money_icon": "playmoney",
    "bcm_gui_shop_child1_icon": "iron",
    "bcm_gui_shop_item_bank2_real_money_icon": "realmoney",
    "bcm_gui_shop_item_locked_buy_btn_icon1": "realmoney",
    "bcm_gui_shop_item_normal_iron_icon": "iron",
    "bcm_gui_shop_item_normal_symbtoken_child1": "population_icon",
    "bcm_gui_upgrade_unit_item01_itembuy_btn_icon1": "realmoney",
    "bcm_gui_upgrade_unit_unlock_btn_icon1": "realmoney",
    "bcm_ui_battle_avapanel_child1": "experience",
    "bcm_ui_pvp_help_img2_child1": "honor",
    "bcm_ui_pvp_help_img5_child5": "realmoney",
    "bcm_ui_pvp_intro_money_icon": "playmoney",
    "bcm_ui_pvp_leaderboard_child15_child3": "honor",
    "buy_territoryexp_window_buy_btn_icon1": "playmoney",
}
SHOP_TAB = "bc_gui_002_shop_bookmark_icon_items"
HONOR_ABILITY = "bc_gui_icons_005_abilities_honor_icon"
# The curved arrow is the main HUD movement icon. The tank explosion is
# shape 14, the only child of sprite 15, with the identity transform.
VEHICLE_ICONS = {
    "maneuver": (MAIN, "bc_gui_icons_000_main_move_icon", "move"),
    "piercing": (ABILITIES, "bc_gui_icons_005_abilities_explosion_icon", "attack"),
}
OTHER_ICONS = {
    "bcm_gui_shop_tab7": (SHOP, SHOP_TAB),
    "bcm_gui_shop_tab7_big": (SHOP, SHOP_TAB),
    # Both slot states use this pale blue plate in the IPA. Keep its tint.
    "bcm_gui_productionr_slot1_res_iron0_gray": (SHOP, "bc_gui_001_hud_icon_iron"),
    "bcm_gui_shop_item_normal_ability_child4": (ABILITIES, HONOR_ABILITY),
    "bcm_gui_upgrades_bcm_gui_upgradeunit_template_icons_info_ability_child4": (
        ABILITIES,
        HONOR_ABILITY,
    ),
}
LOCKED_STATS = "bcm_gui_shop_item_locked_weapon_icons_"
for field, stat in (
    ("attack", "attack"),
    ("range", "area"),
    ("speed", "move"),
    ("defence", "health"),
):
    DIALOG_ICONS["bcm_gui_production_item_locked_child8_" + field + "_icon"] = stat + "_icon"
    DIALOG_ICONS[LOCKED_STATS + field + "_icon"] = stat + "_icon"
for material in ("reagent", "steel"):
    for tier in range(1, 4):
        key = f"{material}{tier}"
        DIALOG_ICONS[f"bc_gui_020_map_icons_{key}_thumb"] = key


def symbol_for(name, sources):
    if name in OTHER_ICONS:
        library, symbol = OTHER_ICONS[name]
        return symbol if library in sources else None
    if name.startswith("bc_gui_icons_001_items_"):
        suffix = name.removeprefix("bc_gui_icons_001_items_")
        if UPGRADES in sources and suffix in LARGE:
            return "bc_gui_022_upgrade_items_" + suffix
        if ITEMS in sources:
            return name
    ability = re.search(r"_(?:abilities|ability)_(knife|x2damage|armor)$", name)
    if ability:
        key = ability[1].replace("x2damage", "x2infantry") + "_icon"
        if ABILITIES in sources:
            return "bc_gui_icons_005_abilities_" + key
        if SKILLS in sources and ability[1] != "knife":
            return "bc_gui_063_ability_" + key
    if MAIN in sources:
        material = re.fullmatch(r"bc_gui_020_map_icons_((?:reagent|steel)[123])_i", name)
        key = material[1] if material else MAIN_ICONS.get(name) or DIALOG_ICONS.get(name)
        if key:
            return "bc_gui_icons_000_main_" + key
    if QUESTS in sources and name == "bc_gui_011_custom_quest_icon_zombi_i":
        return "bc_gui_icons_011_custom_quest_zombi"
    return None


def requests(pack, scene, sources, files=None):
    ui = scene["interface"]
    if files is None:
        files = json.loads(Path(__file__).with_name("assets.json").read_bytes())["files"]
    for texture, record in files.items():
        if texture not in scene["textures"] or "ipa" not in record:
            continue
        path = Path(record["ipa"])
        name = path.stem.lower()
        # The mine shift, its quest and its small objective share a filename.
        # Only the objective has the standalone plate without a shadow.
        if MAIN in sources and name == "bc_gui_026_iron_icon1" and path.parent.name == "exercises":
            yield "textures", texture, "bc_gui_icons_000_main_iron", texture
        elif symbol := symbol_for(name, sources):
            yield "textures", texture, symbol, texture

    if RANKS in sources or STRAPS in sources:
        prefix = "bc_gui_icons_004_ranks_" if RANKS in sources else "bc_gui_050_"
        symbols = json.loads((pack / "mission_ui.json").read_bytes())
        for i, rank in enumerate(RANK_NAMES, 1):
            # Piece zero is the entire backing. The vector includes its insignia.
            key = f"pvp_rank_{i}"
            yield "ranks", key, prefix + rank + "_strap_icon", symbols[key]["nodes"][0]["texture"]

    if QUESTS not in sources:
        return
    # Lowercase IPA keys often resolve to the generic radio. Only use the
    # blueprint + green arrow for upgrades, never for training or research.
    quests = scene["progression"]["quests"]
    shared = {e["icon"] for q in quests for e in q["exercises"] if e["kind"] != "collect_upgrade"}
    for quest in quests:
        for goal in quest["exercises"]:
            if goal["kind"] != "collect_upgrade":
                continue
            icon = goal["icon"]
            unit = icon.removeprefix("bc_gui_011_custom_quest_icon_").lower()
            symbol = f"bc_gui_icons_011_custom_quest_{unit}_r"
            key = str(quest["id"])
            original = ui["quest_symbols"][ui["quest_icons"][key]]
            yield "quests", key, symbol, original["nodes"][0]["texture"]
            if icon not in shared:
                yield "exercises", icon, symbol, ui["exercise_icons"][icon]["nodes"][0]["texture"]


def add_icons(pack, scene, battle, sources):
    from flash import export_ui, image

    libraries = sorted(LIBRARIES & sources.keys())
    if not libraries:
        return
    targets = {"textures": {}, "ranks": {}, "quests": {}, "exercises": {}}
    files = json.loads(Path(__file__).with_name("assets.json").read_bytes())["files"]
    jobs = {}
    dialogs = {}
    for group, key, symbol, old in requests(pack, scene, sources, files):
        targets[group][key] = jobs.setdefault((symbol, old), f"{len(jobs)}.png")
        if group == "textures":
            name = Path(files[old]["ipa"]).stem.lower()
            if name in DIALOG_ICONS or name in OTHER_ICONS or name == "bc_gui_026_iron_icon1":
                dialogs[old] = name
    symbols = scene["interface"]["symbols"]
    if "unit_ability_armor" in symbols:
        # Both vehicle badges are drawn in square slots. Reuse the full
        # 48x48 circle bounds to fit the arrow and explosion without stretching.
        slot = symbols.get("upgrades_tree_gray_circle", symbols["unit_ability_armor"])
        template = slot["nodes"][0]["texture"]
        for key, (library, symbol, fallback) in VEHICLE_ICONS.items():
            if library not in sources:
                if MAIN not in sources:
                    continue
                symbol = f"bc_gui_icons_000_main_{fallback}_icon"
            targets.setdefault("vehicles", {})[key] = jobs.setdefault(
                (symbol, template), f"{len(jobs)}.png"
            )
    # FlashIcons supersamples a class for its largest request. Export the
    # dialog set separately so larger masters cannot alter existing HUD art.
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        dialog_libraries = sorted({MAIN, SHOP, ABILITIES} & sources.keys())
        for dialog, names in ((False, libraries), (True, dialog_libraries)):
            mode = "\tdialog" if dialog else ""
            lines = [
                f"{symbol}\t{(pack / old).resolve()}\t{name}{mode}\n"
                for (symbol, old), name in jobs.items()
                if (old in dialogs) == dialog
            ]
            if lines:
                (folder / "icons.tsv").write_text("".join(lines))
                export_ui(tmp, "FlashIcons.java", *(sources[name] for name in names))
        rendered = {}
        for (_, old), name in jobs.items():
            png = folder / name
            # The shop alone bakes grayscale into its locked stats and tags.
            source = dialogs.get(old, "")
            if (
                source.startswith(LOCKED_STATS)
                or source == "bcm_gui_shop_item_normal_symbtoken_child1"
            ):
                data = image("convert", png, "-colorspace", "Gray", "-colorspace", "sRGB")
            else:
                data = png.read_bytes()
            rendered[name] = register_texture(pack, battle["textures"], {}, data, False)
    battle["icons"] = {
        group: {key: rendered[name] for key, name in values.items()}
        for group, values in targets.items()
    }
