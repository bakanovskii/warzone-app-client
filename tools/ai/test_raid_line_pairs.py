"""Regression tests for comparisons between native replies."""

import unittest
from copy import deepcopy

import train_raid_line_pairs as pairs
from search_raid_lines import isolate_replies


def game(move, stars, followup=0):
    frames = []
    for i, action in enumerate([0, move, followup, 0, 0]):
        frames.append(
            dict(
                reply=i + 1,
                attack=0,
                stock=0,
                played=action,
                legal=4,
                visits=0,
                after=[action],
                inputs=[move if i > 1 else 0] + [0] * 134,
                policy_inputs=[action] + [0] * 104,
            )
        )
    return dict(
        split="train",
        family="family",
        start_digest="position",
        attack_sha256="attack",
        defence_sha256="defence",
        digest=f"{move}-{followup}",
        stars=stars,
        stop="terminal",
        frames=frames,
    )


class LinePairTests(unittest.TestCase):
    def test_order_and_weight_severity_separately_from_wins(self):
        data, stats = pairs.examples([game(2, 3), game(1, 1), game(0, 0)])
        self.assertEqual((stats["contrasts"], stats["contrasts_stars"]), (2, 1))
        for key in ("policy", "leaf"):
            ((_, x, y),) = data[key + "_stars"]
            self.assertEqual((x[0], y[0]), (1, 2))
            self.assertEqual([x[0] for _, x, _ in data[key]], [0, 0])
        a = ("a", [0], [1])
        b = ("b", [1], [0])
        self.assertLess(pairs.solve([a], "cpu", star_pairs=[b] * 50)[0], 0)
        with self.assertRaises(ValueError):
            pairs.solve([], "cpu", star_pairs=[b])

    def test_schedule_only_missing_games_after_real_forks(self):
        paths = [
            ["stock"] * 5,
            ["stock", "move", "shot", "stock", "stock"],
            ["stock", "screen", "stock", "stock", "stock"],
        ]
        frames = [game(0, 0)["frames"], game(1, 1, 1)["frames"], game(1, 2)["frames"]]
        jobs, reuse, forks = isolate_replies(paths, frames)
        self.assertEqual(len(forks), 2)
        self.assertEqual(len(jobs), 3)
        self.assertEqual(reuse, {0: 0, 1: 2, 2: 1})
        jobs, reuse, _ = isolate_replies(paths[:2], frames[:2])
        self.assertEqual(reuse, {0: 0})
        self.assertEqual(jobs[1], ("stock", "move", "stock", "stock", "stock"))
        frames[1][1]["attack"] = 1
        with self.assertRaises(ValueError):
            isolate_replies(paths, frames)

    def test_isolate_each_comparison_and_match_actual_moves_without_visits(self):
        a, b = game(1, 0), game(0, 1)
        for k in ("family", "start_digest", "attack_sha256", "defence_sha256"):
            self.assertEqual(pairs.examples([a, b | {k: "other"}])[1]["policy_examples"], 0)
        data, stats = pairs.examples(
            [b, a, a, game(1, 0, 1), b | dict(stop="turn_limit", stars=None)]
        )
        self.assertEqual((stats["duplicates"], stats["unfinished"]), (1, 1))
        for kind in ("leaf", "policy"):
            ((_, x, y),) = data[kind]
            self.assertEqual((x[0], y[0]), (1, 0))

    def test_inconsistent_continuations_cancel_first_action_vote(self):
        _, stats = pairs.examples(
            [game(1, 0), game(0, 1), game(1, 2, 1), game(0, 0, 1)], line_credit=True
        )
        self.assertEqual(stats["policy_conflict"], 1)

    def test_only_shared_controller_after_fork_can_teach_single_decision(self):
        games = [game(1, 0, 1), game(0, 2)]
        _, stats = pairs.examples(games)
        self.assertEqual(stats["different_followups"], 1)
        self.assertEqual((stats["policy_examples"], stats["leaf_examples"]), (0, 1))
        self.assertEqual(pairs.examples(games, line_credit=True)[1]["policy_examples"], 1)
        # Overrides in a common prefix are allowed.
        _, stats = pairs.examples([game(1, 0, 1), game(1, 2, 0)])
        self.assertEqual(stats["policy_examples"], 1)

    def test_early_terminal_can_teach_action_only(self):
        a, b = game(0, 0), game(1, 1)
        a["frames"] = a["frames"][:2]
        _, stats = pairs.examples([a, b])
        self.assertEqual((stats["policy_examples"], stats["leaf_examples"]), (1, 0))

    def test_reject_leakage_and_inconsistent_history(self):
        a, b = game(1, 0), game(0, 1)
        for change in (
            dict(split="test"),
            dict(settled_at_stop=1),
            dict(digest=a["digest"]),
            dict(stop="repetition"),
            dict(start_digest=""),
        ):
            with self.assertRaises(ValueError):
                pairs.examples([a, b | change])
        for i, k, v in [
            (0, "after", [4]),
            (1, "attack", 1),
            (1, "policy_inputs", []),
            (4, "played", 1),
            (4, "inputs", [float("nan")] * 135),
        ]:
            other = deepcopy(b)
            other["frames"][i][k] = v
            with self.assertRaises(ValueError):
                pairs.examples([a, other])

    def test_fit_is_bounded_and_invariant_to_loss_severity(self):
        policy = dict(
            format=pairs.ENTITY_FINISH, hidden=[dict(weights=[1] + [0] * 104, bias=0, output=0.1)]
        )

        def fit(stars):
            return pairs.fit([game(1, 0), game(0, stars)], policy, "cpu")

        trained, leaf, _ = fit(2)
        self.assertEqual(fit(2), fit(3))
        self.assertGreater(leaf[0], 0)
        self.assertGreater(trained["hidden"][0]["output"], 0.1)
        self.assertLessEqual(trained["hidden"][0]["output"], 0.1100001)
        self.assertEqual(policy["hidden"][0]["output"], 0.1)
        with self.assertRaises(ValueError):
            pairs.fit([game(1, 1)], policy, "cpu")

    def test_equal_weight_per_family(self):
        a = ("a", [0], [1])
        b = ("b", [1], [0])
        self.assertAlmostEqual(pairs.solve([a, a, a, b], "cpu")[0], 0.0)

    def test_selection_reverts_to_stock_for_missing_leaf_or_tie(self):
        x, y, z = ([i] + [0] * 134 for i in range(3))
        self.assertEqual(pairs.choose_line(y, [[x, z], [y, x]]), 1)
        self.assertEqual(pairs.choose_line(y, [[x, z], [z, x]]), 0)
        self.assertEqual(pairs.choose_line(y, [[x, z], [None, z]]), 0)
        with self.assertRaises(ValueError):
            pairs.choose_line(y, [[x, z], [y]])
