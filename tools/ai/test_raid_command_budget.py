import re
import tempfile
import unittest
from pathlib import Path

from tools.ai.raid_command_budget import (
    MAX_COMMANDS,
    MAX_REPLAY_COMMANDS,
    audit,
    audit_game,
    project_commands,
)
from tools.ai.raid_flow.store import Store, fingerprint


def deployment():
    return dict(
        phase="battle",
        energy=0,
        result=None,
        units=[dict(own=True, profile="a"), dict(own=True), dict(own=False, profile="b")],
    )


def trajectory(plies, current=1, final=2):
    return dict(
        split="train",
        family="f",
        stop="terminal" if final is not None else "turn_limit",
        stars=final,
        plies=plies,
        frames=[dict(reply=plies // 2, stars=current)],
    )


class CommandBudget(unittest.TestCase):
    def test_limit_matches_server(self):
        source = Path(__file__).resolve().parents[2] / "server/src/auto_raid/mod.rs"
        match = re.search(r"const MAX_COMMANDS: usize = (\d+);", source.read_text())
        self.assertEqual(int(match[1]), MAX_COMMANDS)
        match = re.search(r"const MAX_REPLAY_COMMANDS: usize = (\d+);", source.read_text())
        self.assertEqual(int(match[1]), MAX_REPLAY_COMMANDS)

    def test_budget_reserves_the_complete_queue_and_closure(self):
        game = dict(trajectory(5), command_costs=[[2, 2, 0], [1, 2, 1], [0, 0, 2]])
        self.assertEqual(audit_game(deployment(), game)["automatic"]["full_commands"], 8)
        short = project_commands(2, game, regular=5, total=8)
        self.assertEqual(short["projected_stars"], 0)
        self.assertEqual(short["forced_close"], "replay")
        self.assertEqual(short["replay_commands"], 6)
        # A blocked second vehicle needs a reservation but no actual command.
        longer = project_commands(2, game, regular=5, total=9)
        self.assertEqual(longer["forced_close"], "regular")
        self.assertEqual(longer["projected_stars"], 1)
        self.assertEqual(longer["regular_commands"], 5)
        self.assertEqual(longer["replay_commands"], 8)
        self.assertEqual(project_commands(2, game, 6, 9)["projected_stars"], 2)

    def test_reject_incomplete_or_corrupt_costs(self):
        for costs in ([], [[0, 2, 1]], [[2, 1, 1]], [[-1, 1, 1]], [[0, 0, 3]], [[0, 0]]):
            with self.assertRaises(ValueError):
                audit_game(deployment(), dict(trajectory(2), command_costs=costs))

    def test_placement_start_and_odd_final_ply(self):
        full = audit_game(deployment(), trajectory(508))
        self.assertEqual(full["minimum_commands"], 256)
        self.assertFalse(full["over_budget"])
        odd = audit_game(deployment(), trajectory(509))
        self.assertEqual(odd["minimum_commands"], 257)
        self.assertTrue(odd["over_budget"])
        self.assertFalse(odd["late_gain"])
        self.assertFalse(audit_game(deployment(), trajectory(509), 384)["over_budget"])

    def test_only_confirm_late_gains_with_evidence(self):
        game = trajectory(530, current=3, final=3)
        self.assertFalse(audit_game(deployment(), game)["late_gain"])
        game["frames"].insert(0, dict(reply=255, stars=1))
        result = audit_game(deployment(), game)
        self.assertTrue(result["late_gain"])
        self.assertFalse(result["late_first"])
        game["frames"][0]["stars"] = 0
        self.assertTrue(audit_game(deployment(), game)["late_first"])
        incomplete = audit_game(deployment(), trajectory(530, current=0, final=None))
        self.assertFalse(incomplete["settled"])
        self.assertFalse(incomplete["late_gain"])

    def test_reject_midgame_and_inconsistent_samples(self):
        with self.assertRaises(ValueError):
            audit_game(dict(deployment(), energy=1), trajectory(16))
        with self.assertRaises(ValueError):
            audit_game(deployment(), dict(trajectory(16), frames=[]))
        with self.assertRaises(ValueError):
            audit_game(deployment(), dict(trajectory(16), split="valid"))
        with self.assertRaises(ValueError):
            audit_game(deployment(), dict(trajectory(16), stop="turn_limit"))

    def test_only_count_fresh_committed_families_once(self):
        with tempfile.TemporaryDirectory() as folder:
            store = Store(Path(folder))
            card = store.put_json(dict(position=deployment(), family="f", split="train"))
            games = store.put_json(
                dict(attack=trajectory(510, final=3), defence=trajectory(960, final=None))
            )
            sample = dict(refresh=False, family="f", card=card, row=games)
            records = [sample, dict(sample, refresh=True)]
            store.record("samples/1", dict(records=records))
            with self.assertRaises(ValueError):
                audit(store, 1, 1)
            store.record("students/1", dict(samples=fingerprint(records)))
            result = audit(store, 1, 1)
            self.assertEqual(result["families"], 1)
            self.assertEqual(result["attack"]["late_triple"], 1)
            self.assertEqual(result["defence"]["turn_limit"], 1)
            self.assertEqual(result["defence"]["settled"], 0)
            store.record("samples/2", dict(records=records))
            store.record("students/2", dict(samples=fingerprint(records)))
            with self.assertRaises(ValueError):
                audit(store, 1, 2)
