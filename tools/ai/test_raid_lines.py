"""Contract tests for the native line search and independent win labels."""

import unittest
from copy import deepcopy

import search_raid_lines as lines
import torch
import train_raid_defence_win as win


def row(digest, stars=None, material=0.0):
    return {
        "stop": "terminal" if stars is not None else "turn_limit",
        "stars": stars,
        "digest": digest,
        "frames": [{"material": material, "stars": 0}],
    }


class LineTests(unittest.TestCase):
    def test_keep_stock_and_merge_only_full_histories(self):
        paths = lines.expand([()])[:4]
        values = [
            [row("a"), row("b")],
            [row("a"), row("b")],
            [row("a"), row("c", material=-0.5)],
            [row("d"), row("e", material=0.5)],
        ]
        self.assertEqual(lines.prune(paths, values, 2, 2), [paths[0], paths[2]])
        with self.assertRaises(ValueError):
            lines.prune(paths, values[:-1], 2, 2)
        with self.assertRaises(ValueError):
            lines.prune(paths[1:], values[1:], 2, 2)

    def test_search_expands_winning_followup_and_replays_to_completion(self):
        calls = []

        def evaluate(paths, plies):
            calls.append(plies)
            if plies == 80:
                return [[row(p, 0 if p == ("move", "shot") else 1)] for p in paths]
            return [
                [row(p, material=-0.5 if p in (("move",), ("move", "shot")) else 0.1)]
                for p in paths
            ]

        path, reason, candidates = lines.search(evaluate, 1, depth=2, width=2, limit=80)
        self.assertEqual(calls, [2, 4, 80])
        self.assertEqual((path, reason), (("move", "shot"), "wins"))
        self.assertEqual(candidates[0], ("stock", "stock"))
        with self.assertRaises(ValueError):
            lines.outcome(dict(row("early", 0), settled_at_stop="turn_limit"))

    def test_prefer_wins_with_complete_outcomes_only(self):
        paths = lines.expand([()])[:2]
        stock = [row("a", 1), row("b", 1)]
        alt = [row("c", 0), row("d", 3)]
        self.assertEqual(lines.select(paths, [stock, alt], 2), (1, "wins"))
        self.assertEqual(lines.select(paths, [stock, stock], 2), (0, "stock"))
        alt[1] = row("d")
        self.assertEqual(lines.select(paths, [stock, alt], 2), (0, "missing"))
        alt[1]["stars"] = 0
        with self.assertRaises(ValueError):
            lines.select(paths, [stock, alt], 2)


class DefenceWinTests(unittest.TestCase):
    def setUp(self):
        self.games = [
            dict(
                family=str(i),
                attack_sha256="attack",
                split="train",
                termination="terminal",
                payout={"stars": i},
                defence_line=[dict(reply=1, inputs=[0.1] * win.WIDTH, legal=2)],
            )
            for i in range(4)
        ]

    def test_loss_severity_does_not_change_win_weights(self):
        changed = deepcopy(self.games)
        changed[2]["payout"]["stars"] = 3
        nets = [win.fit(win.dataset(g, "train"), 45, "cpu", 2) for g in (self.games, changed)]
        for a, b in zip(nets[0].parameters(), nets[1].parameters(), strict=True):
            self.assertTrue(torch.equal(a, b))

    def test_reject_leaks_and_missing_coverage(self):
        with self.assertRaises(ValueError):
            win.dataset(self.games, "valid")
        with self.assertRaises(ValueError):
            win.dataset(self.games + self.games, "train")
        with self.assertRaises(ValueError):
            win.dataset(self.games[1:], "train")
        for game in self.games:
            game["defence_line"][0]["legal"] = 1
            game["defence_line"].append(dict(reply=2, inputs=[0.1] * win.WIDTH, legal=2))
        with self.assertRaises(ValueError):
            win.dataset(self.games, "train")

    def test_missing_and_provisional_results_are_not_labels(self):
        self.games[0]["defence_line"][0]["stars"] = 2
        self.games[2].update(termination="repetition", payout=None)
        data = win.dataset(self.games, "train")
        self.assertEqual(data[2].tolist(), [1, 0, 0])
        self.assertEqual(data[-1]["unsettled"], 1)
        self.games[2]["payout"] = {"stars": 1}
        with self.assertRaises(ValueError):
            win.dataset(self.games, "train")


if __name__ == "__main__":
    unittest.main()
