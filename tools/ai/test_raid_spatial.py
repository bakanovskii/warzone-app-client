import copy
import gzip
import json
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_spatial as s
    from . import raid_spatial_replay as replay
    from . import raid_spatial_train as train
else:
    import raid_spatial as s
    import raid_spatial_replay as replay
    import raid_spatial_train as train


def frame():
    defender = [1, 2, 0.25, 0.25, 0.5, 1, 0.75, 0.5, 0.5, 0, 0, 0, 0, 1, 1, 0, 1]
    raider = [4, 5, 0.25, 0.25, 1, 1, 0.25, 0.5, 0.5, 0, 0, 0, 1, 0, 0, 0, 1]
    dead = [3, 3, 0.25, 0.25, 0, 1, 0.25, 0.5, 0.5, 0, 0, 0, 1, 0, 0, 0, 0]
    board = dict(
        shape=[12, 13],
        terrain="012" * 52,
        globals=[0] * 9,
        units=[defender, raider, dead],
        actions=[[0, 0, 0, -1, -1], [3, 1, 2, 4, 5]],
    )
    return dict(
        command=1,
        board=dict(input=board, visits=[1, 3]),
        labels=dict(win=1, stars=0, hq=1, opponent=2, hp=[0, 24, 0]),
    )


class SpatialTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def test_seven_losses_have_gradients_for_each_encoder(self):
        for arch in s.ARCH:
            with self.subTest(arch=arch):
                net = s.Spatial(arch)
                x = s.batch([s.example(frame())])
                y = net(x)
                for t in y.values():
                    t.retain_grad()
                parts = s.losses(y, x)
                self.assertEqual(tuple(parts), s.HEADS)
                s.objective(parts, x, 7).backward()
                for name, t in y.items():
                    self.assertTrue(torch.isfinite(t.grad).all(), name)
                    self.assertGreater(t.grad.abs().sum().item(), 0, name)
                self.assertGreater(next(net.encoder.parameters()).grad.abs().sum(), 0)

    def test_no_targets_in_inputs(self):
        a = frame()
        b = copy.deepcopy(a)
        b["labels"].update(win=0, stars=3, hq=0, opponent=3, hp=[13, 0, 0])
        b["board"]["visits"] = [4, 0]
        x, y = s.example(a), s.example(b)
        for k in s.encode(a["board"]["input"]):
            np.testing.assert_equal(x[k], y[k])
        np.testing.assert_equal(x["p"], [0.25, 0.75])
        np.testing.assert_equal(x["unit_mask"], [True, True, False])
        np.testing.assert_equal(x["damage"], [0.5, 0.25, 0])

    def test_absent_targets_are_not_inferred_deaths(self):
        row = frame()
        row["labels"].update(opponent=-1, hp=[None, None, 0], hq=None)
        x = s.batch([s.example(row)])
        net = s.Spatial("gnn")
        losses = s.losses(net(x), x)
        for name in ("hq", "survival", "damage", "opponent"):
            self.assertEqual(losses[name].item(), 0)
        self.assertTrue(torch.isfinite(s.objective(losses, x, 7)))

    def test_padding_and_dead_units_have_no_effect(self):
        a = frame()["board"]["input"]
        b = copy.deepcopy(a)
        b["units"][-1][6] = 9000
        b["units"].append(b["units"][-1])
        c = copy.deepcopy(a)
        c["actions"] += [[2, 1, 0, 3, 4]]
        for arch in s.ARCH:
            model = s.Spatial(arch).eval()
            single = s.recommend(model, [a])[0]
            paired = s.recommend(model, [b, c])[0]
            for k in ("priors", "stars"):
                np.testing.assert_allclose(single[k], paired[k], atol=1.0e-6)
                self.assertAlmostEqual(sum(paired[k]), 1, places=6)
        c["actions"] = [[3, 1, 3, 3, 3]]
        with self.assertRaisesRegex(ValueError, "masked unit"):
            s.encode(c)

    def test_menu_order_and_empty_menu(self):
        board = frame()["board"]["input"]
        reversed_menu = dict(board, actions=board["actions"][::-1])
        blank = dict(board, actions=[], units=[])
        attack = dict(board, globals=[1] + [0] * 8)
        out = s.recommend(
            s.Spatial("cnn").eval(), [board, reversed_menu, blank, attack], details=True
        )
        np.testing.assert_allclose(out[0]["priors"], out[1]["priors"][::-1], atol=1e-6)
        self.assertEqual(out[0]["action"], board["actions"][out[0]["best"]])
        self.assertEqual([u["index"] for u in out[0]["units"]], [1, 2])
        self.assertEqual(out[2]["priors"], [])
        self.assertEqual(out[2]["units"], [])
        self.assertIsNone(out[2]["best"])
        self.assertEqual(out[3]["priors"], [0.5, 0.5])
        self.assertIsNone(out[3]["best"])
        json.dumps(out, allow_nan=False)

    def test_malformed_targets(self):
        broken = frame()["board"]["input"]
        broken["actions"] = [[3, 1, 0, 4, 5]]
        with self.assertRaisesRegex(ValueError, "actor/target"):
            s.encode(broken)
        for visits in ([0, 0], [-1, 4], [1, 1, 1], [float("nan"), 1]):
            row = frame()
            row["board"]["visits"] = visits
            with self.assertRaises(ValueError):
                s.example(row)

    def test_next_attack_is_not_current_command(self):
        sample = frame()
        roster = [dict(uid=k, id=1000 + i, own=False, hp_max=32) for i, k in enumerate("abc")]
        raid = dict(
            start=dict(units=roster),
            payout_stars=2,
            attacker_won=True,
            steps=[
                dict(command="Skip"),
                dict(
                    command={"AttackAll": "b"},
                    observed=[["c", 3, 3, 0], ["a", 1, 2, 1], ["b", 4, 5, 20]],
                ),
            ],
        )
        first = replay.labels(raid, sample)
        self.assertEqual(first["opponent"], replay.COMMANDS.index("AttackAll"))
        self.assertEqual(first["hp"], [1, 20, 0])
        self.assertEqual(first["hq"], 1)
        self.assertEqual(first["win"], 0)
        sample["command"] = 2
        self.assertEqual(replay.labels(raid, sample)["opponent"], -1)

    def test_family_leak_and_duplicate_raid_fail_closed(self):
        with tempfile.TemporaryDirectory() as root:
            paths = []
            for i, tag in enumerate(train.FOLDS):
                path = Path(root) / f"{i}.gz"
                paths.append(path)
                row = dict(source="one", turns=4, raid=i, split=tag, family=tag, frames=[frame()])
                with gzip.open(path, "wt") as f:
                    json.dump(row, f)
            train.audit(paths)
            for update in (dict(family="train"), dict(raid=0), dict(source="two")):
                with gzip.open(paths[-1], "wt") as f:
                    json.dump(row | update, f)
                with self.assertRaises(ValueError):
                    train.audit(paths)

    def test_repeated_frames_do_not_overweight_one_game(self):
        means = train.group([[0.0], [0.0], [1.0], [0.25]], [("a", 1), ("a", 1), ("a", 2), ("b", 3)])
        self.assertEqual(means["a"][0], 0.5)
        self.assertEqual(means["b"][0], 0.25)

    def test_worker_refuses_two_head_ablation(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "checkpoint.pt"
            net = s.Spatial("cnn").eval()
            state = dict(schema=1, arch="cnn", model=net.state_dict())
            torch.save(dict(**state, heads=2), path)
            with self.assertRaises(ValueError):
                s.load(path)
            torch.save(dict(**state, heads=7), path)
            board = frame()["board"]["input"]
            self.assertEqual(s.recommend(net, [board]), s.recommend(s.load(path), [board]))


if __name__ == "__main__":
    unittest.main()
