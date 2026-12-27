"""Verify the reviewed UI metadata without private assets or a browser toolchain."""

import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import build
from import_timelines import _screen
from prepare import scene_bindings, ui_layouts


class LayoutTests(unittest.TestCase):
    def test_selected_symbols_resolve_with_case_sensitive_names(self):
        data = ui_layouts.mission(scene_bindings.rank_icons())
        self.assertEqual(set(data["markers"]), {"resume_pvp_marker", "resume_pve_marker"})
        self.assertEqual(len(data["ranks"]), 24)
        self.assertEqual(len(data["hints"]), 6)
        self.assertEqual(data["hints"]["bc_gui_020_hint_item"]["children"][1]["id"], "imageFrame")

    def test_invalid_exported_nodes_are_rejected(self):
        ranks = scene_bindings.rank_icons()
        catalog = {
            name: ui_layouts._read(ui_layouts.DIRECTORY, name)
            for name in ("mission_markers", "map_hints", "rank_icons")
        }
        button, progress = catalog["mission_markers"]["pve_marker"]["children"]
        item = catalog["map_hints"]["item"]["children"][1]
        with patch.object(ui_layouts, "_read", side_effect=lambda _, name: catalog[name]):
            for node, change in (
                (button["bkg"], {"imageFileName": "../a.png"}),
                (button["bkg"]["size"], {"width": False}),
                (button, {"isButton": False}),
                (progress, {"fontColor": 0x1000000}),
                (progress, {"className": "Other"}),
                (progress["glow"], {"color": -1}),
                (item, {"id": "other"}),
                (catalog["rank_icons"], {"unused": {}}),
            ):
                with (
                    self.subTest(change=change),
                    patch.dict(node, change),
                    self.assertRaises(ValueError),
                ):
                    ui_layouts.mission(ranks)

    def test_loading_projection_includes_offsets_and_only_the_child_pivot(self):
        size = {"width": 100, "height": 20}
        bar = {"size": size, "id": "bar", "pos": {"x": 2.5, "y": 3}, "pivot": {"x": -3, "y": -2}}
        group = {"pos": {"x": 7, "y": 4}, "pivot": {"x": -99}, "children": [bar]}
        screen = {"size": size, "children": [group, {"id": "unused"}]}
        self.assertEqual(_screen(screen)["elements"], {"bar": dict(size, x=6.5, y=5)})
        screen["children"].append(bar)
        with self.assertRaisesRegex(ValueError, "Ambiguous"):
            _screen(screen)

    def test_loading_css_uses_only_tracked_screen_geometry(self):
        dist = Path(self.enterContext(tempfile.TemporaryDirectory()))
        build.loading_layout(dist)
        css = (dist / "loading-layout.css").read_text()
        for name, screen in ui_layouts.loading().items():
            prefix = f'#loading[data-layout="{name}"]'
            self.assertEqual(css.count(prefix), 8)
            bar = screen["elements"]["bar"]
            self.assertIn(f"{prefix} #progress {{ left: {bar['x']:g}px; top: {bar['y']:g}px", css)
            self.assertIn(f"{prefix} #loading-status", css)

    def test_loading_layout_rejects_bad_geometry_and_style(self):
        data = ui_layouts.loading()
        status = data["phone"]["elements"]["status"]
        with patch.object(ui_layouts, "_read", return_value=data):
            for change in ({"height": 0}, {"x": "4px"}, {"align": "left; color:red"}, {"extra": 0}):
                with (
                    self.subTest(change=change),
                    patch.dict(status, change),
                    self.assertRaises(ValueError),
                ):
                    ui_layouts.loading()
