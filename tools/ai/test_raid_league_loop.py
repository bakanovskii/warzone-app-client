"""Finite two-generation exercise with stubbed GPU and native simulation boundaries."""

import os
import tempfile
import unittest
from itertools import product
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import run_raid_league as loop
    from .test_raid_league import outcome
else:
    import run_raid_league as loop
    from test_raid_league import outcome


class Simulation:
    def __init__(self):
        self.parents = []
        self.lineups = []

    def trajectories(self, folder, attack, defence):
        self.parents.append((attack.read_text(), (defence / "value.json").read_text()))
        yield dict(family="train1", split="train")

    def responses(self, folder, attack):
        if attack.read_text() != folder.name:
            raise AssertionError("Defence did not receive this generation's new attacker")
        yield dict(
            family="train1",
            split="train",
            style="archived_attack",
            x=[],
            history=[],
            y=[],
            terminal=[],
            targets=[],
        )

    def matches(self, folder, panel, attacks, defences):
        self.lineups.append((set(attacks), set(defences)))
        for f, a, d in product(panel, ["old", *attacks], ["mini", *defences]):
            yield dict(family=f, attack=a, defence=d, outcome=outcome(1))


def mock_attack(args, check):
    folder = args[args.index("--out") + 1]
    folder.mkdir()
    (folder / "attack.json").write_text(folder.parent.name)
    (folder / "fit.json").write_text("{}")


def mock_defence(data, folder, device, seed, mode="board"):
    folder.mkdir()
    (folder / "value.json").write_text(folder.parent.name)
    (folder / "fit.json").write_text("{}")


class TestLoop(unittest.TestCase):
    def setUp(self):
        old = os.umask(0o077)
        self.addCleanup(os.umask, old)
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        home = Path(self.tmp.name)
        for p in ["attack.json", "fit.json", "value.json"]:
            (home / p).write_text("initial")
        self.adapter = Simulation()
        self.root = home / "league"
        self.cfg = dict(
            adapter=self.adapter,
            splits={"train1": "train", "tuning": "valid"},
            panels=[["one"], ["two"]],
            reserved=["reserved"],
            attack=home / "attack.json",
            defence=home,
            replay=home / "data.gz",
            inputs=[],
            device="cpu",
            draws=10,
        )
        loop.save(home / "data.gz", [dict(family="tuning", split="valid")], self.cfg["splits"])

    def invoke(self):
        with (
            patch.object(loop.subprocess, "run", mock_attack),
            patch.object(loop, "fit_defence", mock_defence),
        ):
            return loop.run_league(self.root, **self.cfg)

    def test_sparring_can_continue_without_promotion_and_resume(self):
        self.cfg["continue_rejected"] = True
        reports = self.invoke()
        self.assertEqual(self.adapter.parents, [("initial", "initial"), ("g1", "g1")])
        self.assertFalse(any(row[side]["recommend"] for row in reports for side in row))
        self.assertEqual(self.adapter.lineups[1], ({"parent", "new"},) * 2)
        self.assertEqual(loop.load(self.root / "champions.json")["attack"]["generation"], 0)
        replay = list(loop.rows(self.root / "g2/replay.jsonl.gz"))
        self.assertEqual(len(replay), 3)
        self.assertNotEqual(replay[-1]["style"], replay[-2]["style"])
        self.assertEqual(self.invoke(), reports)
        self.assertEqual(len(self.adapter.parents), 2)
        self.assertEqual(self.cfg["attack"].read_text(), "initial")
        (self.root / "g1/board/value.json").write_text("changed")
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()

    def test_separate_lab_champions_and_resume(self):
        self.cfg["panels"] = [[f"{i}-{j}" for j in range(20)] for i in range(3)]
        other = self.root.parent / "other.json"
        other.write_text("distinct weights")
        self.cfg["reference_attacks"] = {"other": other}

        def play(folder, panel, attacks, defences):
            for game in Simulation.matches(self.adapter, folder, panel, attacks, defences):
                stars = 1 + (folder.name == "g1" and game["attack"] == "new")
                stars -= folder.name == "g2" and game["defence"] == "new"
                yield dict(game, outcome=outcome(stars))

        with patch.object(self.adapter, "matches", play):
            reports = self.invoke()
        self.assertEqual(
            self.adapter.parents, [("initial", "initial"), ("g1", "initial"), ("g1", "g2")]
        )
        self.assertEqual(
            self.adapter.lineups[1], ({"new", "parent", "anchor", "other"}, {"new", "parent"})
        )
        pair = loop.load(self.root / "champions.json")
        self.assertEqual(pair["attack"]["generation"], 1)
        self.assertEqual(pair["defence"]["generation"], 2)
        self.assertEqual(self.invoke(), reports)
        self.assertEqual(loop.load(self.root / "champions.json"), pair)
        self.cfg["continue_rejected"] = True
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()
        self.cfg["continue_rejected"] = False
        other.write_text("replaced")
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()

    def test_repeat_archived_policy_does_not_duplicate_training(self):
        replay = self.root.parent / "combined.gz"
        attack = self.cfg["attack"]
        response = dict(
            family="train1",
            split="train",
            style="archived_attack",
            x=[],
            y=[],
            history=[],
            terminal=[],
            targets=[],
        )
        loop.save(replay, loop.combine(self.cfg["replay"], [response], attack), self.cfg["splits"])
        self.assertEqual(len(list(loop.combine(replay, [response], attack))), 2)
        with self.assertRaisesRegex(ValueError, "Conflicting"):
            list(loop.combine(replay, [dict(response, y=[1])], attack))

    def test_checkpoint_resume_after_incomplete_tournament(self):
        with patch.object(self.adapter, "matches", return_value=[]):
            with self.assertRaisesRegex(ValueError, "Tournament"):
                self.invoke()
        self.assertFalse((self.root / "g1/complete.json").exists())
        self.invoke()
        self.assertEqual(len(self.adapter.parents), 2)

    def test_pair_mode_collects_only_the_current_continuation(self):
        self.cfg.update(defence_mode="pair", reply_window=(2, 24), max_changes=3, replay=None)
        with self.assertRaisesRegex(ValueError, "pair_responses"):
            self.invoke()
        self.seed_pair()
        self.adapter.pair_responses = lambda folder, attack, defence: [
            dict(
                family="train1",
                split="train",
                continuation=folder.name,
                match_parent=loop.pair_parent_digest(defence),
            )
        ]
        with patch.object(
            loop, "fit_pair", lambda data, folder, *args: mock_defence(data, folder, None, None)
        ):
            result = self.invoke()
            self.assertEqual(self.invoke(), result)
        for name in ("g1", "g2"):
            (row,) = loop.rows(self.root / name / "replay.jsonl.gz")
            self.assertEqual(row["continuation"], name)
        self.assertEqual(len(self.adapter.parents), 2)

    def seed_pair(self, **changes):
        seed = self.root.parent
        config = dict(
            first=2, last=24, max_changes=3, min_gap=1, margin=0.1, win_bonus=6, extra_actions=12
        )
        config.update(changes)
        loop.write_json(seed / "fit.json", dict(history_window=config))
        loop.write_json(seed / "value.json", dict(format="warzone-history-value-v1"))

    def test_pair_release_schedule_is_inherited(self):
        seed = self.root.parent
        for times in ([2, 6, 13], [6, 2, 13], [2, 6], [1, 6, 13], [2, 6, 25]):
            self.seed_pair(unlock_replies=times)
            if times == [2, 6, 13]:
                self.assertEqual(loop.pair_window(seed, self.root, 3, 1)["unlock_replies"], times)
            else:
                with self.assertRaisesRegex(ValueError, "unlock"):
                    loop.pair_window(seed, self.root, 3, 1)

    def test_pair_preserves_diverse_targets(self):
        self.seed_pair(diverse_targets=True)
        self.assertTrue(loop.pair_window(self.root.parent, self.root, 3, 1)["diverse_targets"])
        self.seed_pair(diverse_targets=1)
        with self.assertRaisesRegex(ValueError, "diverse_targets"):
            loop.pair_window(self.root.parent, self.root, 3, 1)

    def test_strict_geometry_rejects_renames_and_near_duplicates(self):
        first = {
            (1000, 0, 0, 2, 2),
            (4, 5, 8, 1, 1),
            (3, 9, 7, 1, 1),
            (2, 2, 1, 1, 1),
            (1, 4, 3, 1, 1),
        }
        for bad in (first, next(loop.population.views(first)), first - {(1, 4, 3, 1, 1)}):
            with self.assertRaisesRegex(ValueError, "geometr"):
                loop.check_layouts({"a": first, "b": bad}, {"a", "b"})

    def test_strict_examples_require_both_opponents_and_official_results(self):
        layouts = {"f": "a" * 64}
        attacks = {"old": "b" * 64, "new": "c" * 64}
        rows = [
            dict(
                family="f",
                split="train",
                layout_digest=layouts["f"],
                attack=name,
                attack_sha256=v,
                stops=["terminal", "turn_limit"],
                y=[1, None],
            )
            for name, v in attacks.items()
        ]

        def verify(items):
            return list(
                loop.checked_examples(
                    items, layouts, attacks=attacks, required_attacks=attacks, menu=True
                )
            )

        self.assertEqual(verify(rows), rows)
        for bad in (
            dict(attack_sha256="b" * 64),
            dict(stops=["terminal", "terminal"]),
            dict(layout_digest="f" * 64),
            dict(settled_at_stop="turn_limit"),
        ):
            with self.assertRaises(ValueError):
                verify([rows[0], dict(rows[1], **bad)])
        with self.assertRaisesRegex(ValueError, "opponent"):
            verify(rows[:1])

    def test_strict_league_locks_digests_before_the_first_battle(self):
        old = self.root.parent / "old.json"
        mini = self.root.parent / "mini.json"
        old.write_text("original")
        mini.write_text("stock")
        labels = ["train1", "tuning", "one", "reserved"]
        layouts = {name: {(1000, 0, 0, 1, 1), (123, i, 2, 1, 1)} for i, name in enumerate(labels)}
        keys = loop.check_layouts(layouts, set(labels))
        self.cfg.update(
            strict_protocol=True,
            old_attack=old,
            mini_manifest=mini,
            layouts=layouts,
            panels=[["one"]],
        )
        initial = dict(
            family="tuning",
            split="valid",
            attack="old",
            attack_sha256=loop.digest(old),
            layout_digest=keys["tuning"],
            stops=["terminal"],
            y=[2],
        )
        loop.save(self.cfg["replay"], [initial], self.cfg["splits"])

        def collect(folder, attack, defence):
            yield dict(
                family="train1",
                split="train",
                layout_digest=keys["train1"],
                attack="parent",
                attack_sha256=loop.digest(attack),
                defender="parent",
                defence_sha256=loop.pair_parent_digest(defence),
            )

        def respond(folder, attack):
            for r in Simulation().responses(folder, attack):
                yield dict(
                    r,
                    attack="new",
                    attack_sha256=loop.digest(attack),
                    layout_digest=keys["train1"],
                    stops=["terminal"],
                    y=[0],
                )

        def matches(folder, panel, attacks, defences):
            roster = loop.load(folder / "roster.json")
            for r in Simulation().matches(folder, panel, attacks, defences):
                yield dict(
                    r,
                    attack_sha256=roster["attacks"][r["attack"]],
                    defence_sha256=roster["defences"][r["defence"]],
                    layout_digest=keys[r["family"]],
                    start_digest=loop.start_digest({"family": r["family"]}, {}),
                )

        self.adapter.trajectories = collect
        self.adapter.responses = respond
        self.adapter.matches = matches
        self.assertEqual(self.invoke(), self.invoke())
        self.assertEqual(loop.load(self.root / "protocol.json")["primary_metric"], "win")
        self.assertTrue(loop.load(self.root / "g1/score.json")["strict_protocol"])
        (self.root / "g1/roster.json").write_text("{}")
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()

    def test_pair_refuses_unbound_stale_or_impossible_menus(self):
        seed = self.root.parent
        self.seed_pair()
        stale = loop.pair_parent_digest(seed)
        self.seed_pair(unlock_replies=[2, 6, 13])
        current = loop.pair_parent_digest(seed)
        self.assertNotEqual(stale, current)
        data = seed / "menus.gz"
        row = dict(
            family="train1",
            split="train",
            continuation="pilot",
            reply=2,
            budget_before=3,
            match_parent=current,
        )
        for changes, reason in [
            (dict(match_parent=None), "match_parent"),
            (dict(match_parent=stale), "match_parent"),
            (dict(reply=3, budget_before=2), "permitted"),
            (dict(reply=25), "outside"),
            (dict(reply=1), "outside"),
            (dict(budget_before=True), "budget"),
            (dict(continuation=None), "continuation"),
        ]:
            loop.save(data, [dict(row, **changes)], self.cfg["splits"])
            with self.assertRaisesRegex(ValueError, reason):
                loop.fit_pair(data, self.root, seed, "cpu", 10, 3, 1)
        loop.save(data, [row, dict(row, continuation="different")], self.cfg["splits"])
        with self.assertRaisesRegex(ValueError, "exactly one"):
            loop.fit_pair(data, self.root, seed, "cpu", 10, 3, 1)
        loop.write_json(seed / "fit.json", dict(history_window=dict(first=2, last=24)))
        with self.assertRaisesRegex(ValueError, "parent's window"):
            loop.pair_window(seed, self.root, 3, 1)
        self.seed_pair(checkpoint=str(seed / "attack.json"))
        with self.assertRaisesRegex(ValueError, "checkpoint"):
            loop.pair_window(seed, self.root, 3, 1)

    def test_pair_custom_window_objective_and_resume(self):
        self.seed_pair(first=1, last=320, unlock_replies=[1, 25, 320])
        self.cfg.update(
            defence_mode="pair",
            reply_window=(1, 320),
            max_changes=3,
            replay=None,
            pair_objective="utility",
            pair_phase_starts=(25, 49),
        )
        self.adapter.pair_responses = lambda folder, attack, defence: [
            dict(
                family="train1",
                split="train",
                continuation="pinned",
                reply=320,
                budget_before=1,
                match_parent=loop.pair_parent_digest(defence),
            )
        ]

        def train(args, check):
            if "--objective" not in args:
                return mock_attack(args, check)
            self.assertEqual(args[args.index("--objective") + 1], "utility")
            self.assertEqual(args[args.index("--phase-starts") + 1 :], ["25", "49"])
            fit = args[args.index("--output") + 1]
            fit.mkdir()
            loop.write_json(fit / "report.json", dict(objective="utility", phase_starts=[25, 49]))
            loop.write_json(fit / "candidate.json", dict(format="warzone-history-value-v4"))

        with patch.object(loop.subprocess, "run", train):
            loop.run_league(self.root, **self.cfg)
        report = loop.load(self.root / "g2/window/fit.json")
        config = report["history_window"]
        self.assertEqual((config["first"], config["last"]), (1, 320))
        self.assertEqual(config["unlock_replies"], [1, 25, 320])
        self.assertEqual(report["objective"], "utility")
        for starts in ((1, 25), (49, 25), (2, 2), (25, 321)):
            self.cfg["pair_phase_starts"] = starts
            with self.assertRaisesRegex(ValueError, "pair_phase_starts"):
                self.invoke()
        self.cfg["pair_phase_starts"] = (25, 49)
        self.assertEqual(report["match_parent"], loop.pair_parent_digest(self.root.parent))
        self.cfg["pair_objective"] = "policy"
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()
        self.cfg["pair_objective"] = "incorrect"
        with self.assertRaisesRegex(ValueError, "pair_objective"):
            self.invoke()

    def test_schedule_and_input_drift(self):
        for panels in (
            [["train1"]],
            [["tuning"]],
            [["reserved"]],
            [["x"], ["x"]],
            [["x", "x"]],
            [],
        ):
            with self.assertRaises(ValueError):
                loop.schedule(self.cfg["splits"], panels, self.cfg["reserved"])
        self.invoke()
        self.cfg["seed"] = 5
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()

    def test_reject_data_outside_splits(self):
        for f in ("tuning", "one", "reserved"):
            with patch.object(
                self.adapter, "trajectories", return_value=[dict(family=f, split="train")]
            ):
                with self.assertRaisesRegex(ValueError, "family"):
                    self.invoke()

    def test_reject_no_new_defence_examples(self):
        with patch.object(self.adapter, "responses", return_value=[]):
            with self.assertRaisesRegex(ValueError, "responses"):
                self.invoke()

    def test_window_preserves_reply_numbers_and_uses_window_parent(self):
        def simulate(folder, attack):
            for r in Simulation().responses(folder, attack):
                yield dict(r, reply=3)
                yield dict(r, reply=15)

        def calibrate(data, folder, device, seed, bounds, mode):
            self.assertEqual(bounds, [2, 24])
            self.assertEqual(folder.name, "window")
            mock_defence(data, folder, device, seed)
            loop.write_json(folder / "fit.json", dict(history_window=dict(first=2, last=24)))

        self.cfg["reply_window"] = (2, 24)
        with (
            patch.object(self.adapter, "responses", simulate),
            patch.object(loop, "fit_window", calibrate),
        ):
            self.invoke()
            self.invoke()
        self.assertEqual(self.adapter.parents, [("initial", "initial")] * 2)
        replay = list(loop.rows(self.root / "g2/replay.jsonl.gz"))
        self.assertEqual([x["reply"] for x in replay], [4, 3, 15, 3, 15])
        self.assertEqual(replay[1]["style"], replay[2]["style"])
        self.assertNotEqual(replay[1]["style"], replay[3]["style"])
        self.cfg["reply_window"] = (3, 24)
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()

    def test_window_rejects_bad_bounds_and_missing_or_outside_pivots(self):
        for bad in ((0, 1), (3, 2), (1, 321), (True, 2), 1, "12", (1,)):
            self.cfg["reply_window"] = bad
            with self.assertRaisesRegex(ValueError, "inclusive"):
                self.invoke()
        self.cfg["reply_window"] = (2, 24)
        with self.assertRaisesRegex(ValueError, "out-of-window"):
            self.invoke()
        for bad in (1, 25, None, "3", True):
            source = [
                dict(
                    style="archived_attack",
                    split="train",
                    reply=bad,
                    family="train1",
                    x=[],
                    history=[],
                    y=[],
                    terminal=[],
                    targets=[],
                )
            ]
            with self.assertRaisesRegex(ValueError, "out-of-window"):
                list(loop.combine(self.cfg["replay"], source, self.cfg["attack"], (2, 24)))

    def test_exported_window_includes_runtime_bounds(self):
        def training(args, check):
            folder = args[args.index("--out") + 1]
            folder.mkdir()
            loop.write_json(folder / "fit.json", dict(margin=0.25))
            loop.write_json(folder / "value.json", {})

        with patch.object(loop.subprocess, "run", training):
            loop.fit_window(self.cfg["replay"], self.root, "cpu", 123, [2, 24])
        self.assertEqual(
            loop.load(self.root / "fit.json")["history_window"],
            dict(first=2, last=24, margin=0.25, checkpoint=str(self.root / "value.json")),
        )

    def test_rescue_keeps_parent_identity_and_only_replays_earlier_rounds(self):
        def collect(folder, attack, defence):
            yield dict(
                family="train1",
                split="train",
                defender="parent",
                opponents={"style": {"parent": {}, "mini": {}}},
            )

        self.cfg["rescue_attack"] = True
        self.cfg["continue_rejected"] = True
        with (
            patch.object(self.adapter, "trajectories", collect),
            patch.object(loop.subprocess, "run", side_effect=mock_attack) as runner,
            patch.object(loop, "fit_defence", mock_defence),
        ):
            loop.run_league(self.root, **self.cfg)
        first, second = [c.args[0] for c in runner.call_args_list]
        self.assertIn("--unique-family", first)
        self.assertNotIn("--replay", first)
        self.assertEqual(second[second.index("--replay") + 1], first[-1])
        a, b = [next(loop.rows(c[-1])) for c in [first, second]]
        self.assertNotEqual(a["defender"], b["defender"])
        for r in (a, b):
            self.assertEqual(set(r["opponents"]["style"]), {"mini", r["defender"]})
        self.cfg["rescue_attack"] = False
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()

    def test_budgeted_window_settings_are_pinned_and_exported(self):
        def simulate(folder, attack):
            for r in Simulation().responses(folder, attack):
                yield dict(r, reply=4)

        def calibrate(data, folder, device, seed, bounds, mode):
            mock_defence(data, folder, device, seed)
            loop.write_json(folder / "fit.json", dict(history_window=dict(first=2, last=24)))

        self.cfg.update(reply_window=(2, 24), min_gap=3, max_changes=2)
        with self.assertRaisesRegex(ValueError, "window_matches"):
            self.invoke()
        self.cfg["window_margin"] = 0.25
        with (
            patch.object(self.adapter, "responses", simulate),
            patch.object(loop, "fit_window", calibrate),
        ):
            self.invoke()
            self.invoke()
        self.assertEqual(
            loop.load(self.root / "g2/window/fit.json")["history_window"],
            dict(first=2, last=24, min_gap=3, max_changes=2, margin=0.25),
        )
        self.cfg["max_changes"] = 3
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()

    def test_native_validation_replaces_prefix_calibration_only_on_valid_families(self):
        def simulate(folder, attack):
            for row in Simulation().responses(folder, attack):
                yield dict(row, reply=4)

        def train(data, folder, device, seed, bounds, mode):
            self.assertEqual(mode, "memory")
            mock_defence(data, folder, device, seed)
            loop.write_json(
                folder / "fit.json",
                dict(history_window=dict(first=2, last=24), margin=0.1, selected=dict(margin=0.1)),
            )

        def play(folder, valid, attacks, windows):
            self.assertEqual(valid, ["tuning"])
            self.assertEqual(set(attacks), {"parent"})
            yield dict(family="tuning", attack="parent", defence="mini", outcome=outcome(2))
            for label, config in windows.items():
                self.assertEqual((config["max_changes"], config["min_gap"]), (3, 4))
                yield dict(
                    family="tuning",
                    attack="parent",
                    defence=label,
                    history_window=config,
                    outcome=outcome(0 if config["margin"] == 0.4 else 3),
                )

        self.cfg.update(reply_window=(2, 24), min_gap=4, max_changes=3, defence_mode="memory")
        self.adapter.window_matches = lambda *args: []
        with (
            patch.object(self.adapter, "responses", simulate),
            patch.object(loop, "fit_window", side_effect=train) as trainer,
        ):
            with self.assertRaisesRegex(ValueError, "Incomplete window"):
                self.invoke()
            self.adapter.window_matches = play
            self.invoke()
            self.invoke()
            self.assertEqual(trainer.call_count, 2)
        report = loop.load(self.root / "g1/window/fit.json")
        self.assertEqual(report["history_window"]["margin"], 0.4)
        self.assertEqual(report["first_change"]["margin"], 0.1)
        self.assertEqual(report["calibration"], "full_validation_games")
        (self.root / "g1/validation-games.json").write_text("[]")
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()

    def test_reference_aliases_and_deleted_checkpoints(self):
        for key in ("new", "parent", "same_weights", "anchor"):
            self.cfg["reference_attacks"] = {key: self.cfg["attack"]}
            with self.assertRaises(ValueError):
                self.invoke()
        self.cfg["reference_attacks"] = {}
        self.invoke()
        (self.root / "g1/parents.json").unlink()
        with self.assertRaisesRegex(ValueError, "Missing generation"):
            self.invoke()

    def test_discount_is_forwarded_and_frozen_across_generations(self):
        self.cfg["discount_zero_star"] = True
        with (
            patch.object(loop.subprocess, "run", side_effect=mock_attack) as runner,
            patch.object(loop, "fit_defence", mock_defence),
        ):
            loop.run_league(self.root, **self.cfg)
        self.assertEqual(len(runner.call_args_list), 2)
        for call in runner.call_args_list:
            self.assertIn("--discount-zero-star", call.args[0])
        self.cfg["rescue_attack"] = True
        with self.assertRaisesRegex(ValueError, "discount"):
            self.invoke()
        self.cfg.update(rescue_attack=False, discount_zero_star=False)
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()

    def test_attack_labels_forwarded_and_pinned(self):
        self.cfg["attack_labels"] = "branches"
        with (
            patch.object(loop.subprocess, "run", side_effect=mock_attack) as runner,
            patch.object(loop, "fit_defence", mock_defence),
        ):
            loop.run_league(self.root, **self.cfg)
        for call in runner.call_args_list:
            cmd = call.args[0]
            self.assertEqual(cmd[cmd.index("--attack-labels") + 1], "branches")
        self.cfg["attack_labels"] = "controlled"
        with self.assertRaisesRegex(ValueError, "changed"):
            self.invoke()
        self.cfg["rescue_attack"] = True
        with self.assertRaisesRegex(ValueError, "incompatible"):
            self.invoke()

    def test_validate_repetition_controls(self):
        for changes, gap, window in [
            (0, 1, [2, 24]),
            (9, 1, [2, 24]),
            (True, 1, [2, 24]),
            (1, 321, [2, 24]),
            (2, 0, [2, 24]),
            (2, 1, None),
        ]:
            self.cfg.update(reply_window=window, max_changes=changes, min_gap=gap)
            with self.assertRaisesRegex(ValueError, "budget"):
                self.invoke()
