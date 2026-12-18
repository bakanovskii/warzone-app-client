import copy
import io
import unittest

import numpy as np
import torch
from raid_continuous import Learner, Replay, Shard, verified_targets, visit_target


def sample(family="a"):
    x = [1.0] + [0.0] * 104
    y = [-1.0] + [0.0] * 104
    z = [0.0] * 105
    pos = np.zeros((2, 135), np.float32)
    pos[:, 125:129] = [0.0, 0.3, 0.65, 1.0]
    pos[:, 129] = 1.0
    pos[1, 0] = 1.0
    return dict(
        roots=[(family, [x, y, z], [4, 1, 0], 0.25)],
        positions=[pos],
        families=[family],
        payouts=[0],
        labels={"policy": [(family, x, y)], "value_hold": [(family, *pos)]},
    )


def learner(seed=3, bias=0.1):
    p = dict(hidden=[dict(weights=[0.01] * 105, bias=bias, output=0.2)])
    v = dict(
        pvp_head=dict(
            output_bias=[0.1] * 4,
            hidden=[dict(weights=[0.01] * 119, bias=0.1, output=[0.1, 0.2, 0.3, 0.4])],
        )
    )
    return Learner(p, v, "cpu", seed)


class ContinuousTests(unittest.TestCase):
    def test_recent_verified_mass_respects_families_and_objectives(self):
        x = sample()["roots"][0][1][:2]
        rows = [(f, x, [9, 1], 1.0) for f in "abbca"]
        kinds = ["rescue"] * 4 + ["hold"]
        args = (rows, kinds, set("abc"), "cpu")
        _, mass = verified_targets(*args, latest={"b", "c"}, recent=0.4)
        torch.testing.assert_close(mass, torch.tensor([0.1, 0.1, 0.1, 0.2, 0.5]))
        batch, mass = verified_targets(*args, latest={"b", "c"}, recent=1)
        self.assertEqual(len(batch), 4)
        torch.testing.assert_close(mass, torch.tensor([0.0, 0.25, 0.25, 0.5]))
        with self.assertRaises(ValueError):
            verified_targets(*args, latest={"reserved"}, recent=0.2)
        with self.assertRaises(ValueError):
            verified_targets(*args, recent=1)

    def test_visit_sensitivity_preserves_sampling_correction(self):
        shard = Shard.load("one", sample())
        _, target, correction = shard.roots[0]
        np.testing.assert_array_equal(target, [1, 0, 0])
        np.testing.assert_allclose(correction, [0, 0, np.log(4)])
        np.testing.assert_allclose(visit_target([1, 1, 0], True), [0.5, 0.5, 0])
        np.testing.assert_allclose(visit_target([4, 1, 0], False), [0.8, 0.2, 0])
        for bad in ([0, 0], [1], [1.4, 1], [-1, 1], [1, float("nan")]):
            with self.assertRaises(ValueError):
                visit_target(bad, True)

    def test_invalid_archive(self):
        for bad in (
            dict(roots=[]),
            dict(positions=[]),
            dict(payouts=[1.5]),
            dict(payouts=[4]),
            dict(families=["a", "b"]),
            dict(labels={"unknown": []}),
            dict(labels=sample("z")["labels"]),
        ):
            with self.subTest(field=next(iter(bad))), self.assertRaises(ValueError):
                Shard.load("one", {**sample(), **bad})
        with self.assertRaises(ValueError):
            Shard.load("one", sample(), discount=2)

    def test_families_then_games_then_frames(self):
        data = sample()
        pos = data["positions"][0]
        data.update(families=["a", "a", "b"], payouts=[0, 1, 3], positions=[pos[:1], pos, pos])
        shard = Shard.load("one", data)
        np.testing.assert_allclose(shard.position_mass, [0.25, 0.125, 0.125, 0.25, 0.25])
        replay = Replay(["reserved"])
        replay.append(shard)
        other = sample("c")
        other["labels"] = {}
        replay.append(Shard.load("two", other))
        np.testing.assert_allclose(replay.distribution(0.25), [0.5, 0.5])
        self.assertAlmostEqual(replay.contrasts("policy", "cpu", 0.25)[1].sum().item(), 1.0)
        self.assertIsNone(replay.contrasts("policy", "cpu", 1.0))
        for digest, family in [("three", "b"), ("three", "reserved"), ("one", "d")]:
            with self.assertRaises(ValueError):
                replay.append(Shard.load(digest, sample(family)))
        self.assertEqual(replay.history, ["one", "two"])

    def test_verified_distribution_separate_from_visits(self):
        a, b = sample()["roots"][0][1][:2]
        row = ("a", [a, b], [9, 1], 1.0)
        menus, w = verified_targets([row] * 3, ["hold", "hold", "stars"], {"a"}, "cpu")
        torch.testing.assert_close(w, torch.full((3,), 1 / 3))
        torch.testing.assert_close(menus[0, :, 105], torch.tensor([0.9, 0.1]))
        for bad, kind in [
            (("z", *row[1:]), "hold"),
            (row, "bad"),
            ((*row[:2], [1, 0], 1.0), "hold"),
            ((*row[:3], 0.5), "hold"),
        ]:
            with self.assertRaises(ValueError):
                verified_targets([bad], [kind], {"a"}, "cpu")
        replay = Replay(["reserved"])
        replay.append(Shard.load("one", sample()))
        v = dict(roots=[row], kinds=["rescue"])
        net = learner()
        net.update(replay, steps=1, verified=v)
        v["roots"] = [("reserved", *row[1:])]
        with self.assertRaises(ValueError):
            net.update(replay, steps=1, verified=v)

    def test_checkpoint_retains_optimizer_anchor_rng_and_history(self):
        r = Replay()
        r.append(Shard.load("one", sample()))
        original = learner()
        base = copy.deepcopy(original.base)
        original.update(r, steps=2)
        buf = io.BytesIO()
        torch.save(original.state(r), buf)
        buf.seek(0)
        state = torch.load(buf, weights_only=True)
        other = learner(11)
        other.restore(state, r)
        r.append(Shard.load("two", sample("b")))
        self.assertEqual(original.update(r, steps=2), other.update(r, steps=2))
        self.assertEqual(other.steps, 4)
        self.assertEqual(original.export(), other.export())
        self.assertEqual(base, original.base)
        self.assertNotEqual(base, other.export())
        with self.assertRaises(ValueError):
            other.restore(state, r)
        for discount, bias in ((False, 0.1), (True, 0.2)):
            replay = Replay()
            replay.append(Shard.load("one", sample(), discount))
            with self.assertRaises(ValueError):
                learner(bias=bias).restore(state, replay)

    def test_invalid_options(self):
        r = Replay()
        r.append(Shard.load("one", sample()))
        net = learner()
        for bad in (
            {"steps": 0},
            {"recent": 1.1},
            {"contrast": float("nan")},
            {"imitation": -1},
            {"anchor_weight": float("inf")},
        ):
            with self.assertRaises(ValueError):
                net.update(r, **{"steps": 1, **bad})
        self.assertEqual(net.steps, 0)

    def test_only_real_games_calibrate_even_after_adding_saved_forks(self):
        r = Replay(["reserved"])
        with self.assertRaises(ValueError):
            r.append(Shard.comparisons("bad", sample("reserved")["labels"]))
        with self.assertRaises(ValueError):
            Shard.comparisons("empty", {})
        first = Shard.comparisons("one", sample("x")["labels"])
        r.append(first)
        with self.assertRaises(ValueError):
            r.distribution(0.25)
        d = sample("a")
        d["positions"] *= 3
        d["families"] = ["a", "b", "c"]
        d["payouts"] = [0, 1, 2]
        r.append(Shard.load("two", d))
        r.append(Shard.comparisons("three", sample("y")["labels"]))
        np.testing.assert_array_equal(r.distribution(0.25), [0, 1, 0])
        np.testing.assert_allclose(r.distribution(0.25, key="policy"), [0.25, 0.25, 0.5])
        np.testing.assert_allclose(r.contrasts("policy", "cpu", 0)[1].numpy(), [1 / 3] * 3)
        net = learner()
        net.update(r, steps=1)
        self.assertEqual(net.state(r)["history"], ["one", "two", "three"])
