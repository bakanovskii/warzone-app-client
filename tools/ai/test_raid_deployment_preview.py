"""Contract checks for the short-opening search and its training inputs."""

import json
import unittest
from unittest.mock import Mock, patch

from preview_raid_deployment import preview_search, simulate, training_rows


def start(name):
    return dict(raid=7, family="a", placement=name, mission={}, position={"units": []})


def trial(stars=None, action="hold"):
    return (
        dict(
            plies=1,
            termination="turn_limit" if stars is None else "terminal",
            payout=None if stars is None else dict(stars=stars),
        ),
        [dict(ply=1, side="attack", action=action)],
    )


class PreviewTest(unittest.TestCase):
    def setUp(self):
        self.group = [start(k) for k in ("original", "left", "right")]
        self.model = Mock()
        self.model.rank.return_value = {"left": 0.1, "right": 0.2}

    def search(self, run, budget=3):
        return preview_search(self.group, self.model, "mini", 1, budget, run)

    def test_skip_preview(self):
        for stars, budget in [(3, 3), (0, 1)]:
            run = Mock(return_value=[trial(stars)])
            chosen, log = self.search(run, budget)
            self.assertEqual(chosen, self.group[0])
            self.assertEqual(log[0]["preview_calls"], 0)
            run.assert_called_once_with(self.group[:1], 640)
        self.model.rank.assert_not_called()

    def test_restart_shortlist_and_count_unselected_trials(self):
        self.group.append(dict(start("copy"), duplicate_of="left"))
        run = Mock(side_effect=[[trial(1)], [trial(), trial()], [trial(3)]])
        chosen, log = self.search(run)
        self.assertEqual(chosen, self.group[2])
        self.assertEqual(run.call_args_list[1].args, (self.group[1:3], 1))
        self.assertEqual(run.call_args_list[2].args, ([self.group[2]], 640))
        self.assertEqual(log[0]["preview_plies"], 2)
        self.assertEqual(len(log), 2)

    def test_early_terminal_counted_once_and_ties_keep_original(self):
        run = Mock(side_effect=[[trial(2)], [trial(1), trial(2)]])
        chosen, log = self.search(run)
        self.assertEqual(chosen, self.group[0])
        self.assertEqual(log[0]["preview_calls"], 0)
        self.assertEqual([x["placement"] for x in log], ["original", "right", "left"])

    def test_reject_divergent_replay(self):
        run = Mock(side_effect=[[trial(1)], [trial(), trial()], [trial(3, "finish")]])
        with self.assertRaisesRegex(ValueError, "diverged"):
            self.search(run)

    def test_labels_and_future_events_cannot_change_inputs(self):
        row = dict(
            start("original"),
            preview_opponent="mini",
            split="valid",
            matchup="fixed",
            **trial(1)[0],
            moves=trial(1)[1],
        )
        later = dict(row, plies=2, moves=row["moves"] + [dict(ply=2)], payout={"stars": 3})
        before, after = training_rows([row, later], "mini", 1)
        self.assertEqual(before["features"], after["features"])
        self.assertNotEqual(before["payout"], after["payout"])
        for bad in [
            dict(row, preview_opponent="rules"),
            dict(row, moves=[]),
            dict(row, termination="turn_limit", payout=None),
        ]:
            with self.assertRaises(ValueError):
                list(training_rows([bad], "mini", 1))

    @patch("preview_raid_deployment.subprocess.run")
    def test_reject_wrong_raid_or_incomplete_response(self, run):
        outcome, moves = trial(2)
        for response in [
            "",
            json.dumps(dict(raid=2, outcome=outcome, moves=moves)),
            json.dumps(dict(raid=1, outcome=outcome, moves=[dict(ply=3)])),
        ]:
            run.return_value.stdout = response
            with self.assertRaises(ValueError):
                simulate(
                    ["arena", "--raid-defence-stress", "pack", "64", "640"],
                    self.group[:1],
                    "mini",
                    1,
                )


if __name__ == "__main__":
    unittest.main()
