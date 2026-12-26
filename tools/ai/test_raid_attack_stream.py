"""Ordered attack collection, overlap, workload isolation and provenance."""

import asyncio
import gzip
import io
import json
import random
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from importlib.util import find_spec
from pathlib import Path
from unittest.mock import AsyncMock, patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow.attack_stream import collect
from tools.ai.raid_flow.native import LEAGUE
from tools.ai.raid_flow.store import fingerprint


class AttackStreamTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.starts = [
            (dict(family=str(i), split="train"), ["p", "v", "d", str(i), "plan"]) for i in range(5)
        ]
        self.pool = AsyncMock()
        self.params = dict(seed=123, batch_size=2, allowed=set("01234"))

    async def test_overlap_with_bounded_queue_and_in_order_delivery(self):
        seen = []
        batches = []
        second = asyncio.Event()
        current = asyncio.Event()

        async def game(task, team):
            family = task["card"]["family"]
            self.assertTrue(task["dense_attack"])
            self.assertEqual(task["seed"], 123)
            seen.append(family)
            if family == "0":
                await second.wait()
            if family == "2":
                second.set()
                await current.wait()
            return dict(
                family=family,
                split="train",
                attack=fingerprint(team[:2]),
                model=fingerprint([LEAGUE, *team[2:]]),
            )

        async def consume(offset, games):
            if offset == 0:
                self.assertCountEqual(seen, "0123")
                current.set()
            batches.append((offset, "".join(g["family"] for g in games)))

        self.pool.run.side_effect = game
        async with asyncio.timeout(3):
            await collect(self.pool, self.starts, consume=consume, **self.params)
        self.assertEqual(batches, [(0, "01"), (2, "23"), (4, "4")])

    async def test_previous_lengths_order_dispatch_only_within_the_window(self):
        starts = [
            (dict(card, position=dict(units=[{}] * n)), team)
            for (card, team), n in zip(self.starts, [1, 3, 1, 2, 9], strict=True)
        ]
        prior = dict(zip("01234", [4, 3, 7, 2, 20], strict=True))
        issued = []
        batches = []

        async def game(task, team, *, prefer_fast):
            self.assertTrue(prefer_fast)
            self.assertEqual(set(task), {"mode", "card", "seed", "dense_attack"})
            family = task["card"]["family"]
            issued.append(family)
            return dict(
                family=family,
                split="train",
                attack=fingerprint(team[:2]),
                model=fingerprint([LEAGUE, *team[2:]]),
            )

        async def consume(offset, games):
            if offset == 0:
                self.assertEqual(issued, list("1203"))
            batches.append((offset, "".join(g["family"] for g in games)))

        self.pool.run.side_effect = game
        await collect(self.pool, starts, prior_plies=prior, consume=consume, **self.params)
        self.assertEqual(issued, list("12034"))
        self.assertEqual(batches, [(0, "01"), (2, "23"), (4, "4")])

    async def test_initial_size_needs_no_history_and_counts_only_troops_for_length(self):
        starts = [
            (dict(card, position=dict(units=[dict(kind=k) for k in kinds])), team)
            for (card, team), kinds in zip(
                self.starts[:3],
                [["unit", "decor", "decor"], ["unit", "unit"], ["unit", "building"]],
                strict=True,
            )
        ]
        issued = []

        async def game(task, team, *, prefer_fast):
            self.assertTrue(prefer_fast)
            family = task["card"]["family"]
            issued.append(family)
            return dict(
                family=family,
                split="train",
                attack=fingerprint(team[:2]),
                model=fingerprint([LEAGUE, *team[2:]]),
            )

        self.pool.run.side_effect = game
        with self.assertRaises(ValueError):
            await collect(
                self.pool,
                starts,
                order_by_size=True,
                prior_plies=dict.fromkeys("012", 1),
                consume=AsyncMock(),
                **self.params,
            )
        self.pool.run.assert_not_called()
        await collect(self.pool, starts, order_by_size=True, consume=AsyncMock(), **self.params)
        self.assertEqual(issued, list("102"))

    async def test_previous_lengths_require_a_complete_train_window_before_dispatch(self):
        prior = dict.fromkeys("01234", 4)
        for invalid in ({}, dict(prior, foreign=1), *(prior | {"4": n} for n in (-1, True, 2.5))):
            with self.assertRaisesRegex(ValueError, "length"):
                await collect(
                    self.pool, self.starts, consume=AsyncMock(), prior_plies=invalid, **self.params
                )
        self.pool.run.assert_not_called()

    async def test_invalid_window_fails_before_queueing(self):
        card, team = self.starts[0]
        for starts in (
            [],
            self.starts + [(card, team)],
            [(dict(card, split="valid"), team)],
            [(dict(card, family="unknown"), team)],
            [(card, team[:-1])],
            [(card, team), (self.starts[1][0], ["other", *team[1:]])],
        ):
            with self.assertRaises(ValueError):
                await collect(self.pool, starts, consume=AsyncMock(), **self.params)
        self.pool.run.assert_not_called()

    async def test_opt_in_teacher_rejects_a_shallow_reply(self):
        consume = AsyncMock()
        with self.assertRaises(ValueError):
            await collect(
                self.pool,
                self.starts,
                dense=False,
                dense_teacher=True,
                consume=consume,
                **self.params,
            )
        self.pool.run.assert_not_called()
        card, team = self.starts[0]
        game = dict(
            family=card["family"],
            split="train",
            attack=fingerprint(team[:2]),
            model=fingerprint([LEAGUE, *team[2:]]),
            roots=[dict(ply=0, teacher_budget=32)],
            attack_teacher=dict(budget=256, verified=1, decisions=[dict(ply=0)]),
        )
        self.pool.run.return_value = game
        with self.assertRaises(ExceptionGroup) as raised:
            await collect(
                self.pool, self.starts[:1], dense_teacher=True, consume=consume, **self.params
            )
        self.assertIsInstance(raised.exception.exceptions[0], ValueError)
        self.assertTrue(self.pool.run.call_args.args[0]["dense_teacher"])
        consume.assert_not_awaited()
        game["roots"][0]["teacher_budget"] = 256
        await collect(
            self.pool, self.starts[:1], dense_teacher=True, consume=consume, **self.params
        )
        consume.assert_awaited_once_with(0, [game])

    async def test_wrong_actor_never_reaches_learner(self):
        consume = AsyncMock()
        self.pool.run.return_value = dict(family="0", split="train", attack="stale")
        with self.assertRaises(ExceptionGroup) as raised:
            await collect(self.pool, self.starts[:1], consume=consume, dense=False, **self.params)
        self.assertIsInstance(raised.exception.exceptions[0], ValueError)
        self.assertNotIn("dense_attack", self.pool.run.call_args.args[0])
        consume.assert_not_called()


@unittest.skipUnless(
    find_spec("torch") and find_spec("numpy"), "The v5 training checks require PyTorch and NumPy"
)
class DenseTrainingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        from tools.ai import raid_attack_stream

        cls.stream = raid_attack_stream
        cls.stream.torch.set_num_threads(1)

    def setUp(self):
        from tools.ai.test_raid_attack_spatial import fixture

        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.data = self.root / "dense.jsonl.gz"
        self.split = self.root / "split.json"
        self.cache = self.root / "records.bin"
        board = fixture()[0]["input"]
        self.roles = {}
        with gzip.open(self.data, "wt") as f:
            for raid, (family, role) in enumerate(
                [("a", "fit"), ("b", "test"), ("a", "fit"), ("c", "fit"), ("d", "exclude")]
            ):
                self.roles[str(raid)] = dict(family=family, split=role)
                start = dict(
                    kind="start",
                    raid=raid,
                    old=True,
                    bot=False,
                    **{k: board[k] for k in ("shape", "terrain", "units")},
                )
                fire = dict(
                    raid=raid,
                    step=0,
                    kind="fire",
                    globals=board["globals"],
                    units=[],
                    terrain=[],
                    moves=[[1, [[62, 1], [50, 1]]]],
                    shots=[[1, 2], [1, 3]],
                    charges=[],
                    label=["fire", 0, 3, -1, -1],
                    prev=None,
                    economic=raid == 0,
                )
                move = dict(
                    fire,
                    kind="move",
                    step=2,
                    label=["move", 1, 0, 2, 4],
                    economic=False,
                    prev=fire["label"],
                    terrain=[[0, 2]],
                )
                for row in (start, fire, dict(kind="free_skip", step=1), move):
                    print(json.dumps(row), file=f)
        self.split.write_text(json.dumps(self.roles))

    def load(self):
        return self.stream.dataset(self.data, self.split, self.cache)

    def test_numeric_round_trip_family_weights_and_reuse(self):
        s = self.stream
        fit, test, info = self.load()
        self.assertFalse(info["reused"])
        self.assertEqual((len(fit), len(test)), (6, 2))
        source = s.base.partition(s.dense.samples(self.data, self.roles))
        for index, reference in zip((fit, test), source, strict=True):
            self.assertEqual(
                s.base.batches(index, 3, random.Random(29)),
                s.base.batches(reference, 3, random.Random(29)),
            )
            s.np.testing.assert_array_equal(s.base.weights(index), s.base.weights(reference))
            for i, (x, y, m) in enumerate(reference):
                cached, label, meta = index.read([i])[0]
                self.assertEqual(y, label)
                self.assertEqual(set(x), set(cached))
                self.assertEqual(meta, {k: m[k] for k in meta})
                for k, v in x.items():
                    self.assertEqual(v.dtype, cached[k].dtype)
                    s.np.testing.assert_array_equal(v, cached[k])
        with patch.object(s.dense, "samples", side_effect=AssertionError):
            self.assertTrue(self.load()[2]["reused"])

    def test_reject_cross_family_split_incomplete_and_stale_cache(self):
        self.split.write_text(json.dumps(self.roles | {"1": dict(family="a", split="test")}))
        with self.assertRaisesRegex(ValueError, "family"):
            self.load()
        self.assertFalse(self.cache.exists())
        self.split.write_text(json.dumps(self.roles))
        fit, _, _ = self.load()
        self.split.write_text(json.dumps(self.roles, indent=2))
        with self.assertRaisesRegex(ValueError, "Stale"):
            self.load()
        self.cache.write_bytes(self.cache.read_bytes()[:-1])
        with self.assertRaisesRegex(ValueError, "Corrupt"):
            self.load()
        with self.assertRaisesRegex(ValueError, "changed"):
            fit.read([0])

    def test_one_epoch_matches_standard_train_and_reload(self):
        s = self.stream
        parent = self.root / "parent.pt"
        model = s.human.spatial.SpatialAttack(hierarchical=True, volley_targets=True)
        s.torch.save(dict(schema=s.human.spatial.volley.SCHEMA, model=model.state_dict()), parent)
        fit, test, _ = self.load()
        out = self.root / "stream"
        eager = self.root / "eager"
        with redirect_stdout(io.StringIO()):
            ref = s.base.train(
                s.dense.samples(self.data, self.roles), parent, eager, "cpu", size=2, epochs=1
            )
            actual = s.train(fit, test, parent, out, "cpu", size=2)
            s.verify(out, test, "cpu")
        self.assertEqual(actual["runs"][0]["train_loss"], ref["runs"][0]["train_loss"])
        self.assertEqual(actual["runs"][0]["test"], ref["runs"][0]["test"])
        self.assertEqual(actual["change"], ref["change"])
        restored = s.human.load(out / "human-1.pt").state_dict()
        for k, v in s.human.load(eager / "human-1.pt").state_dict().items():
            s.torch.testing.assert_close(v, restored[k], rtol=0, atol=0)


if __name__ == "__main__":
    unittest.main()
