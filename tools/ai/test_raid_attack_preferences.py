"""Only independently replayed TRAIN corrections can become policy examples."""

import tempfile
import unittest

from tools.ai.raid_flow.attack_preferences import opening_preference
from tools.ai.raid_flow.store import Store, fingerprint


class OpeningTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.store = Store(folder.name)
        self.signature = fingerprint(self.store.record("inputs", {"revision": 1}))
        self.card = dict(split="train", family="test")

    def panel(self, name, stars, *, anchor=0, reply=11, overrides=0, same=False):
        team = ["actor", "value", name, "v", "plan"]
        x = [0.0] * 116
        y = ([0.0] if same else [1.0]) * 116
        ordinary = dict(mode="attack", card=self.card, seed=7, dense_attack=True)
        other = dict(mode="match", card=self.card, attack_contest="runner_up")
        root = dict(ply=0, chosen=anchor, legal=4, ids=[0, 1, 2], inputs=[x, y, x])
        menu = [
            dict(id=i, inputs=[x, y, x, x][i], terminal=False, reply_visits=reply) for i in range(4)
        ]
        control = dict(split="train", family="test", attack=fingerprint(team[:2]), roots=[root])
        trial = dict(opening=menu, decisions=1, overrides=overrides)
        for task, game, score in zip([ordinary, other], [control, trial], stars, strict=True):
            key = fingerprint([self.signature, task, team])
            game.update(stars=score, stop="terminal" if score is not None else "turn_limit")
            self.store.record(
                "jobs/" + key, dict(mode=task["mode"], result=self.store.put_json(game))
            )
        return team, self.store, self.store

    def compare(self, *panels):
        return opening_preference(self.card, 7, "runner_up", panels)

    def test_support_ties_and_reversals(self):
        a, b, c, d = [self.panel(str(i), z) for i, z in enumerate([(0, 2), (1, 1), (2, 3), (3, 2)])]
        result = self.compare(a, b, c)
        self.assertEqual(result["status"], "supported")
        self.assertEqual(result["ids"], [1, 0])
        self.assertEqual(result["inputs"], [[1.0] * 116, [0.0] * 116])
        for group, status in [((a, b), "unconfirmed"), ((a, c, d), "conflict")]:
            rejected = self.compare(*group)
            self.assertEqual(rejected["status"], status)
            self.assertNotIn("inputs", rejected)

    def test_stock_preference_needs_confirmation_and_keeps_raw_evidence(self):
        a, b, c, d = [self.panel(str(i), z) for i, z in enumerate([(3, 1), (2, 2), (1, 0), (0, 3)])]

        def keep(*panels):
            return opening_preference(self.card, 7, "runner_up", panels, keep_stock=True)

        supported = keep(a, b, c)
        self.assertEqual(supported["status"], "supported")
        self.assertIs(supported["keep_stock"], True)
        self.assertEqual(supported["ids"], [0, 1])
        self.assertEqual(supported["inputs"], [[0.0] * 116, [1.0] * 116])
        self.assertEqual([r["stars"] for r in supported["evidence"]], [[3, 1], [2, 2], [1, 0]])
        for group, status in [((a, b), "unconfirmed"), ((a, c, d), "conflict")]:
            rejected = keep(*group)
            self.assertEqual(rejected["status"], status)
            self.assertNotIn("inputs", rejected)
        with self.assertRaisesRegex(ValueError, "Discovery"):
            self.compare(a, b, c)
        with self.assertRaisesRegex(ValueError, "Discovery"):
            keep(d, b, c)
        with self.assertRaisesRegex(ValueError, "direction"):
            opening_preference(self.card, 7, "runner_up", [a, c], keep_stock=1)

    def test_changed_job_or_incomplete_game_is_rejected(self):
        a = self.panel("a", (0, 2))
        for b in (
            a,
            self.panel("b", (0, None)),
            self.panel("c", (0, 2), overrides=1),
            self.panel("d", (1, 2), anchor=2),
            self.panel("e", (1, 2), reply=0),
        ):
            with self.assertRaises(ValueError):
                self.compare(a, b)
        with self.assertRaisesRegex(ValueError, "Missing opening evidence"):
            opening_preference(self.card, 9, "runner_up", [a, a])
        with self.assertRaisesRegex(ValueError, "TRAIN"):
            opening_preference(dict(self.card, split="tune"), 7, "runner_up", [a, a])

    def test_identical_features_never_become_a_positive_pair(self):
        a, b = [self.panel(k, (0, 1), same=True) for k in ["a", "b"]]
        result = self.compare(a, b)
        self.assertEqual(result["status"], "indistinguishable")
        self.assertNotIn("inputs", result)
