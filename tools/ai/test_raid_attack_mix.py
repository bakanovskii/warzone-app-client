"""Tests for family splits, auxiliary targets and rollback in the attack fit."""

import copy
import hashlib
import json
import math
import unittest

import torch
import train_raid_attack_mix as mix
from train_raid_league_attack import FORMAT, WIDTH


def record(family="a", split="train", scores=(0, 3), defender="g2"):
    inputs = [[float(i)] * WIDTH for i in range(3)]
    groups = {}
    opponents = {}
    for i, stars in enumerate(scores):
        key = str(i)
        groups[key] = [
            dict(
                actions=["finish", "continue"],
                inputs=inputs[:2],
                visits=[0, 6],
                chosen=i,
                ply=0,
                state_digest=hashlib.sha256(family.encode()).hexdigest(),
                continuation_digest="a" * 64,
            )
        ]
        outcome = (
            dict(termination="terminal", payout=dict(stars=stars, honor=2))
            if stars is not None
            else dict(termination="turn_limit", payout=None)
        )
        opponents[key] = {defender: outcome}
    return dict(
        family=family,
        split=split,
        defender=defender,
        opponents=opponents,
        attack_trajectories=groups,
        search_targets=[
            dict(
                ply=0,
                visits=[0, 6, 2],
                inputs=inputs,
                actions=["finish", "continue", "other"],
                budget=8,
                legal=3,
                state_digest=groups["0"][0]["state_digest"],
            )
        ],
    )


def v9_record(family, split, score=0, finish=False):
    row = record(family, split, scores=(1, 3) if score else (0, 3))
    root = row["search_targets"][0]
    for i, x in enumerate(root["inputs"]):
        x[mix.STARS_INPUT] = score / 3
        x[mix.FINISH_INPUT] = float(i == 0 and finish)
    if not finish:
        for step in (root, *(seq[0] for seq in row["attack_trajectories"].values())):
            step["actions"][0] = "move"
    return row


class AttackMixTests(unittest.TestCase):
    def setUp(self):
        self.parent = dict(
            format=FORMAT,
            training_battles=75,
            hidden=[dict(weights=[0.01] * WIDTH, bias=0.1, output=0.2)],
        )
        self.rows = [record(), record("b", "valid")]

    def test_paid_contrasts_and_search_have_separate_family_mass(self):
        rows = self.rows + [
            record(defender="mini"),
            record("c", scores=(1, 3)),
            record("d", scores=(None, 3)),
        ]
        train, _, counts = mix.examples(rows)
        self.assertEqual(counts["train"]["wins"], 2)
        self.assertEqual(counts["train"]["stars"], 1)
        self.assertEqual(counts["train"]["incomplete_pairs"], 1)
        self.assertEqual(train["search"][0][1].tolist(), [0.0, 0.75, 0.25])
        self.assertEqual(train["search"][0][2], 1 / 6)
        self.assertEqual(train["search"][-1][2], 1 / 3)
        for group in train.values():
            self.assertAlmostEqual(sum(w for _, _, w, _ in group), 1.0)

    def test_corrected_denominator_and_forced_command(self):
        row = record()
        root = row["search_targets"][0]
        root["legal"] = 33
        root["actions"].extend(["a", "b", "c"])
        root["inputs"].extend([[0.0] * WIDTH] * 3)
        root["visits"].extend([0] * 3)
        train, _, _ = mix.examples([row])
        [(x, target, weight, offsets)] = train["search"]
        self.assertEqual(weight, 1)
        self.assertEqual(target.tolist(), [0.0, 0.75, 0.25, 0.0, 0.0, 0.0])
        self.assertEqual(offsets[:3].tolist(), [0.0, 0.0, 0.0])
        self.assertTrue(torch.allclose(offsets[3:], torch.full((3,), math.log(10))))
        # With constant logits the partition function should equal the full
        # legal count, not the six retained commands. Paid pairs stay binary.
        model = torch.nn.Linear(WIDTH, 1, bias=False)
        model.weight.detach().zero_()
        report = mix._evaluate(model, mix._batches(train, "cpu"), 0)
        self.assertAlmostEqual(report["search"], math.log(33), places=5)
        self.assertAlmostEqual(report["wins"], math.log(2), places=5)
        self.assertEqual(report["win_accuracy"], 0.5)

    def test_preserve_old_paid_labels_but_drop_biased_search(self):
        row = record()
        root = row["search_targets"][0]
        row["search_targets"] = [{k: root[k] for k in ("ply", "inputs", "visits")}]
        train, _, counts = mix.examples([row])
        self.assertEqual(len(train["wins"]), 1)
        self.assertFalse(train["search"])
        self.assertEqual(counts["train"]["legacy_search_skipped"], 1)

    def test_budget_identity_and_command_alignment(self):
        for change in (
            dict(budget=7),
            dict(legal=4),
            dict(state_digest="f" * 64),
            dict(actions=["fake", "continue", "other"]),
            dict(visits=[0, 5, 3]),
            dict(inputs=[[42.0] * WIDTH] * 3),
        ):
            row = record()
            row["search_targets"][0].update(change)
            with self.assertRaises(ValueError):
                mix.examples([row])

    def test_branch_label_follows_command_not_record_order(self):
        row = record()
        row["attack_trajectories"] = dict(reversed(list(row["attack_trajectories"].items())))
        train, _, _ = mix.examples([row])
        [(x, t, _, _)] = train["wins"]
        self.assertEqual(x[t.argmax(), 0].item(), 1.0)

    def test_invalid_or_leaky_examples_fail_closed(self):
        for visits in ([0, -1, 3], [0, 3], [2, False, 3]):
            bad = record()
            bad["search_targets"][0]["visits"] = visits
            with self.assertRaises(ValueError):
                mix.examples([bad])
        with self.assertRaisesRegex(ValueError, "overlapping"):
            mix.examples([record(), record(split="valid", defender="mini")])
        bad = record()
        bad["attack_trajectories"]["1"][0]["continuation_digest"] = "b" * 64
        with self.assertRaisesRegex(ValueError, "same-state"):
            mix.examples([bad])

    def test_two_opponents_of_one_family_do_not_meet_quorum(self):
        rows = self.rows + [record("b", "valid", defender="mini")]
        result, info = mix.fit(self.parent, rows, seed=6, device="cpu", min_win_families=2)
        self.assertIs(result, self.parent)
        self.assertEqual(info["counts"]["valid"]["wins_families"], 1)
        self.assertEqual(info["selected"]["epoch"], 0)
        with self.assertRaises(ValueError):
            mix.fit(self.parent, rows, seed=6, device="cpu", min_win_families=0)

    def test_epoch_zero_and_missing_win_pairs_keep_parent(self):
        for rows in (
            [],
            [record(), record("b", "valid", scores=(3, 0))],
            [record(), record("b", "valid", scores=(1, 3))],
        ):
            selected, info = mix.fit(self.parent, rows, device="cpu", seed=1, epochs=3)
            self.assertIs(selected, self.parent)
            self.assertEqual(info["selected"]["epoch"], 0)

    def test_star_improvement_cannot_hide_a_win_regression(self):
        before = dict(win_accuracy=0.8, wins=0.6, loss=1.0)
        for change in (dict(wins=0.61), dict(win_accuracy=0.79)):
            self.assertFalse(mix._improves(dict(before, loss=0.9, **change), before, before))

    def test_guard_decomposes_validation_only_and_retains_non_exit_tactics(self):
        rows = [
            v9_record("a", "train", score=1),
            v9_record("b", "valid", score=1, finish=True),
            v9_record("c", "valid", score=2),
            v9_record("d", "valid"),
        ]
        train, valid, counts = mix.examples(rows, guard_stars=True)
        self.assertEqual(set(train), set(mix.WEIGHT))
        self.assertEqual(counts["valid"]["stars"], 2)
        self.assertEqual(counts["valid"]["late_stars"], 1)
        self.assertEqual(counts["valid"]["late_menu"], 2)
        self.assertEqual(counts["valid"]["early_menu"], 1)
        self.assertAlmostEqual(valid["late_stars"][0][2], 1)
        self.assertAlmostEqual(valid["late_menu"][0][2], 0.5)
        del rows[2]
        result, info = mix.fit(self.parent, rows, guard_stars=True, device="cpu", seed=1)
        self.assertIs(result, self.parent)
        self.assertIn("phase-specific", info["reason"])

    def test_exit_split_handles_paid_and_additional_exits_without_inflating_wins(self):
        primary = v9_record("a", "train", score=1, finish=True)
        additional = v9_record("b", "train", score=1)
        (step,) = additional["attack_trajectories"]["1"]
        exit_input = step["inputs"][1].copy()
        exit_input[mix.FINISH_INPUT] = 1
        additional["finish_pairs"] = [
            dict(
                ply=0,
                anchor="1",
                state_digest=step["state_digest"],
                continuation_digest=step["continuation_digest"],
                inputs=exit_input,
                outcome=dict(termination="terminal", payout=dict(stars=1, honor=2), plies=1),
            )
        ]
        win = v9_record("c", "train", finish=True)
        rows = [primary, additional, win]
        original, _, _ = mix.examples(rows)
        train, _, counts = mix.examples(rows, guard_stars=True, separate_exits=True)
        self.assertEqual(len(original["stars"]), 3)
        self.assertEqual(len(train["stars"]), 1)
        self.assertEqual(len(train["wins"]), 0)
        self.assertEqual(counts["train"]["exit_wins"], 1)
        self.assertEqual(counts["train"]["exit_stars"], 2)
        self.assertEqual(counts["train"]["exits_families"], 3)
        self.assertTrue(all(w == 1 / 3 for _, _, w, _ in train["exits"]))
        self.assertEqual(train["stars"][0][2], 1)
        self.assertLess(mix.EXIT_WEIGHT, mix.WEIGHT["stars"])
        exit_input[mix.FINISH_INPUT] = 2
        with self.assertRaisesRegex(ValueError, "exit markers"):
            mix.examples(rows, separate_exits=True)

    def test_exit_guard_requires_continuation_improvement_and_retains_quorum(self):
        before = dict(
            wins=0.5,
            win_accuracy=0.7,
            loss=0.8,
            stars=1.0,
            stars_accuracy=0.4,
            late_stars=1.0,
            late_stars_accuracy=0.3,
            exits_accuracy=0.99,
            early_menu_kl=0,
            late_menu_kl=0,
        )
        only_loss = dict(before, stars=0.9, loss=0.77)
        changed = dict(only_loss, stars_accuracy=0.45)
        self.assertFalse(mix._improves(only_loss, before, before))
        self.assertTrue(mix._improves(changed, before, before))
        self.assertFalse(
            mix._improves(dict(changed, loss=0.7, stars_accuracy=0.42), before, changed)
        )
        self.assertEqual(
            mix._violations(dict(changed, exits_accuracy=0.94), before), ["exits_accuracy"]
        )
        with self.assertRaisesRegex(ValueError, "guard_stars"):
            mix.fit(self.parent, [], device="cpu", seed=1, separate_exits=True)
        rows = [
            v9_record(f"{split}{s}", split, score=s) for split in ("train", "valid") for s in (0, 1)
        ]
        kwargs = dict(device="cpu", seed=1, guard_stars=True, separate_exits=True, epochs=2)
        model, state = mix.fit(self.parent, rows, **kwargs)
        self.assertIs(model, self.parent)
        self.assertIn("exit comparisons", state["reason"])
        rows.extend(v9_record(split, split, score=1, finish=True) for split in ("train", "valid"))
        model, state = mix.fit(self.parent, rows, **kwargs)
        self.assertEqual(state["guard"]["weights"]["exits"], mix.EXIT_WEIGHT)
        self.assertEqual(state["before"]["changes"]["exits"], dict(pairs=1, better=0, worse=0))
        self.assertEqual(state["selected"]["epoch"], 0)
        self.assertEqual(len(state["history"]), 3)
        json.dumps(state, allow_nan=False)

    def test_guard_fails_closed_on_inconsistent_features_and_native_heads(self):
        with self.assertRaisesRegex(ValueError, "pre-action"):
            mix.examples(self.rows, guard_stars=True)
        with self.assertRaisesRegex(ValueError, "native attack heads"):
            parent = dict(self.parent, finish_head=[1] * 6)
            mix.fit(parent, [], guard_stars=True, device="cpu", seed=1)

    def test_guard_rejects_late_regressions_even_when_global_losses_improve(self):
        before = dict(
            stars=2,
            stars_accuracy=0.5,
            late_stars=2,
            late_stars_accuracy=0.5,
            early_menu_kl=0,
            late_menu_kl=0,
        )
        candidate = dict(before, stars=1, late_stars=1, stars_accuracy=0.65)
        self.assertFalse(mix._violations(candidate, before))
        for key, value in (
            ("stars", 2.1),
            ("late_stars", 2.1),
            ("stars_accuracy", 0.4),
            ("late_stars_accuracy", 0.4),
            ("early_menu_kl", 0.021),
            ("late_menu_kl", 0.021),
        ):
            with self.subTest(key=key):
                self.assertTrue(mix._violations({**candidate, key: value}, before))

    def test_guarded_update_measures_parent_relative_drift_and_reloads(self):
        rows = [
            v9_record(f"{split}{s}", split, score=s) for split in ("train", "valid") for s in (0, 1)
        ]
        selected, info = mix.fit(
            self.parent, rows, device="cpu", seed=1, epochs=3, guard_stars=True
        )
        self.assertNotEqual(selected, self.parent)
        for key in ("late_menu_kl", "early_menu_kl"):
            self.assertEqual(info["before"][key], 0)
            self.assertGreater(info["selected"][key], 0)
            self.assertLessEqual(info["selected"][key], mix.MAX_PHASE_KL)
        self.assertEqual(len(info["guard"]["violations"]), 3)
        self.assertFalse(info["guard"]["violations"][info["selected"]["epoch"] - 1])
        json.dumps((selected, info), allow_nan=False)

    def test_fit_updates_both_layers_without_mutating_the_parent(self):
        old = copy.deepcopy(self.parent)
        result, info = mix.fit(self.parent, self.rows, device="cpu", seed=3, epochs=3)
        self.assertEqual(old, self.parent)
        self.assertEqual(info["history"][0]["epoch"], 0)
        self.assertLess(info["selected"]["wins"], info["before"]["wins"])
        for key in ("weights", "output"):
            self.assertNotEqual(result["hidden"][0][key], old["hidden"][0][key])
        json.dumps((result, info), allow_nan=False)
        self.assertEqual(
            (result, info), mix.fit(self.parent, self.rows, device="cpu", seed=3, epochs=3)
        )


if __name__ == "__main__":
    unittest.main()
