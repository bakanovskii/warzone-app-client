"""Contract tests for compact attack observations, without invoking the arena."""

import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_horizon
from tools.ai.raid_flow import actor, learner, native, reanalysis
from tools.ai.raid_flow.store import FILES, encode, fingerprint
from tools.ai.test_raid_flow_native import LOADER, result


def menu(ply=0):
    return dict(
        ply=ply,
        state_digest="a" * 64,
        legal=128,
        ids=list(range(80)),
        chosen=127,
        inputs=[[0.125] * 116] * 80,
        visits=[1] * 32 + [0] * 48,
    )


class DenseSamplingTests(unittest.TestCase):
    def test_strata_include_all_control_roots_and_the_tail(self):
        for seed in range(100):
            ordinary = reanalysis.sample_plies(seed, False)
            dense = reanalysis.sample_plies(seed, False, dense=True)
            self.assertEqual(len(ordinary), 6)
            self.assertTrue(set(ordinary).issubset(dense))
            self.assertEqual(dense, sorted(set(dense)))
            self.assertEqual(len(dense), 48)
            self.assertEqual(sum(p <= 300 for p in dense), 32)
            self.assertTrue(all(1 <= p <= native.TURNS and p % 2 for p in dense))
            self.assertGreater(dense[-1], 900)
        with self.assertRaises(ValueError):
            reanalysis.sample_plies(7, True, dense=True)

    def test_compact_is_equivalent_to_sparsifying_the_same_indices(self):
        full = dict(
            menu(),
            actions=list(range(128)),
            inputs=[[i] * 116 for i in range(128)],
            visits=[0] * 126 + [30, 2],
        )
        expected = reanalysis.sparse(full, 32, "example")
        for key in ("inputs", "visits", "ids"):
            full[key] = expected[key]
        del full["actions"]
        self.assertEqual(reanalysis.compact(full, 32), expected)
        for visits in ([32], [0, 0], [1, 31], [32, 0]):
            n = len(visits)
            small = dict(
                menu(), legal=n, ids=list(range(n)), chosen=0, inputs=[[1] * 116] * n, visits=visits
            )
            root = reanalysis.compact(small, 32)
            if n == 1 or not sum(visits):
                self.assertIsNone(root)
            else:
                self.assertEqual(root["inclusion"], 1.0)

    def test_malformed_native_samples_are_rejected(self):
        good = menu()
        for change in (
            dict(ids=good["ids"][::-1]),
            dict(ids=[0] + good["ids"][:-1]),
            dict(ids=[False] + good["ids"][1:]),
            dict(ids=good["ids"][:-1] + [128]),
            dict(chosen=128),
            dict(state_digest="bad"),
            dict(visits=[2] + good["visits"][1:]),
            dict(visits=[-1] + good["visits"][1:]),
            dict(inputs=good["inputs"][:-1] + [[float("inf")] * 116]),
            dict(inputs=good["inputs"][:-1] + [[1] * 115]),
            {key: good[key][:-1] for key in ("ids", "inputs", "visits")},
        ):
            with self.subTest(field=next(iter(change))), self.assertRaises(ValueError):
                reanalysis.compact(good | change, 32)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)
        for name in FILES:
            (self.directory / name).write_text(name)
        self.card = dict(
            raid=91,
            family="alpha",
            split="train",
            mission=dict(opponent=dict(name="")),
            position=dict(pvp=dict(messages=[])),
        )
        self.session = Mock()

    def observe(self, **options):
        return native.run(
            dict(seed=19, card=self.card, **options),
            self.directory,
            LOADER,
            "/pack",
            "/models",
            session=self.session,
        )

    def test_full_horizon_preserves_frames_and_reaches_the_learner(self):
        seed = fingerprint([19, self.card["family"]])
        plies = reanalysis.sample_plies(seed, False, dense=True)
        frames = [
            dict(reply=i + 1, stock=0, played=0, legal=2, attack_prediction=[0.5, 0, 0.25, 0.25])
            for i in range(raid_horizon.MAX_REPLIES)
        ]
        raw = result(None, frames)
        raw["attack_trajectories"] = dict(archived_attack=[menu(p - 1) for p in plies])
        self.session.query.return_value = encode(raw)
        self.assertLess(len(self.session.query.return_value), actor.MAX_REPLY)
        game = self.observe(mode="joint", dense_attack=True)
        self.session.query.assert_called_once()
        req = json.loads(self.session.query.call_args.kwargs["payload"])
        self.assertEqual(req["attack_sample_seed"], int(seed[:16], 16))
        self.assertEqual(req["archived_budget"], 32)
        self.assertEqual(req["attack_trajectory_plies"], plies)
        self.assertNotIn("replay_targets_only", req)
        self.assertEqual(req["line_teacher"]["replies"], raid_horizon.teacher_replies(seed))
        self.assertEqual(game["frames"], raid_horizon.sample_frames(frames, seed))
        self.assertEqual(len(game["frames"]), 32)
        self.assertEqual(game["attack_teacher"], {})
        self.assertEqual([x["ply"] + 1 for x in game["roots"]], plies)
        self.assertEqual(game["roots"][-1]["criticality"], [1, 0.25])
        self.assertEqual(game["roots"][-1]["inclusion"], 0.5)
        self.assertNotIn(game["roots"][0]["chosen"], game["roots"][0]["ids"])
        restored = actor.parse(actor.wire(game))
        other = dict(game, family="beta", roots=game["roots"][:1])
        data, targets = learner.validate_games([(restored, None), (other, None)], "attack")
        weights, _ = reanalysis.focus_weights(data, targets, "attack")
        self.assertEqual(len(targets), 49)
        self.assertAlmostEqual(sum(weights[:-1]), 0.5)
        self.assertAlmostEqual(weights[-1], 0.5)

    def test_unpaired_final_command_and_legacy_payload(self):
        raw = result()
        raw["opponents"]["archived_attack"]["base"]["plies"] = 1
        raw["attack_trajectories"] = dict(archived_attack=[])
        self.session.query.return_value = encode(raw)
        with self.assertRaisesRegex(ValueError, "Incomplete dense"):
            self.observe(mode="attack", dense_attack=True)
        raw["attack_trajectories"]["archived_attack"] = [menu()]
        self.session.query.return_value = encode(raw)
        game = self.observe(mode="attack", dense_attack=True)
        self.assertEqual(game["roots"][0]["criticality"], [0, 0])
        self.assertFalse(game["frames"])
        raw["attack_trajectories"]["archived_attack"] = [
            dict(
                ply=0,
                state_digest="a" * 64,
                actions=[1, 2],
                chosen=1,
                inputs=[[1] * 116] * 2,
                visits=[0, 32],
            )
        ]
        self.session.query.return_value = encode(raw)
        self.observe(mode="attack")
        req = json.loads(self.session.query.call_args.kwargs["payload"])
        self.assertNotIn("attack_sample_seed", req)
        self.assertEqual(len(req["attack_trajectory_plies"]), 6)

    def test_dense_only_on_shallow_training_attacks(self):
        for options in (
            dict(mode="attack", deep=True, dense_attack=True),
            dict(mode="attack", dense_teacher=True),
            dict(mode="attack", dense_attack=True, dense_teacher=1),
            dict(mode="joint", dense_attack=True, dense_teacher=True),
            dict(mode="joint", dense_attack=1),
            dict(mode="match", dense_attack=True),
            dict(mode="defence", dense_attack=True),
        ):
            with self.assertRaisesRegex(ValueError, "metadata"):
                self.observe(**options)
        self.session.query.assert_not_called()

    def test_dense_teacher_replays_complete_menus_including_late_positions(self):
        seed = fingerprint([19, self.card["family"]])
        plies = reanalysis.sample_plies(seed, False, dense=True)
        frames = [
            dict(reply=i + 1, stock=0, played=0, attack="hold", after=str(i), legal=2)
            for i in range(raid_horizon.MAX_REPLIES)
        ]
        raw = result(None, frames)
        raw["attack_trajectories"] = dict(archived_attack=[menu(p - 1) for p in plies])
        self.session.query.return_value = encode(raw)
        control = self.observe(mode="attack", dense_attack=True)

        def replay(cmd, **kwargs):
            req = json.loads(kwargs["payload"])
            if not req.get("replay_targets_only"):
                return encode(raw)
            self.assertNotIn("attack_sample_seed", req)
            self.assertEqual(req["archived_budget"], 256)
            self.assertEqual(len(req["attack_trajectory_plies"]), 6)
            n = len(req["line_attack_prefix"])
            self.assertGreater(n, 64)
            self.assertEqual(req["line_attack_prefix"], ["hold"] * n)
            # The best action has no visits and no features in the compact sample.
            rows = [
                dict(
                    ply=p - 1,
                    state_digest="a" * 64,
                    chosen=127,
                    actions=list(range(127)) + ["hold"],
                    inputs=[[0.125] * 116] * 128,
                    visits=[0] * 126 + [256, 0],
                )
                for p in req["attack_trajectory_plies"]
            ]
            return encode(
                dict(result(0, frames[:n]), attack_trajectories=dict(archived_attack=rows))
            )

        self.session.query.side_effect = replay
        game = self.observe(mode="attack", dense_attack=True, dense_teacher=True)
        self.assertEqual(
            dict(control, roots=game["roots"], attack_teacher=game["attack_teacher"]), game
        )
        audit = game["attack_teacher"]
        self.assertEqual(audit["verified"], 6)
        self.assertEqual(audit["available"], 48)
        self.assertTrue(all(d["outside"] and d["changed"] for d in audit["decisions"]))
        self.assertEqual(sum(d["selection"] == "random" for d in audit["decisions"]), 3)
        self.assertEqual(len(learner.targets([game], "attack")), 6)
        for root in game["roots"]:
            self.assertEqual(root["teacher_budget"], 256)
            self.assertEqual(root["visits"][root["ids"].index(126)], 256)
            self.assertEqual(root["chosen"], 127)

    def test_dense_replay_fails_closed_on_changed_prefix_features_and_visits(self):
        frame = dict(reply=1, stock=0, played=0, attack="hold", after="a")
        raw = dict(result(2, [frame]), attack_trajectories=dict(archived_attack=[menu()]))
        target = dict(
            ply=0,
            state_digest="a" * 64,
            chosen=127,
            actions=list(range(127)) + ["hold"],
            inputs=[[0.125] * 116] * 128,
            visits=[0] * 127 + [256],
        )
        for change in (
            dict(chosen=0),
            dict(state_digest="b" * 64),
            dict(actions=list(range(128))),
            dict(inputs=[[0.25] * 116] * 128),
            dict(visits=[0] * 127 + [32]),
        ):
            altered = dict(raw, attack_trajectories=dict(archived_attack=[dict(target, **change)]))
            with self.subTest(field=next(iter(change))), self.assertRaises(ValueError):
                reanalysis.dense_teacher(Mock(return_value=altered), {}, raw, 1)
        with self.assertRaisesRegex(ValueError, "diverged"):
            altered = dict(raw, defence_line=[dict(frame, after="b")])
            reanalysis.dense_teacher(Mock(return_value=altered), {}, raw, 1)

    def test_teacher_cannot_label_a_last_attack_without_a_reply(self):
        query = Mock()
        raw = dict(result(), attack_trajectories=dict(archived_attack=[menu()]))
        rows, audit = reanalysis.dense_teacher(query, {}, raw, 1)
        self.assertEqual(rows, {})
        self.assertEqual(audit["verified"], 0)
        query.assert_not_called()


if __name__ == "__main__":
    unittest.main()
