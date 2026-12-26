import json
import unittest
from copy import deepcopy

if __package__:
    from .raid_stable_selection import select
else:
    from raid_stable_selection import select


def panels(gains, *, maps=5, opponents=2):
    return {
        str(i): [
            [f"card-{i}-{j // opponents}", j % opponents, 0, int(j < wins)]
            for j in range(maps * opponents)
        ]
        for i, wins in enumerate(gains)
    }


class StableSelectionTests(unittest.TestCase):
    def test_isolated_big_gain_cannot_beat_replicated_gains(self):
        roster = {"spike": panels([10, 0, 0, 0]), "stable": panels([1] * 4)}
        snapshot = deepcopy(roster)
        result = select("attack", roster)
        self.assertEqual(result["ranking"], ["stable", "spike"])
        self.assertEqual(result["finalists"], ["stable"])
        self.assertFalse(result["promoted"])
        spike = result["reports"]["spike"]
        self.assertEqual(spike["total"]["wins"], 10)
        self.assertEqual(spike["leave_one_out"]["0"]["wins"], 0)
        self.assertEqual(spike["reasons"], ["unstable_wins"])
        self.assertEqual(json.loads(json.dumps(result)), result)
        self.assertEqual(roster, snapshot)

    def test_ties_and_losses_retain_baseline(self):
        result = select("defence", {"weaker": panels([2, 1]), "same": panels([0, 0])})
        self.assertEqual(result["ranking"], ["same", "weaker"])
        self.assertEqual(result["finalists"], [])
        self.assertEqual(result["reports"]["weaker"]["total"]["wins"], -3)

    def test_unequal_blocks_use_rates_on_remaining_starts(self):
        trial = panels([1, 2, 4], opponents=3)
        trial["0"] = trial["0"][:3]
        result = select("attack", {"trial": trial}, opponents=3)
        report = result["reports"]["trial"]
        # With one group removed the scores are 6/30, 5/18 and 3/18.
        self.assertEqual(report["score"][:2], [3 / 18, 7 / 33])
        self.assertTrue(report["eligible"])

    def test_leave_one_out_star_loss_blocks_even_with_stable_wins(self):
        trial = panels([1, 5])
        trial["0"][1][2:] = [3, 1]
        report = select("attack", {"trial": trial})["reports"]["trial"]
        self.assertEqual(report["total"]["stars"], 4)
        self.assertEqual(report["leave_one_out"]["1"]["stars"], -1)
        self.assertEqual(report["reasons"], ["unstable_stars"])

    def test_defence_benefits_from_fewer_stars_and_triples(self):
        trials = {}
        # Same number of holds, same stars saved. Z avoids two more triples.
        for name, changes in (("z", [(3, 2), (2, 2)]), ("a", [(3, 3), (2, 1)])):
            trial = panels([0, 0])
            for rows in trial.values():
                rows[0][2:] = [1, 0]
                rows[1][2:] = changes[0]
                rows[2][2:] = changes[1]
            trials[name] = trial
        result = select("defence", trials)
        self.assertEqual(result["finalists"], ["z", "a"])
        z = result["reports"]["z"]["total"]
        self.assertEqual([z[k] for k in ("wins", "stars", "triples")], [2, 4, 2])

    def test_unfinished_bounds_do_not_reward_abandoning_a_losing_game(self):
        for role, worst in (("attack", 0), ("defence", 3)):
            with self.subTest(role=role):
                trial = panels([2, 2])
                trial["0"][0][2:] = [3 - worst, -1]
                trial["0"][1][2:] = [-1, worst]
                trial["1"][0][2:] = [-1, -1]
                settled = deepcopy(trial)
                settled["0"][0][3] = worst
                result = select(role, {"abort": trial, "finish": settled})
                self.assertEqual(result["ranking"], ["finish", "abort"])
                total = result["reports"]["abort"]["total"]
                self.assertEqual(total["old_missing"], 2)
                self.assertEqual(total["new_missing"], 2)
                self.assertEqual(total["pairs"], 17)
                self.assertEqual(total["complete_maps"], 8)
                for metric, change in (("wins", 3), ("stars", 9), ("triples", 3)):
                    self.assertEqual(total["lower_" + metric], total[metric] - change)
                self.assertEqual(result["finalists"], [])

    def test_coverage_per_group_and_completion_veto_are_distinct(self):
        trial = panels([10, 10, 10])
        trial["0"][0][3] = -1
        r = select("attack", {"trial": trial})["reports"]["trial"]
        self.assertEqual(r["reasons"], ["more_unfinished"])
        trial["0"][2][3] = -1
        trial["1"][0][2] = trial["1"][1][2] = -1
        r = select("attack", {"trial": trial})["reports"]["trial"]
        self.assertEqual(r["reasons"], ["coverage"])
        self.assertEqual(r["total"]["complete_maps"], 12)

    def test_shuffle_order_and_noncontender_cannot_change_existing_reports(self):
        trial = panels([3, 3])
        shuffled = {k: list(reversed(v)) for k, v in reversed(trial.items())}
        other = panels([2, 2])
        other["0"][2][3] = -1
        report = select("attack", {"z": trial})["reports"]["z"]
        both = select("attack", {"z": trial, "a": shuffled, "other": other})
        self.assertEqual(both["reports"]["z"], report)
        self.assertEqual(both["reports"]["a"], report)
        self.assertEqual(both["finalists"], ["a", "z"])

    def test_malformed_rows_and_changed_baseline(self):
        for field, value in (
            (0, True),
            (0, -1),
            (0, " "),
            (0, []),
            (1, -1),
            (1, 2),
            (1, False),
            (2, True),
            (2, 4),
            (2, 3.0),
            (3, -2),
            (3, None),
            (3, "0"),
            (2, 1),
        ):
            with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                trial = panels([1, 1])
                trial["0"][0][field] = value
                select("attack", {"z": trial, "a": panels([1, 1])})
        for row in ([1, 0, 0], {}, None):
            with self.subTest(row=row), self.assertRaises(ValueError):
                trial = panels([1, 1])
                trial["0"][0] = row
                select("attack", {"z": trial})

    def test_prespecified_schedule_catches_cohort_wide_omissions_and_swaps(self):
        trial = panels([3, 3])
        schedule = {k: [r[0] for r in v[::2]] for k, v in trial.items()}
        self.assertEqual(select("attack", {"x": trial}, schedule=schedule)["finalists"], ["x"])
        with self.assertRaises(ValueError):
            select("attack", {"x": trial}, schedule={"0": schedule["1"], "1": schedule["0"]})
        trial["1"] = trial["1"][:-2]
        with self.assertRaises(ValueError):
            select("attack", {"x": trial}, schedule=schedule)
        with self.assertRaises(ValueError):
            select("attack", {"x": trial, "y": panels([1, 1])})

    def test_missing_repeated_or_mixed_layouts(self):
        trial = panels([1, 1])
        rows = trial["0"]
        for malformed in (
            [],
            rows[:-1],
            [*rows, rows[0]],
            trial["1"],
            [[0, 0, 0, 1], [0, 1, 1, 1]],
        ):
            with self.subTest(rows=malformed), self.assertRaises(ValueError):
                select("defence", {"x": {**trial, "0": malformed}})

    def test_invalid_cohort(self):
        for bad in (None, {}, {"a": {}}, {"a": panels([3])}, {" ": panels([2, 2])}):
            with self.subTest(cohort=bad), self.assertRaises(ValueError):
                select("attack", bad)
        for count in (True, 1, 2.0):
            with self.subTest(count=count), self.assertRaises(ValueError):
                select("attack", {"a": panels([3, 3])}, opponents=count)
        with self.assertRaises(ValueError):
            select("defense", {"a": panels([3, 3])})
