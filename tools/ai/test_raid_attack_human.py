"""CPU checks for the human attack labels, conditional heads and native prior bridge."""

import gzip
import json
import tempfile
import unittest
from pathlib import Path

import numpy as np
import torch

if __package__:
    from . import raid_attack_human as human
    from . import train_raid_attack_destination as dest
    from . import train_raid_attack_human as trainer
    from .test_raid_attack_spatial import fixture
else:
    import raid_attack_human as human
    import train_raid_attack_destination as dest
    import train_raid_attack_human as trainer
    from test_raid_attack_spatial import fixture


class HumanAttackTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        torch.set_num_threads(1)

    def setUp(self):
        torch.manual_seed(912)
        self.model = human.HumanAttack().eval()
        b = self.board = fixture()[0]["input"]
        b["units"].extend([[3, 5, *b["units"][0][2:]], [4, 6, *b["units"][1][2:]]])
        # Slot 2 has two shooters and one charger with two destinations.
        # Slot 6 can only be charged. Slot 5 is the second movable raider.
        b["actions"].extend(
            [
                [3, 5, 2, 5, 3],
                [4, 5, 2, 5, 4],
                [4, 5, 2, 4, 3],
                [4, 5, 6, 3, 6],
                [2, 5, 0, 3, 4],
                [0, 0, 0, -1, -1],
                [1, 0, 0, -1, -1],
            ]
        )
        self.fire = dict(input=b, kind="fire", target=2, chosen=None)
        self.move = dict(input=b, kind="move", target=0, chosen=3)

    def test_one_slot_per_target_and_per_mover(self):
        fire, target = human.example(self.fire)
        move, label = human.example(self.move)
        self.assertEqual(target, (0, 1, 0))
        self.assertEqual(human.example(dict(self.fire, target=6))[1], (0, 5, 0))
        self.assertEqual(label, (1, 0, 1))
        self.assertEqual(human.example(dict(self.move, chosen=8))[1], (1, 4, 0))
        np.testing.assert_array_equal(move["command"], [self.board["actions"][i] for i in [1, 3]])
        self.assertEqual(fire["command"].shape, (0, 5))
        np.testing.assert_allclose(fire["extra"][1, :2], np.log1p([2, 1]))
        np.testing.assert_allclose(fire["extra"][4, 2:5], np.log1p([1, 2, 1]))
        self.assertEqual(fire["extra"][1, 5], 0.5)
        out = self.model(human.batch([fire, move], "cpu"))
        np.testing.assert_array_equal(
            out["valid"][0],
            [
                [False, True, True, False, False, True],
                [True, False, False, False, True, False],
            ],
        )
        self.assertTrue((out["scores"][~out["valid"]] < -1e8).all())

    def test_raster_roundtrip_and_padded_menus(self):
        small = fixture()[0]["input"]
        large = dict(self.board, shape=[13, 15], terrain="012" * 65)
        encoded = [human.observation(small), human.observation(large, 1)]
        x = human.batch(encoded, "cpu")
        self.assertEqual(encoded[0]["grid"].dtype, np.uint8)
        self.assertEqual(encoded[0]["grid"].shape, (9, 12))
        self.assertEqual(x["raster"].dtype, torch.bool)
        for i, b in enumerate((small, large)):
            h, w = b["shape"]
            orig = human.spatial.encode(b)["raster"]
            np.testing.assert_array_equal(x["raster"][i, :, :h, :w], orig)
            self.assertEqual(int(x["raster"][i].sum()), int(orig.sum()))
        self.assertFalse(x["command"][0].any())
        out = self.model(x)
        single = self.model(human.batch(encoded[:1], "cpu"))
        torch.testing.assert_close(out["mode"][0], single["mode"][0])
        torch.testing.assert_close(out["scores"][0, :, :4], single["scores"][0])
        self.assertFalse(out["valid"][0, :, 4:].any())
        self.assertTrue((out["cell"][0] < -1e8).all())
        with self.assertRaises(ValueError):
            human.batch([], "cpu")

    def test_mover_and_replay_outcome_cannot_leak_into_mode_or_object(self):
        a, b = [
            human.example(dict(self.fire, target=t, stars=s, old=not s))[0]
            for t, s in [(2, 0), (6, 3)]
        ]
        for k in a:
            np.testing.assert_array_equal(a[k], b[k])
        rows = [a, human.observation(self.board, 1), human.observation(self.board, 5)]
        output = self.model(human.batch(rows, "cpu"))
        for k in ("mode", "scores", "valid"):
            torch.testing.assert_close(output[k], output[k][:1].expand_as(output[k]))
        self.assertEqual((output["cell"] > -1e8).sum(1).tolist(), [0, 2, 1])

    def test_permutation_reindexes_only_the_conditional_destination(self):
        reverse = dict(self.board, actions=self.board["actions"][::-1])
        a, ya = human.example(self.move)
        b, yb = human.example(dict(self.move, input=reverse, chosen=len(reverse["actions"]) - 4))
        self.assertEqual(yb, (1, 0, 0))
        np.testing.assert_array_equal(a["command"][ya[2]], b["command"][yb[2]])
        out = self.model(human.batch([a, b], "cpu"))
        for k in ("mode", "scores"):
            torch.testing.assert_close(out[k][0], out[k][1])
        torch.testing.assert_close(out["cell"][0], out["cell"][1].flip(0))
        losses = human.per_example(out, torch.tensor([ya, yb]))
        torch.testing.assert_close(losses[0], losses[1])

    def test_reject_invalid_or_ambiguous_decisions(self):
        repeated = dict(self.board, actions=self.board["actions"] + [self.board["actions"][3]])
        invalid = [dict(self.fire, target=t) for t in (0, -1, 1, 4, 7, True, 2.0)]
        invalid += [dict(self.move, chosen=i) for i in (-1, 0, 5, 12, True, None)]
        invalid += [
            dict(self.fire, chosen=0),
            dict(self.move, input=repeated),
            dict(self.move, target=2),
            dict(self.move, target=False),
            dict(self.move, target=0.0),
            dict(self.move, kind="hold"),
        ]
        for row in invalid:
            with self.subTest(kind=row["kind"], target=row["target"], chosen=row["chosen"]):
                with self.assertRaises(ValueError):
                    human.example(row)
        with self.assertRaises(ValueError):
            human.observation(self.board, 2)
        for command in ([3, 1, 4, 8, 6], [4, 1, 0, 4, 2], [2, 1, 0, 12, 4]):
            with self.assertRaises(ValueError):
                human.observation(dict(self.board, actions=[command]))

    def test_forced_charge_and_move_have_zero_decision_loss(self):
        actions = self.board["actions"]
        rows = [
            dict(self.fire, input=dict(self.board, actions=[actions[5], actions[6]])),
            dict(self.move, input=dict(self.board, actions=[actions[8]]), chosen=0),
        ]
        x, y = trainer.collate([(*human.example(row), {}) for row in rows], [0, 1], "cpu")
        out = self.model(x)
        torch.testing.assert_close(out["mode"].softmax(1), torch.eye(2))
        torch.testing.assert_close(human.per_example(out, y), torch.zeros(2))

    def test_volley_transfer_and_gradients(self):
        with self.assertRaises(ValueError):
            self.model.initialize(human.spatial.SpatialAttack())
        parent = human.spatial.SpatialAttack(hierarchical=True, volley_targets=True)
        self.model.initialize(parent)
        for key, p in self.model.named_parameters():
            if not key.startswith(("choose.", "mode.", "cell.")):
                q = parent.get_parameter(key)
                torch.testing.assert_close(p, q)
                self.assertNotEqual(p.data_ptr(), q.data_ptr())
        rows = [(*human.example(row), {}) for row in (self.fire, self.move)]
        x, y = trainer.collate(rows, [0, 1], "cpu")
        out = self.model(x)
        losses = human.per_example(out, y)
        self.assertTrue(torch.isfinite(losses).all())
        # Only the move contributes a destination likelihood.
        cell_grad = torch.autograd.grad(losses.sum(), out["cell"], retain_graph=True)[0]
        self.assertFalse(cell_grad[0].any())
        self.assertGreater(float(cell_grad[1].abs().sum()), 0)
        losses.mean().backward()
        for name in (
            "first",
            "second",
            "blocks.0.qkv",
            "blocks.1.qkv",
            "mode.2",
            "choose.2",
            "cell.2",
        ):
            grad = self.model.get_parameter(name + ".weight").grad
            self.assertTrue(torch.isfinite(grad).all(), name)
            self.assertGreater(float(grad.abs().sum()), 0, name)

    def test_partition_weights_and_repeated_decisions(self):
        def sample(family, raid, step, split="fit", old=False, economic=False):
            return (
                None,
                None,
                dict(family=family, split=split, raid=raid, step=step, old=old, economic=economic),
            )

        rows = [sample("a", 1, i, old=i % 2 == 1, economic=i >= 2) for i in range(4)]
        rows += [sample("b", 2, 0), sample("c", 3, 0, "test")]
        fit, test = trainer.partition(iter(rows))
        self.assertEqual(test, rows[-1:])
        expected = np.array([0.5, 0.5, 0.5, 0.075, 1])
        np.testing.assert_allclose(trainer.weights(fit), expected / expected.mean(), rtol=1e-6)
        for bad in (
            rows[:1],
            test,
            rows + [rows[0]],
            rows + [sample("a", 4, 1, "test")],
            rows + [sample("b", 1, 9)],
            rows + [sample("d", 4, 0, "unknown")],
        ):
            with self.assertRaises(ValueError):
                trainer.partition(bad)

    def test_samples_and_conditional_metrics(self):
        split = {
            "1": dict(family="a", split="fit", old=False, bot=True, seen_spatial=False),
            "2": dict(family="b", split="exclude"),
        }
        rows = [
            dict(r, raid=1, step=i, old=False, economic=False, bot=True)
            for i, r in enumerate((self.fire, self.move, dict(self.move, chosen=8)))
        ]
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "decisions.gz"
            with gzip.open(path, "wt") as stream:
                for r in [*rows, dict(raid=2)]:
                    print(json.dumps(r), file=stream)
            records = list(trainer.samples(path, split))
            for change in (dict(old=True), dict(bot=False), dict(seen_spatial=True)):
                altered = {"1": dict(split["1"], **change)}
                with self.assertRaises(ValueError):
                    next(trainer.samples(path, altered))
            with gzip.open(path, "wt") as stream:
                print(json.dumps(dict(rows[0], target_id=1000)), file=stream)
            with self.assertRaises(ValueError):
                next(trainer.samples(path, split))
        self.assertEqual(len(records), 3)
        stats = trainer.evaluate(self.model, records, 2, "cpu")
        summary = trainer.summary(records, stats)
        self.assertEqual(
            [summary[k]["n"] for k in ("mode", "target", "mover", "cell")], [3, 1, 2, 1]
        )
        np.testing.assert_array_equal(stats[:, 6:8], [[3, 0], [2, 2], [2, 1]])
        one, three = trainer.hits(torch.zeros(1, 4), torch.tensor([2]))
        self.assertEqual((one.item(), three.item()), (0.25, 0.75))

    def test_destination_refinement_and_parent_pin(self):
        items = [human.observation(self.board, i) for i in [1, 5]]
        with self.assertRaises(ValueError):
            dest.extract(self.model, [human.observation(self.board)])
        z = dest.extract(self.model, items)
        self.assertFalse(z[0].requires_grad)
        self.assertTrue(z[1].abs().sum() > 0)
        head = dest.new_head(self.model)
        base = self.model(human.batch(items, "cpu"))["cell"]
        for flag in (False, True):
            torch.testing.assert_close(dest.logits(head, z, flag), base)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            parent = root / "human.pt"
            torch.save(dict(schema=human.SCHEMA, model=self.model.state_dict()), parent)
            samples = [
                (
                    *human.example(self.move),
                    dict(raid=i, step=1, family=str(i), split=split, old=False, economic=False),
                )
                for i, split in enumerate(("fit", "test"))
            ]
            report = dest.refine(samples, parent, root / "heads", "cpu", epochs=1)
            for name in ("control", "range"):
                self.assertEqual(report[name]["n"], 1)
                path = root / "heads" / (name + ".pt")
                model, saved, flag = dest.load(parent, path)
                self.assertEqual(flag, name == "range")
                values = dest.logits(saved, dest.extract(model, items), flag)
                self.assertTrue(torch.isfinite(values).all())
                self.assertLess(float(values[1, 1].detach()), -1e8)
                self.assertEqual(
                    bool(saved[0].weight[:, -dest.motion.FEATURES :].count_nonzero()), flag
                )
            with self.assertRaises(ValueError):
                dest.load(root / "heads" / "control.pt", root / "heads" / "range.pt")

    def test_checkpoint_roundtrip_and_schema(self):
        x = human.batch([human.observation(self.board, 1)], "cpu")
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "human.pt"
            torch.save(dict(schema=human.SCHEMA, model=self.model.state_dict()), path)
            restored = human.load(path)
            self.assertFalse(restored.training)
            expected = self.model(x)
            for k, v in restored(x).items():
                torch.testing.assert_close(v, expected[k])
            torch.save(dict(schema=human.spatial.SCHEMA), path)
            with self.assertRaises(ValueError):
                human.load(path)

    def test_propose_redistributes_only_stationary_shots(self):
        # Uniform target logits must give equal mass to slots 2 and 3, despite
        # two initiators for 2 and charge-only slot 6 being present in the menu.
        with torch.no_grad():
            for p in self.model.choose.parameters():
                p.zero_()
        prior = [0.1, 0.04, 0.2, 0.04, 0.3, 0.04, 0.04, 0.04, 0.04, 0.08, 0.08]
        request = dict(chain_input=self.board, prior=prior)
        reverse = dict(
            chain_input=dict(self.board, actions=self.board["actions"][::-1]), prior=prior[::-1]
        )
        one = dict(
            chain_input=dict(self.board, actions=self.board["actions"][:2]), prior=[0.8, 0.2]
        )
        result, other, unchanged = human.propose(self.model, [request, reverse, one], fraction=1)
        p = result["priors"]
        self.assertEqual(unchanged["priors"], one["prior"])
        self.assertAlmostEqual(sum(p), 1)
        self.assertAlmostEqual(p[0] + p[4], 0.3)
        self.assertAlmostEqual(p[2], 0.3)
        self.assertAlmostEqual(p[4] / p[0], 3)
        for i, a in enumerate(self.board["actions"]):
            if a[0] != 3:
                self.assertEqual(p[i], prior[i])
        np.testing.assert_allclose(p, other["priors"][::-1])
        self.assertEqual(human.propose(self.model, [request], fraction=0)[0]["priors"], prior)
