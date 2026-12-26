"""Contract for one supplementary TRAIN defence teacher on a recorded prefix."""

import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import Mock

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_experience, raid_horizon, raid_search_targets
from tools.ai.raid_flow import native, reanalysis
from tools.ai.raid_flow.store import FILES
from tools.ai.test_raid_continuations import game
from tools.ai.test_raid_flow_native import result


def target(frame):
    return dict(
        legal=3,
        budget=128,
        negative_limit=32,
        visits=[3, 125, 0],
        inputs=[[i] + [0] * 104 for i in range(3)],
        stock_index=frame["stock"],
        baseline_index=1,
        selected_index=1,
        source_indices=[0, 1, 2],
    )


class SurpriseTests(unittest.TestCase):
    def setUp(self):
        self.teacher = dict(budget=128, negative_limit=32, replies=[1])
        frames = game(length=5)(["stock"] * 5)[1]
        for frame, p in zip(frames, [0.0, 0.5, 0.4, 1.0, 1.0], strict=True):
            frame["stars"] = 0
            frame["attack_prediction"] = [p, 1 - p, 0, 0]
        frames[0]["search_target"] = target(frames[0])
        self.base = result(2, frames)
        self.shadow = result(None, deepcopy(frames[:3]), "b" * 64)
        replay = self.shadow["defence_line"]
        replay[0].pop("search_target")
        replay[-1]["search_target"] = target(replay[-1])

    def test_pivot_uses_forecast_change_and_excludes_already_searched_replies(self):
        frames = self.base["defence_line"]
        pivot = reanalysis.defence_pivot(frames)
        self.assertEqual(pivot["reply"], 3)
        self.assertEqual(pivot["swing_reply"], 4)
        self.assertEqual(pivot["uncertainty"], 1.0)
        for f in frames:
            f["stars"] = 3
        self.assertEqual(reanalysis.defence_pivot(frames), pivot)
        frames[2]["search_target"] = target(frames[2])
        self.assertEqual(reanalysis.defence_pivot(frames)["reply"], 2)
        frames[1]["legal"] = 1
        frames[3].pop("attack_prediction")
        self.assertIsNone(reanalysis.defence_pivot(frames))

    def test_no_extra_work_on_short_games_or_unreachable_decisions(self):
        query = Mock()
        for frames in ([], self.base["defence_line"][:2]):
            audit = reanalysis.defence(query, self.teacher, result(0, frames))
            self.assertEqual(audit, dict(verified=0, budget=128))
        query.assert_not_called()
        long_line = [
            dict(reply=i + 1, legal=1, attack_prediction=[1, 0, 0, 0])
            for i in range(reanalysis.DEPTH + 2)
        ]
        long_line[-2]["legal"] = 2
        long_line[-1]["attack_prediction"] = [0, 1, 0, 0]
        self.assertIsNone(reanalysis.defence_pivot(long_line))

    def test_attach_only_the_target_and_keep_original_outcome(self):
        task = dict(mode="defence", card=dict(family="a"), surprise_defence=True)
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            for name in FILES:
                (path / name).write_text(name)
            default = Mock(return_value=deepcopy(self.base))
            ordinary = native._observe(default, dict(task, surprise_defence=False), path)
            default.assert_called_once()
            self.assertNotIn("defence_teacher", ordinary)
            self.assertNotIn("command_costs", ordinary)
            costs = [[0, 0, frame["stars"]] for frame in self.base["defence_line"]]
            self.base["opponents"]["archived_attack"]["base"]["command_costs"] = costs
            query = Mock(side_effect=[self.base, self.shadow])
            updated = native._observe(query, task, path)
            self.assertEqual(updated["command_costs"], costs)
            invalid = deepcopy(self.base)
            invalid["opponents"]["archived_attack"]["base"]["command_costs"].pop()
            with self.assertRaisesRegex(ValueError, "command costs"):
                native._observe(Mock(return_value=invalid), task, path)
        self.assertEqual(query.call_count, 2)
        req = query.call_args.args[0]
        self.assertEqual(query.call_args.kwargs["turns"], 6)
        self.assertEqual(req["line_attack_prefix"], [[], [0], [0, 0]])
        self.assertEqual(req["defence_line"][:2], ["stock", "stock"])
        self.assertEqual(req["defence_line"][2]["replay"]["after"], [0, 0, 0])
        self.assertEqual(req["line_teacher"], dict(self.teacher, replies=[3]))
        for key in ("digest", "stars", "stop", "plies", "sampled_replies", "payout"):
            self.assertEqual(ordinary[key], updated[key])
        self.assertEqual(updated["frames"][0], ordinary["frames"][0])
        self.assertEqual(updated["frames"][2]["criticality"], [1, 0])
        self.assertEqual(raid_search_targets.extract([updated])[1]["roots"], 2)
        self.assertEqual(updated["defence_teacher"]["verified"], 1)
        self.assertEqual(len(updated["defence_teacher"]["prefix"]), 64)

    def test_long_game_extra_root_preserves_value_frames_and_replay_difficulty(self):
        import numpy as np

        from tools.ai.train_raid_line_value import examples

        frames = [
            dict(
                reply=i,
                stock=0,
                played=0,
                legal=3,
                inputs=[i] + [0] * 134,
                attack_inputs=[i] + [0] * 128 + [1] + [0] * 5,
                attack_prediction=[i / 100, 1 - i / 100, 0, 0],
            )
            for i in range(1, 101)
        ]
        frames[0]["search_target"] = target(frames[0])

        def capture(extra=None):
            rows = raid_horizon.sample_frames(frames, "paired", extra_reply=extra)
            return dict(
                family="position",
                split="train",
                attack="attacker",
                model="defender",
                digest="terminal",
                stars=2,
                payout=dict(stars=2),
                stop="terminal",
                frames=rows,
                plies=200,
                sampled_replies=[f["reply"] for f in rows],
            )

        old = capture()
        n = next(i for i in range(2, 64) if i not in old["sampled_replies"])
        frames[n - 1]["search_target"] = target(frames[n - 1])
        new = capture(n)
        self.assertEqual([f for f in new["frames"] if not f.get("policy_only")], old["frames"])
        self.assertEqual(len(new["frames"]), len(old["frames"]) + 1)
        self.assertEqual(raid_experience.difficulty(old, old), raid_experience.difficulty(old, new))
        with self.assertRaisesRegex(ValueError, "Unbound supplementary search"):
            examples([new])
        new["defence_teacher"] = dict(verified=1, reply=n)
        for a, b in zip(examples([old])[0], examples([new])[0], strict=True):
            np.testing.assert_array_equal(a, b)

    def test_reject_invalid_extra_reply(self):
        frames = self.base["defence_line"]
        for bad in (0, True, 2, len(frames)):
            with self.assertRaisesRegex(ValueError, "Invalid supplementary teacher"):
                raid_horizon.sample_frames(frames, "paired", extra_reply=bad)

    def test_prefix_divergence_and_missing_target_fail_before_attachment(self):
        for key in ("attack", "stock", "played", "reply", "after", "legal", "policy_inputs"):
            with self.subTest(key=key):
                bad = deepcopy(self.shadow)
                bad["defence_line"][0][key] = "changed"
                with self.assertRaisesRegex(ValueError, "teacher diverged"):
                    reanalysis.defence(Mock(return_value=bad), self.teacher, self.base)
        for mutation in (None, dict(budget=20), dict(stock_index=1)):
            bad = deepcopy(self.shadow)
            frame = bad["defence_line"][-1]
            if mutation:
                frame["search_target"].update(mutation)
            else:
                frame.pop("search_target")
            with self.assertRaisesRegex(ValueError, "inconsistent defence teacher"):
                reanalysis.defence(Mock(return_value=bad), self.teacher, self.base)
        self.assertNotIn("search_target", self.base["defence_line"][2])

    def test_only_training_defence_and_joint_modes_may_request_the_teacher(self):
        for mode, flag in (("match", True), ("attack", True), ("defence", 1)):
            task = dict(mode=mode, card=dict(family="a", split="train"), surprise_defence=flag)
            with self.assertRaisesRegex(ValueError, "Invalid task metadata"):
                native.run(task, None, None, None, None)


if __name__ == "__main__":
    unittest.main()
