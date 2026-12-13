"""Contract checks for training the archived attacking policy against multiple defenders."""

import gzip
import hashlib
import json
import tempfile
import unittest
from pathlib import Path

import torch
from train_raid_league_attack import (
    BATCH,
    FORMAT,
    WIDTH,
    batches,
    evaluate,
    examples,
    fit,
    network,
    read_rows,
)


def move(chosen=0, size=2):
    return dict(chosen=chosen, inputs=[[float(i)] * WIDTH for i in range(size)])


def row(family="a", defender="joint", split="train", stars=2):
    return dict(
        family=family,
        defender=defender,
        split=split,
        opponents={
            "stress": {defender: dict(termination="terminal", payout=dict(stars=stars, honor=2))}
        },
        attack_trajectories={"stress": [move()]},
    )


def parent():
    return dict(
        format=FORMAT,
        training_battles=75,
        hidden=[dict(weights=[0.01] * WIDTH, bias=0.1, output=0.2)],
    )


def branch_row(family="a", split="train", defender="joint", scores=(1, 3), choices=(0, 1)):
    sample = row(family, defender, split)
    sample["opponents"] = {}
    sample["attack_trajectories"] = {}
    for i, (score, selected) in enumerate(zip(scores, choices, strict=True)):
        result = dict(termination="terminal", payout=dict(stars=score, honor=2))
        if score is None:
            result.update(termination="turn_limit", payout=None)
        name = f"pilot_{i}"
        sample["opponents"][name] = {defender: result}
        sample["attack_trajectories"][name] = [
            dict(
                move(selected),
                ply=0,
                state_digest=hashlib.sha256(family.encode()).hexdigest(),
                actions=["hold", "finish"],
            )
        ]
    return sample


class LeagueAttackTests(unittest.TestCase):
    def setUp(self):
        self.valid = row("hold", split="valid")
        self.branch_valid = branch_row("hold", "valid")

    def test_only_played_choices_at_same_prefix_are_supervised(self):
        record = branch_row()
        trajectories = record["attack_trajectories"]
        second = trajectories["pilot_1"][0]
        second["inputs"].reverse()
        second["actions"].reverse()
        second["chosen"] = 0
        # An action never attempted by either player contributes no negative label.
        for i, trajectory in enumerate(trajectories.values()):
            trajectory[0]["actions"].append({"move": {"actor": 2, "cell": [1, 1]}})
            trajectory[0]["inputs"].append([2.0] * WIDTH)
            trajectory.append(dict(trajectory[0], ply=2, state_digest=str(i) * 64))
        train, _, stats = examples([record, self.branch_valid], attack_labels="branches")
        self.assertEqual(len(train), 1)
        x, label, weight = train[0]
        self.assertEqual(tuple(x.shape), (2, WIDTH))
        self.assertEqual(x[label, 0].item(), 1)
        self.assertEqual(weight, 1)
        self.assertEqual(stats["train"]["no_alternative"], 2)
        self.assertEqual(stats["train"]["labelled_states"], 1)

    def test_strict_branch_modes_never_fall_back_to_winning_trajectory(self):
        for sample in (
            row(),
            branch_row(choices=(0, 0)),
            branch_row(scores=(1, 1)),
            branch_row(scores=(None, 2)),
            branch_row(scores=(0, 2, 3), choices=(0, 1, 0)),
        ):
            with self.assertRaises(ValueError):
                examples([sample, self.branch_valid], attack_labels="branches")
        for change in (
            dict(state_digest="b" * 64),
            dict(state_digest="missing"),
            dict(inputs=move(0, 3)["inputs"]),
            dict(actions=["hold", "hold"]),
            dict(inputs=move(0)["inputs"][::-1]),
            dict(chosen=True),
            dict(ply=1),
        ):
            sample = branch_row()
            sample["attack_trajectories"]["pilot_1"][0].update(change)
            with self.assertRaises(ValueError):
                examples([sample, self.branch_valid], attack_labels="branches")
        fake = branch_row()
        fake["opponents"]["pilot_1"]["joint"]["settled_at_stop"] = "turn_limit"
        with self.assertRaisesRegex(ValueError, "same-state"):
            examples([fake, self.branch_valid], attack_labels="branches")

    def test_controlled_requires_equal_explicit_continuation_digests(self):
        rows = [branch_row(), self.branch_valid]
        with self.assertRaisesRegex(ValueError, "continuation_digest"):
            examples(rows, attack_labels="controlled")
        for record in rows:
            for trajectory in record["attack_trajectories"].values():
                trajectory[0]["continuation_digest"] = "e" * 64
        train, _, _ = examples(rows, attack_labels="controlled")
        self.assertEqual(len(train), 1)
        rows[0]["attack_trajectories"]["pilot_0"][0]["continuation_digest"] = "d" * 64
        with self.assertRaisesRegex(ValueError, "same-state"):
            examples(rows, attack_labels="controlled")

    def test_paid_branch_preference_trains_exported_native_policy(self):
        train, valid, stats = examples(
            [branch_row(scores=(0, 3)), self.branch_valid], attack_labels="branches"
        )
        self.assertEqual(stats["train"]["positions"], 1)
        candidate, report = fit(parent(), train, valid, "cpu", 121226, epochs=1)
        self.assertLess(report["selected"]["loss"], report["before"]["loss"])
        self.assertEqual(candidate["format"], FORMAT)

    def test_prefix_overlap_and_defender_weights(self):
        train, _, _ = examples(
            [branch_row(), branch_row(defender="mini"), self.branch_valid], attack_labels="branches"
        )
        self.assertEqual([x[-1] for x in train], [0.5, 0.5])
        duplicate = branch_row()
        duplicate["family"] = "renamed"
        with self.assertRaisesRegex(ValueError, "reused"):
            examples([branch_row(), duplicate, self.branch_valid], attack_labels="branches")
        with self.assertRaisesRegex(ValueError, "discount"):
            examples(
                [branch_row(), self.branch_valid], attack_labels="branches", discount_zero_star=True
            )

    def test_optional_zero_star_discount_survives_family_normalization(self):
        samples = [row(stars=0), row("b"), row("c"), row("c", defender="mini", stars=0)]
        train, _, _ = examples([*samples, self.valid])
        self.assertEqual(train[0][-1], 1.0)
        train, valid, _ = examples([*samples, self.valid], discount_zero_star=True)
        self.assertEqual([x[-1] for x in train], [0.1, 1.0, 0.5, 0.05])
        self.assertEqual(valid[0][-1], 1.0)

    def test_equal_family_weight_across_defenders_tied_winners_and_lengths(self):
        first = row()
        first["opponents"]["other"] = first["opponents"]["stress"]
        first["attack_trajectories"]["other"] = [move(1), move(1)]
        train, valid, stats = examples([first, row(defender="mini"), row("b"), self.valid])
        self.assertEqual(len(valid), 1)
        self.assertEqual([x[-1] for x in train], [0.25, 0.125, 0.125, 0.5, 1.0])
        self.assertEqual(stats["train"]["families"], 2)
        self.assertEqual(stats["train"]["rows"], 3)
        self.assertEqual(stats["train"]["winners"], {"other": 1, "stress": 3})

    def test_prioritize_stars_then_honor_and_discard_censored_or_forced_steps(self):
        first = row()
        first["opponents"].update(
            worse=dict(joint=dict(termination="terminal", payout=dict(stars=1, honor=100))),
            higher=dict(joint=dict(termination="terminal", payout=dict(stars=2, honor=3))),
            capped=dict(
                joint=dict(termination="turn_limit", payout=None, available_payout=dict(stars=3))
            ),
            artificial=dict(
                joint=dict(
                    termination="repetition", settled_at_stop=True, payout=dict(stars=3, honor=99)
                )
            ),
        )
        first["attack_trajectories"].update(
            worse=[move()], higher=[move(size=1), move(1)], capped=[move()], artificial=[move()]
        )
        train, _, stats = examples([first, self.valid])
        self.assertEqual(len(train), 1)
        self.assertEqual(train[0][1], 1)
        self.assertEqual(stats["train"]["official"], 3)
        self.assertEqual(stats["train"]["winners"], {"higher": 1})

    def test_metadata_drift_and_contradictory_payouts_are_rejected(self):
        samples = [dict(row(), layout_digest="a" * 64), dict(self.valid, layout_digest="a" * 64)]
        with self.assertRaisesRegex(ValueError, "layout"):
            examples(samples)
        with self.assertRaisesRegex(ValueError, "Defender"):
            examples(
                [dict(row(), defence_sha256="0" * 64), dict(self.valid, defence_sha256="1" * 64)]
            )
        invalid = row()
        invalid["opponents"]["stress"]["joint"]["current_stars"] = 1
        with self.assertRaisesRegex(ValueError, "board stars"):
            examples([invalid, self.valid])
        # A defeated raider may forfeit board stars at settlement.
        invalid["opponents"]["stress"]["joint"]["payout"]["stars"] = 0
        self.assertEqual(len(examples([invalid, self.valid])[0]), 1)

    def test_reject_duplicate_and_leakage_even_if_row_is_unpaid(self):
        unpaid = row()
        unpaid["opponents"]["stress"]["joint"]["payout"] = None
        for bad in (row(), row(defender="mini", split="valid"), row(split="test"), row("")):
            with self.assertRaises(ValueError):
                examples([unpaid, bad, row("b"), self.valid])
        with self.assertRaises(ValueError):
            examples([unpaid, self.valid])

    def test_reject_invalid_actions_inputs_and_rewards(self):
        for bad in (
            move(-1),
            move(True),
            move(2),
            dict(chosen=0, inputs=[[1.0]] * 2),
            dict(chosen=1, inputs=[[float("nan")] * WIDTH] * 2),
        ):
            with self.assertRaises(ValueError):
                examples([dict(row(), attack_trajectories={"stress": [bad]}), self.valid])
        for bad in (4, False, -1):
            with self.assertRaises(ValueError):
                examples([row(stars=bad), self.valid])

    def test_padding_is_local_to_batch_and_masked(self):
        first = row()
        first["attack_trajectories"]["stress"] = [move(0)] * BATCH + [move(2, 3)]
        train, _, _ = examples([first, self.valid])
        first, last = list(batches(train, "cpu", range(len(train))))
        self.assertEqual(tuple(first[0].shape), (BATCH, 2, WIDTH))
        self.assertEqual(tuple(last[0].shape), (1, 3, WIDTH))
        _, mask, _, _ = next(batches(train, "cpu", [0, BATCH]))
        self.assertEqual(mask.tolist(), [[True, True, False], [True, True, True]])

    def test_gzip_cpu_fit_and_native_export(self):
        with tempfile.TemporaryDirectory() as folder:
            source = Path(folder) / "data.jsonl.gz"
            with gzip.open(source, "wt") as stream:
                for r in (row(), self.valid):
                    print(json.dumps(r), file=stream)
            train, valid, _ = examples(read_rows([source]))
        old = torch.get_num_threads()
        self.addCleanup(torch.set_num_threads, old)
        torch.set_num_threads(1)
        candidate, report = fit(parent(), train, valid, "cpu", 121226, epochs=1)
        self.assertNotEqual(candidate["hidden"], parent()["hidden"])
        self.assertEqual(candidate["format"], FORMAT)
        self.assertEqual(len(report["history"]), 2)
        reloaded = network(json.loads(json.dumps(candidate)), "cpu")
        self.assertEqual(evaluate(reloaded, valid, "cpu")["loss"], report["selected"]["loss"])


if __name__ == "__main__":
    unittest.main()
