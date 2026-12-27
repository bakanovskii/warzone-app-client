"""Regression checks for the original ambient export semantics."""

import unittest

from import_timelines import project_symbol
from timelines import graph, with_offset


class AmbientExportTests(unittest.TestCase):
    def test_preserves_all_ordered_frames_and_source_rate(self):
        # Sparse Flash frameIndex values are metadata; the native loader creates
        # one AnimationFrame per entry, including empty entries.
        source = {
            "instId": "root",
            "frameRate": 15,
            "frames": [{"frameIndex": i * 4 + 1, "children": []} for i in range(50)],
        }
        clip = graph(project_symbol(source), {})
        self.assertEqual(clip["fps"], 15)
        self.assertEqual(len(clip["nodes"][0]["frames"]), 50)

    def test_change_keeps_its_position_and_references_original_instance(self):
        source = {
            "instId": "root",
            "frameRate": 8,
            "pos": {"x": 999},
            "frames": [
                {
                    "children": [
                        {
                            "instId": "sprite",
                            "pos": {"x": 3},
                            "pivot": {"x": -2},
                            "imageFileName": "0.png",
                        }
                    ]
                },
                {"children": [{"instId": "sprite", "pos": {"x": 9}}]},
                {"children": [{"instId": "sprite", "pos": {"x": 13}}]},
            ],
        }
        regions = {"0": {"x": 0, "y": 0, "width": 10, "height": 20, "frameX": -1, "frameY": -2}}
        clip = with_offset(graph(project_symbol(source), regions), 35)
        self.assertEqual(clip["nodes"][0]["pos"], [0, 0])
        self.assertEqual(clip["offset"], [0, 35])
        self.assertEqual(clip["nodes"][1]["sprite"]["rect"], [-3, 2, 10, 20])
        self.assertEqual(clip["nodes"][2], {"kind": "change", "pos": [18, 0], "target": 1})
        self.assertEqual(clip["nodes"][3]["target"], 1)

    def test_nested_clip_keeps_frames_and_instance_identity(self):
        source = {
            "instId": "root",
            "frameRate": 10,
            "frames": [
                {"children": [{"instId": "nested", "frames": [{}, {"children": []}]}]},
                {"children": [{"instId": "nested", "pos": {"x": 4, "y": 1.5}}]},
            ],
        }
        clip = graph(project_symbol(source), {})
        self.assertEqual(clip["nodes"][0]["frames"], [[1], [2]])
        self.assertEqual(clip["nodes"][1]["frames"], [[], []])
        self.assertEqual(clip["nodes"][2], {"kind": "change", "pos": [8, 3], "target": 1})

    def test_invalid_graphs_fail_before_publication(self):
        for row in (
            ["clip", 0, 0, []],
            ["change", 0, 0, 0],
            ["change", 0, 0, 2],
            ["clip", 0, 0, [[["change", 0, 0, 1]]]],
            ["image", 0, 0, 8],
            ["image", False, 0, 0],
            ["unknown", 0, 0, 0],
        ):
            with self.subTest(row=row), self.assertRaises(ValueError):
                graph({"fps": 10, "frames": [[row]]}, {})
        for invalid in (False, 0, -1, float("nan"), 999):
            with self.subTest(fps=invalid), self.assertRaises(ValueError):
                graph({"fps": invalid, "frames": [[]]}, {})
        with self.assertRaisesRegex(ValueError, "Unknown animation instance"):
            project_symbol(
                {
                    "frameRate": 10,
                    "instId": "root",
                    "frames": [{"children": [{"instId": "missing"}]}],
                }
            )


if __name__ == "__main__":
    unittest.main()
