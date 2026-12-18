import json
import unittest
from copy import deepcopy
from unittest.mock import patch

import torch
from train_raid_full_policy import ENTITY_FINISH, Head, _improves, batch, fit, metrics


def inputs(x):
    return [x] + [0.0] * 104


def parent():
    return dict(
        format=ENTITY_FINISH,
        training_battles=700,
        hidden=[dict(weights=inputs(0.1), bias=-0.05, output=0.2)],
    )


class FullPolicyTests(unittest.TestCase):
    def test_rescues_holds_and_stars_have_separate_family_budgets(self):
        x, y = inputs(1), inputs(-1)
        rescue = [("a", x, y)] * 8 + [("b", x, y)]
        hold = [("a", y, x)] * 2
        stars = [("c", x, y)] * 20
        rows, mass = batch(rescue, "cpu", hold_pairs=hold, star_pairs=stars)
        self.assertTrue(torch.equal(rows[9, 0], torch.tensor(y)))
        self.assertAlmostEqual(float(mass[:8].sum()), 0.2)
        self.assertAlmostEqual(float(mass[8]), 0.2)
        self.assertAlmostEqual(float(mass[9:11].sum()), 0.4)
        self.assertAlmostEqual(float(mass[11:].sum()), 0.2)
        _, mass = batch(rescue, "cpu", hold_pairs=hold)
        self.assertAlmostEqual(float(mass[-2:].sum()), 0.5)

    def test_rescue_gain_must_survive_removing_one_family_and_keep_other_ranks(self):
        from train_raid_full_policy import _rank_improves, _stable_rescues

        x, y = inputs(1), inputs(-1)
        pairs = [("a", x, y)] * 8 + [("b", x, y), ("c", x, y)]
        _, mass = batch(pairs, "cpu")
        before = -torch.ones(len(pairs))

        def result(n):
            after = before.clone()
            after[:n] = 1
            return dict(
                win_changes=_stable_rescues(before, after, mass, pairs),
                hold_changes=dict(delta=0),
                star_changes=dict(delta=0),
                loss=0.1,
                search_kl=0.01,
            )

        initial, fragile, stable = result(0), result(8), result(9)
        self.assertGreater(fragile["win_changes"]["delta"], 0.3)
        self.assertEqual(fragile["win_changes"]["without_best"], 0)
        self.assertFalse(_rank_improves(fragile, initial))
        self.assertEqual(stable["win_changes"]["without_best"], 0.5)
        self.assertTrue(_rank_improves(stable, initial))
        for field in ("hold_changes", "star_changes"):
            self.assertFalse(_rank_improves(dict(stable, **{field: dict(delta=-0.1)}), initial))
        self.assertFalse(_rank_improves(dict(stable, search_kl=0.03), initial))

    def test_fit_separate_stock_rescues_and_holds(self):
        x, y = inputs(1), inputs(-1)
        model = parent()
        model["hidden"][0]["output"] = -0.001
        opts = dict(
            device="cpu",
            seed=4,
            steps=8,
            train_pairs=[("a", x, y)],
            tune_pairs=[("b", x, y), ("c", x, y)],
            hold_pairs=[("d", x, y)],
            tune_hold_pairs=[("e", x, y)],
            star_pairs=[("f", x, y)],
            tune_star_pairs=[("g", x, y)],
            search=[("a", [x, y], [1, 2])],
            tune_search=[("b", [x, y], [1, 2])],
            guard_search=True,
            rank_changes=True,
        )
        updated, info = fit(model, **opts)
        self.assertNotEqual(updated, model)
        self.assertEqual(info["train"]["hold_pairs"], 1)
        self.assertEqual(info["tune"]["hold_families"], 1)
        self.assertEqual(info["selected"]["win_changes"]["better_families"], 2)
        self.assertEqual(info["selected"]["hold_accuracy"], 1)
        self.assertEqual(info["selected"]["hold_changes"]["better"], 1)
        self.assertEqual(info["selected"]["star_changes"]["better"], 1)
        json.dumps(info, allow_nan=False)
        for bad in (dict(hold_pairs=None), dict(tune_hold_pairs=None), dict(rank_changes=False)):
            with self.assertRaisesRegex(ValueError, "Both hold"):
                fit(model, **(opts | bad))
        for bad in (dict(hold_pairs=[("g", x, y)]), dict(tune_hold_pairs=[("a", x, y)])):
            with self.assertRaisesRegex(ValueError, "Overlapping"):
                fit(model, **(opts | bad))
        for missing in (
            dict(hold_pairs=[]),
            dict(tune_hold_pairs=[]),
            dict(tune_pairs=[("b", x, y)]),
        ):
            kept, info = fit(model, **(opts | missing))
            self.assertIs(kept, model)
            self.assertIn("insufficient", info["skipped"])

    def test_rank_changes_require_gains_even_when_proposals_are_enabled(self):
        from train_raid_full_policy import _rank_improves

        x, y = inputs(1), inputs(-1)
        options = dict(
            search=[("a", [x, y], [1, 3])],
            tune_search=[("b", [x, y], [3, 1])],
            device="cpu",
            seed=2,
            steps=8,
            search_weight=0.1,
            rank_changes=True,
            propose=True,
        )
        args = parent(), [("a", x, y)], [("b", x, y)]
        with self.assertRaisesRegex(ValueError, "guard"):
            fit(*args, **options)
        options["guard_search"] = True
        unchanged, info = fit(*args, **options)
        self.assertIs(unchanged, args[0])
        self.assertEqual(info["guard"]["search_weight"], 0)
        self.assertFalse(info["teacher"]["eligible"])
        baseline, trained = info["history"]
        self.assertLess(trained["loss"], baseline["loss"])
        self.assertEqual(trained["win_changes"]["changed"], 0)
        gain = dict(trained, win_changes=dict(delta=0.1))
        self.assertTrue(_rank_improves(gain, baseline))
        self.assertFalse(_rank_improves(dict(gain, star_changes=dict(delta=-0.1)), baseline))
        self.assertFalse(_rank_improves(dict(gain, search_kl=0.03), baseline))
        self.assertFalse(_rank_improves(dict(gain, win_changes=dict(delta=1e-10)), baseline))

    def test_teacher_gate_counts_families_and_adverse_missing_payouts(self):
        from train_raid_full_policy import teacher_evidence

        trials = [(str(i), 2, 0) for i in range(5)]
        stats = teacher_evidence(trials)
        self.assertEqual(stats["sign_p"], 1 / 32)
        self.assertEqual(stats["win_lower"], 1.0)
        self.assertTrue(stats["eligible"])
        self.assertFalse(teacher_evidence(trials[:1] * 100)["eligible"])
        self.assertFalse(teacher_evidence(trials + [("other", None, None)])["eligible"])
        self.assertFalse(
            teacher_evidence(trials + [(str(i + 5), 1, 3) for i in range(6)])["eligible"]
        )
        for bad in (True, 4, -1, 1.5):
            with self.assertRaisesRegex(ValueError, "payout"):
                teacher_evidence([("ok", 2, bad)])

    def test_exclude_unsampled_teacher_trials_and_check_families(self):
        x, y = inputs(1), inputs(-1)
        trials = [(str(i), 1, 0) for i in range(5)]
        options = dict(
            search=[(str(i), [x, y], [1, 2]) for i in range(5)],
            guard_search=True,
            rank_changes=True,
            device="cpu",
            seed=3,
            steps=8,
            search_weight=0.1,
            tune_search=[("b", [x, y], [1, 2])],
        )
        args = parent(), [("0", x, y)], [("b", x, y)]
        _, info = fit(*args, **options, teacher_trials=trials)
        self.assertEqual(info["guard"]["search_weight"], 0.1)
        options["search"] = options["search"][:-1]
        with self.assertRaisesRegex(ValueError, "training search"):
            fit(*args, **options, teacher_trials=trials)
        _, info = fit(
            *args, **options, teacher_trials=trials, train_families={r[0] for r in trials}
        )
        self.assertEqual(info["teacher"]["unsampled"], 1)
        self.assertEqual(info["guard"]["search_weight"], 0.0)
        with self.assertRaisesRegex(ValueError, "Overlapping"):
            fit(
                *args,
                **options,
                teacher_trials=trials,
                train_families={r[0] for r in trials} | {"b"},
            )

    def test_next_cohort_reports_both_directions_and_weights_families(self):
        from train_raid_full_policy import transfer

        x, y = inputs(1), inputs(-1)
        opposite = parent()
        opposite["hidden"][0]["output"] *= -1
        pairs = dict(policy=[("a", x, y)] * 3 + [("b", y, x)], policy_stars=[])
        rng = torch.get_rng_state()
        report = transfer(parent(), opposite, pairs)
        self.assertTrue(torch.equal(rng, torch.get_rng_state()))
        self.assertEqual(report["policy"]["better"], 1)
        self.assertEqual(report["policy"]["worse"], 3)
        self.assertEqual(report["policy"]["changed"], 4)
        self.assertAlmostEqual(report["policy"]["delta"], 0)
        self.assertIsNone(report["policy_stars"]["delta"])
        json.dumps(report, allow_nan=False)

    def test_proposal_after_rank_veto_still_requires_search_guard(self):
        x, y = inputs(1), inputs(-1)
        args = parent(), [("a", x, y)], [("b", x, y)]
        opts = dict(device="cpu", seed=6, steps=8, search=[("a", [x, y], [3, 1])])
        with self.assertRaisesRegex(ValueError, "guard"):
            fit(*args, propose=True, **opts)
        opts.update(guard_search=True, tune_search=[("b", [x, y], [2, 1])], search_weight=0.0)
        with patch("train_raid_full_policy._improves", return_value=False):
            self.assertIs(fit(*args, **opts)[0], args[0])
            updated, info = fit(*args, propose=True, **opts)
            self.assertTrue(info["provisional"])
            self.assertNotEqual(updated, args[0])
            self.assertLess(info["selected"]["loss"], info["history"][0]["loss"])
            with patch("train_raid_full_policy._search_metrics", return_value=dict(search_kl=0.03)):
                self.assertIs(fit(*args, propose=True, **opts)[0], args[0])

    def test_win_gain_must_preserve_star_ranking(self):
        initial = dict(loss=0.8, accuracy=0.5, star_accuracy=0.6)
        better = dict(initial, loss=0.7, accuracy=0.55)
        self.assertTrue(_improves(better, initial, initial))
        worse = dict(better, accuracy=0.65, star_accuracy=0.59)
        self.assertFalse(_improves(worse, initial, better))
        self.assertTrue(_improves(dict(worse, star_accuracy=0.60), initial, better))

    def test_separate_star_tuning_and_cross_objective_leakage(self):
        x, y = inputs(1), inputs(-1)
        opts = dict(
            device="cpu",
            seed=9,
            steps=8,
            star_pairs=[("c", x, y)],
            tune_star_pairs=[("d", y, x)] * 5,
        )
        _, info = fit(parent(), [("a", x, y)], [("b", x, y)], **opts)
        self.assertEqual(info["tune"], dict(families=1, pairs=1, star_families=1, star_pairs=5))
        self.assertEqual(info["selected"]["accuracy"], 1)
        self.assertEqual(info["selected"]["star_accuracy"], 0)
        _, info = fit(parent(), [("a", x, y)], [], **opts)
        self.assertEqual(info["selected"]["step"], 0)
        for train, tune in (("a", "c"), ("d", "b")):
            with self.assertRaisesRegex(ValueError, "Overlapping"):
                fit(parent(), [(train, x, y)], [(tune, x, y)], **opts)
        with self.assertRaisesRegex(ValueError, "Overlapping"):
            fit(parent(), [("a", x, y)], [("b", x, y)], search=[("d", [x, y], [1, 1])], **opts)

    def test_equal_families_and_credit_for_ties(self):
        rows = [("a", inputs(1), inputs(-1))] * 3 + [("b", inputs(-1), inputs(0))]
        x, weights = batch(rows, "cpu")
        self.assertAlmostEqual(weights[:3].sum().item(), 0.5)
        score = metrics(Head(parent(), 1), x, weights, 1, 0)
        self.assertAlmostEqual(score["accuracy"], 0.75)

    def test_reject_leakage_and_bad_inputs(self):
        train = [("a", inputs(1), inputs(-1))]
        with self.assertRaises(ValueError):
            fit(parent(), train, train, device="cpu", seed=1)
        for bad in ([1.0], inputs(float("nan")), inputs(-1)):
            with self.assertRaises(ValueError):
                batch([("b", bad, inputs(-1))], "cpu")

    def test_parent_fallback(self):
        original = parent()
        train = [("a", inputs(1), inputs(-1))]
        for tune in ([], [("b", inputs(-1), inputs(1))]):
            result, info = fit(original, train, tune, device="cpu", seed=8, steps=16)
            self.assertEqual(result, original)
            self.assertEqual(info["selected"]["step"], 0)
            json.dumps(info, allow_nan=False)

    def test_fit_export_all_layers(self):
        original = parent()
        saved = deepcopy(original)
        train = [("a", inputs(1), inputs(-1))]
        tune = [("b", inputs(2), inputs(-2))]
        result, info = fit(original, train, tune, device="cpu", seed=8, steps=16)
        self.assertEqual(original, saved)
        self.assertEqual(result["training_battles"], original["training_battles"])
        for field in ("weights", "bias", "output"):
            self.assertNotEqual(result["hidden"][0][field], saved["hidden"][0][field])
        self.assertLess(info["selected"]["loss"], info["history"][0]["loss"])
        net = Head(result, 1)
        x, w = batch(tune, "cpu")
        self.assertTrue(torch.isfinite(net(x)).all())
        self.assertEqual(
            metrics(net, x, w, info["temperature"], info["selected"]["step"]),
            info["selected"],
        )
        json.dumps((result, info), allow_nan=False)

    def test_visit_targets_and_padding(self):
        from train_raid_full_policy import search_loss, search_records

        a = ("a", [inputs(-1), inputs(-2)], [4, 0], 0.5)
        b = ("b", [inputs(-1), inputs(-2), inputs(-3)], [1, 1, 1])
        rows, mass = search_records([a, a, b])
        self.assertEqual(mass, [0.25, 0.25, 0.5])
        loss = search_loss(Head(parent(), 1), rows, "cpu")
        self.assertAlmostEqual(loss.item(), torch.log(torch.tensor(3.0)).item())
        for visits in ([0, 0], [-1, 2], [1.5, 0.5], [1]):
            with self.assertRaises(ValueError):
                search_records([("a", a[1], visits)])

    def test_search_disjoint_and_fit(self):
        train = [("a", inputs(1), inputs(-1))]
        tune = [("b", inputs(2), inputs(-2))]
        search = [("c", [inputs(1), inputs(-1)], [3, 0])]
        config = dict(device="cpu", seed=1, steps=8)
        updated, info = fit(parent(), train, tune, search=search, **config)
        self.assertEqual(info["search"]["positions"], 1)
        self.assertNotEqual(updated, fit(parent(), train, tune, **config)[0])
        with self.assertRaises(ValueError):
            fit(parent(), train, tune, search=[("b", *search[0][1:])], **config)

    def test_guard_caps_search_shift_and_protects_validation_split(self):
        from train_raid_full_policy import MAX_SEARCH_KL

        train = [("a", inputs(1), inputs(-1))]
        tune = [("b", inputs(2), inputs(-2))]
        records = [("c", [inputs(1), inputs(-1)], [3, 0], 0.1)]
        hold = [("d", [inputs(1), inputs(-1)], [2, 1])]
        opts = dict(device="cpu", seed=5, steps=8, search=records)
        with self.assertRaisesRegex(ValueError, "Held-out"):
            fit(parent(), train, tune, tune_search=hold, **opts)
        with self.assertRaisesRegex(ValueError, "Overlapping"):
            fit(parent(), train, tune, guard_search=True, tune_search=records, **opts)
        kept, empty = fit(parent(), train, tune, guard_search=True, **opts)
        self.assertEqual(kept, parent())
        self.assertEqual(empty["selected"]["step"], 0)
        updated, stats = fit(parent(), train, tune, guard_search=True, tune_search=hold, **opts)
        self.assertNotEqual(updated, parent())
        self.assertEqual(stats["guard"]["families"], 1)
        self.assertEqual(stats["history"][0]["search_kl"], 0)
        self.assertLessEqual(stats["selected"]["search_kl"], MAX_SEARCH_KL)
        unsafe = dict(stats["selected"], search_kl=MAX_SEARCH_KL * 2)
        initial = stats["history"][0]
        self.assertFalse(_improves(unsafe, initial, initial))
        json.dumps(stats, allow_nan=False)

    def test_search_guard_corrects_unvisited_mass_and_equalizes_families(self):
        from train_raid_full_policy import _reference_batches, _search_metrics, search_records

        first = ("a", [inputs(2), inputs(-2)], [5, 0], 0.25)
        second = ("b", [inputs(-1), inputs(1), inputs(2)], [1, 0, 0], 1)
        rows, mass = search_records([first] * 129 + [second])
        prior = Head(parent(), 1)
        candidate = parent()
        candidate["hidden"][0]["output"] = 0.8
        batches = list(_reference_batches(prior, rows, mass, "cpu"))
        actual = _search_metrics(Head(candidate, 1), batches)
        expected = 0.0
        for record in (first, second):
            _, x, y, inclusion = record
            correction = torch.where(
                torch.tensor(y) == 0, -torch.tensor(inclusion).float().log(), 0
            )
            logits = [
                Head(m, 1)(torch.tensor(x, dtype=torch.float32)).squeeze(-1) + correction
                for m in (parent(), candidate)
            ]
            p, q = [v.log_softmax(0) for v in logits]
            expected += 0.5 * float((p.exp() * (p - q)).sum().detach())
        self.assertAlmostEqual(expected, actual["search_kl"], places=6)

    def test_zero_search_weight_ignores_teacher_preference_but_keeps_guard(self):
        opts = dict(
            train_pairs=[("a", inputs(1), inputs(-1))],
            tune_pairs=[("b", inputs(2), inputs(-2))],
            tune_search=[("d", [inputs(1), inputs(-1)], [2, 1])],
            device="cpu",
            seed=5,
            steps=8,
            guard_search=True,
        )

        def train(visits, weight=0.0, second=1):
            return fit(
                parent(),
                search=[("c", [inputs(-1), inputs(second)], visits)],
                search_weight=weight,
                **opts,
            )

        normal, meta = train([1, 99])
        self.assertEqual(normal, train([99, 1])[0])
        # Changing the menu must still change the KL gradient at zero CE weight.
        other, stats = train([1, 99], second=20)
        self.assertEqual(meta["selected"]["step"], stats["selected"]["step"])
        self.assertNotEqual(normal, other)
        self.assertNotEqual(normal, train([99, 1], 0.1)[0])
        self.assertGreater(meta["selected"]["search_kl"], 0)
        self.assertEqual(meta["guard"]["search_weight"], 0)
        for value in (False, -1, float("nan"), float("inf")):
            with self.assertRaisesRegex(ValueError, "Invalid search weight"):
                train([1, 99], value)

    def test_zero_search_weight_without_guard_matches_pair_only_training(self):
        opts = dict(
            train_pairs=[("a", inputs(1), inputs(-1))],
            tune_pairs=[("b", inputs(2), inputs(-2))],
            device="cpu",
            seed=5,
            steps=8,
        )
        search = [("c", [inputs(1), inputs(-1)], [1, 99])]
        reference, _ = fit(parent(), **opts)
        result, _ = fit(parent(), search=search, search_weight=0, **opts)
        self.assertNotEqual(reference, parent())
        self.assertEqual(result, reference)
