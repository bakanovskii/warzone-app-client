import json
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

import numpy as np
import raid_opponent as opponent


def _value():
    return dict(
        format="warzone-self-play-value-v5",
        unit_encoder=[{"weights": [0.0]}],
        pvp_head=dict(
            hidden=[dict(weights=[0.0] * 119, bias=1.0, output=[0.0] * 4)],
            output_bias=[0.0] * 4,
        ),
    )


def _game(family):
    x = [0.0] * 135
    x[119] = 1.0 / 3
    attack = x.copy()
    attack[129] = 1.0
    frame = dict(
        inputs=x,
        attack_inputs=attack,
        attack_prediction=[0.25] * 4,
        reply=1,
        stock="move",
        played="move",
    )
    return dict(
        family=str(family),
        attack="actor",
        model="defence",
        digest="trace",
        split="train",
        plies=3,
        stop="terminal",
        payout=dict(stars=2),
        stars=2,
        frames=[frame],
    )


class OpponentTests(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.root = Path(d.name)
        self.actor = self.root / "base.actor.json"
        self.actor.write_text(json.dumps({"format": "warzone-self-play-policy-v9"}))
        self.leaf = self.actor.with_suffix(".leaf")
        self.leaf.write_text(json.dumps(_value()))
        self.defender = self.root / "value.json"
        self.defender.write_text(json.dumps(_value()))
        self.options = dict(
            actor=self.actor,
            defender_id="defence",
            defender_value=self.defender,
            out_dir=self.root / "out",
            steps=8,
        )

    def test_only_objective_head_changes_and_repeated_fit_is_stable(self):
        games = [_game(i) for i in range(30)]
        result, details = opponent.fit_opponent(games, **self.options)
        self.assertTrue(details["updated"])
        self.assertEqual(result.read_bytes(), self.actor.read_bytes())
        saved = json.loads(result.with_suffix(".leaf").read_bytes())
        self.assertTrue(saved.pop("pvp_objective_head")["standalone"])
        self.assertEqual(saved, _value())
        for path in (self.leaf, self.defender):
            self.assertEqual(json.loads(path.read_bytes()), _value())
        self.assertEqual(opponent.fit_opponent(reversed(games), **self.options), (result, details))
        self.assertLess(
            details["audit"]["after"]["stars_ce"], details["audit"]["before"]["stars_ce"]
        )
        with self.assertRaisesRegex(ValueError, "Cannot mix runs"):
            result.with_suffix(".leaf").write_text("corrupt")
            opponent.fit_opponent(games, **self.options)

    def test_holdout_has_no_effect_on_training_or_selection(self):
        games = [_game(i) for i in range(30)]
        result, report = opponent.fit_opponent(games, **self.options)
        groups = [set(f) for f in report["split"].values()]
        self.assertEqual(sum(map(len, groups)), 30)
        self.assertEqual(len(set.union(*groups)), 30)
        for g in games:
            if g["family"] in report["split"]["audit"]:
                g["stars"] = g["payout"]["stars"] = 3
        again, alt = opponent.fit_opponent(games, **dict(self.options, out_dir=self.root / "other"))
        self.assertEqual(
            result.with_suffix(".leaf").read_bytes(), again.with_suffix(".leaf").read_bytes()
        )
        self.assertEqual(report["history"], alt["history"])
        self.assertNotEqual(report["audit"], alt["audit"])

    def test_bad_stock_or_wrong_defender(self):
        for tag in (
            "val",
            "duplicate",
            "defender",
            "bad_prediction",
            "missing",
            "unforced",
            "side",
            "nan",
            "payout",
            "outside",
            "partial",
        ):
            g = _game(1)
            args = self.options.copy()
            if tag == "val":
                g["split"] = "valid"
            if tag == "defender":
                g["model"] = "other"
            if tag == "bad_prediction":
                g["frames"][0]["attack_prediction"] = [1.0, 0.0, 0.0, 0.0]
            if tag == "missing":
                g["frames"].pop(0)
            if tag == "unforced":
                g["frames"][0]["played"] = "illegal"
            if tag == "side":
                g["frames"][0]["inputs"][129] = 1.0
            if tag == "nan":
                g["frames"][0]["inputs"][42] = float("nan")
            if tag == "payout":
                g["payout"] = {"stars": 4}
            if tag == "outside":
                args["train_families"] = {"other"}
            if tag == "partial":
                args["train_families"] = {g["family"], "other"}
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                opponent.fit_opponent([g, g] if tag == "duplicate" else [g], **args)
        self.defender.write_text(json.dumps(dict(_value(), unit_encoder=[])))
        with self.assertRaisesRegex(ValueError, "encoder"):
            opponent.fit_opponent([_game(1)], **self.options)

    def test_skip_and_unresolved_repetition(self):
        rows = [_game(1), dict(_game(2), payout=None, stop="repetition", stars=None)]
        result, meta = opponent.fit_opponent(rows, **self.options)
        self.assertEqual(result, self.actor)
        self.assertFalse(meta["updated"])
        self.assertEqual(meta["counts"]["completed"], 1)
        self.assertEqual(meta["counts"]["positions"], 2)
        self.assertFalse((self.options["out_dir"] / "next.actor.json").exists())
        with self.assertRaisesRegex(ValueError, "Different fit"):
            opponent.fit_opponent(rows, seed=5, **self.options)

    def test_weighting(self):
        unit = np.zeros((1, 135), np.float32)
        data = {
            "a": [("g", unit, 1)],
            "b": [("g", unit.repeat(20, 0), 0), ("x", unit.repeat(5, 0), 3)],
        }
        x, y, w, _ = opponent._batch(data, ["a", "b"])
        self.assertEqual(len(x), 26)
        np.testing.assert_allclose([w[y == k].sum() for k in (1, 0, 3)], [0.5, 0.25, 0.25])

    def test_roster_follows_joint_identity(self):
        files = dict(actor=Path("a"), challenger=Path("b"), anchor=Path("c"))
        parents = deepcopy(files)
        self.assertEqual(opponent.next_roster(files, Path("a"), actor_id=str), files)
        roster = opponent.next_roster(files, Path("new"), actor_id=str)
        self.assertEqual(roster, dict(files, anchor=Path("new")))
        self.assertEqual(parents, files)
        self.assertEqual(opponent.next_roster(roster, Path("new"), actor_id=str), roster)
        with self.assertRaises(ValueError):
            opponent.next_roster(files, Path("new"), actor_id=lambda _: "duplicate")

    def test_gradient(self):
        rng = np.random.default_rng(42)
        x = rng.normal(size=(5, 3))
        y = np.array([0, 2, 1, 3, 0])
        params = [rng.normal(size=s) for s in ((4, 3), 4, (4, 4), 4)]
        prior = np.full((5, 4), 0.25)

        def loss():
            p = opponent._softmax(opponent._forward(x, params)[1])
            return float(
                (
                    -np.log(p[np.arange(5), y])
                    - 0.6 * np.log(np.where(y, p[:, 1:].sum(1), p[:, 0]))
                    - 0.15 * (prior * np.log(p)).sum(1)
                ).mean()
            )

        for a, g in zip(params, opponent._gradient(x, y, params, prior), strict=True):
            for ix in np.ndindex(a.shape):
                before = a[ix]
                a[ix] = before + 1e-6
                l1 = loss()
                a[ix] = before - 1e-6
                l2 = loss()
                a[ix] = before
                self.assertAlmostEqual(g[ix], (l1 - l2) / 2e-6, places=6)
