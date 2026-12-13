import itertools
import unittest

import torch
from collect_raid_pair import _paid, _parent_first, _prefix, run
from prepare_raid_choices import merge_decisions
from raid_pair import (
    RaidPair,
    continuation_preference,
    joint_targets,
    menu_loss,
    pair_inputs,
    utility_loss,
    utility_targets,
)
from test_raid_choices import example
from train_raid_pair import (
    batch,
    history_effect,
    initialize,
    normalization,
    prepare,
    replay,
    summarize,
)


def decision(**kwargs):
    r = example(
        local=[[0.0] * 56, [1.0] * 56],
        y=[1, 0],
        prefix="visible",
        continuation="student",
        courses=[None, "hold"],
        played_index=1,
        budget_before=2,
        already_conceded=0,
        mix_action="hold",
        stops=["terminal"] * 2,
    )
    return r | kwargs


class JointTests(unittest.TestCase):
    def test_continuation_preference_masks_missing_and_holds_anchor_fixed(self):
        y = torch.tensor([[2, 0], [0, 2], [0, 0], [-1, 0], [2, -1], [3, 2]])
        z = torch.zeros(6, 3, 2, requires_grad=True)
        old = torch.tensor([1, 1, 1, 1, 1, 0])
        new = torch.tensor([2, 2, 2, 2, 2, 2])
        loss = continuation_preference(z, old, new, y[:, 0], y[:, 1])
        self.assertFalse(loss[2:5].any())
        loss.sum().backward()
        self.assertFalse(z.grad[:, 0].any())
        self.assertFalse(z.grad[2:5].any())
        self.assertLess(z.grad[0, 2, 0], 0)
        self.assertGreater(z.grad[1, 2, 0], 0)
        self.assertLess(z.grad[5, 2, 0], 0)
        self.assertGreater(z.grad[0, 1, 0], 0)

    def test_unplayed_cannot_have_a_payout(self):
        d = decision(stops=["terminal", "unplayed"])
        with self.assertRaises(ValueError):
            prepare(merge_decisions([d]), True)
        data = prepare(merge_decisions([d | dict(y=[1, None])]), True)
        self.assertEqual(data["train"][0]["labels"].tolist(), [1, -1])

    def test_available_saves_count_decisions_and_distinct_families(self):
        y = torch.tensor([[2, 0, 0], [1, 0, -1], [0, 1, 0], [0, 2, 0], [-1, 0, 1], [0, 1, 0]])
        terminal = torch.full_like(y, -1)
        terminal[3, 0] = 0
        terminal[5, 1] = 1
        scores = torch.zeros(6, 3, 2)
        scores[:, 2, 0] = 1
        b = dict(
            stars=y,
            other=torch.full_like(y, -2),
            terminal=terminal,
            pairs=scores,
            stock=torch.zeros_like(y, dtype=torch.bool),
        )
        report = summarize([dict(family="a")] * 2 + [dict(family="b")] * 4, [b])
        self.assertEqual(report["rescue_menus"], 2)
        self.assertEqual(report["rescue_families"], 1)
        self.assertEqual(report["risk_menus"], 1)
        counts = replay(torch.nn.Identity(), [b], 0, 1)
        self.assertEqual(counts["available_saves"], 2)
        self.assertEqual(counts["saves"], 1)
        self.assertEqual(counts["unresolved_saves"], 1)
        self.assertEqual(counts["unchanged_payout_changes"], 2)

    def test_normalized_cost_with_unknowns(self):
        cases = list(itertools.product(range(-2, 4), repeat=2))
        targets, valid = utility_targets(torch.tensor(cases))
        self.assertFalse(valid[:, 0].any())
        self.assertFalse(targets[:, 0].any())
        for i, (a, b) in enumerate(cases):
            known = min(a, b) >= 0
            self.assertEqual(bool(valid[i, 1]), known)
            delta = (a - b + 6 * ((a > 0) - (b > 0))) / 9 if known else 0
            self.assertAlmostEqual(targets[i, 1, 0].item(), max(0, delta))
            self.assertAlmostEqual(targets[i, 1, 1].item(), max(0, -delta))

    def test_joint_risk_does_not_invert_individual_rescue(self):
        y = torch.tensor([[2, 0, -1, -2], [-1, 3, 0, -2]])
        other = torch.tensor([[0, 3, 1, -2], [1, 0, 3, -2]])
        for rank in (False, True):
            a = torch.zeros(2, 4, 2, requires_grad=True)
            z = torch.zeros(2, 4, 6, requires_grad=True)
            loss = utility_loss(a, z, y, other, torch.full_like(y, -1), rank=rank)
            self.assertTrue(torch.isfinite(loss).all())
            loss.sum().backward()
            self.assertLess(a.grad[0, 1, 0], 0)
            self.assertGreater(a.grad[0, 1, 1], 0)
            self.assertLess(z.grad[0, 1, 5], 0)
            self.assertFalse(a.grad[1].any())
            self.assertFalse(a.grad[0, 2:].any())
            self.assertFalse(z.grad[y < 0].any())
            self.assertFalse(z.grad[1, :, 4:].any())

    def test_policy_does_not_reward_neutral_override(self):
        y = torch.tensor([[0, 0, 1]])
        a = torch.zeros(1, 3, 2, requires_grad=True)
        utility_loss(
            a, torch.zeros(1, 3, 6), y, torch.full_like(y, -2), torch.full_like(y, -1), rank=True
        ).sum().backward()
        self.assertGreater(a.grad[0, 1, 0], a.grad[0, 1, 1])

    def test_all_pairs_with_unknowns(self):
        cases = list(itertools.product(range(-1, 4), repeat=4))
        x = torch.tensor(cases)
        t, m = joint_targets(x[:, :2], x[:, 2:])
        self.assertFalse(m[:, 0].any())
        for i, (a, b, c, d) in enumerate(cases):
            known = min(a, b, c, d) >= 0
            self.assertEqual(bool(m[i, 1]), known)
            self.assertEqual(
                t[i, 1].tolist(),
                [
                    known and b == d == 0 and max(a, c) > 0,
                    known and ((a == 0 and b > 0) or (c == 0 and d > 0)),
                ],
            )
        self.assertEqual(len(cases), 625)

    def test_no_gradient_for_unknown_or_padding_and_absolute_only_when_parent_missing(self):
        y = torch.tensor([[0, 1, -1, -2], [-1, 0, 3, -2], [-1, -1, -1, -2]])
        a = torch.randn(3, 4, 2, requires_grad=True)
        z = torch.randn(3, 4, 4, requires_grad=True)
        loss = menu_loss(a, z, y, torch.full_like(y, -2), torch.full_like(y, -1))
        self.assertTrue(torch.isfinite(loss).all())
        self.assertEqual(loss[-1].item(), 0.0)
        loss.sum().backward()
        self.assertTrue((a.grad[1:] == 0).all())
        self.assertTrue((a.grad[0, 2:] == 0).all())
        self.assertTrue((z.grad[y < 0] == 0).all())
        self.assertGreater(z.grad[1, 1].abs().sum().item(), 0.0)

    def test_star_only_preferences(self):
        y = torch.tensor([[3, 1], [1, 3]])
        a = torch.zeros(2, 2, 2, requires_grad=True)
        menu_loss(
            a, torch.zeros(2, 2, 4), y, torch.full_like(y, -2), torch.full_like(y, -1)
        ).sum().backward()
        self.assertLess(a.grad[0, 1, 0].item(), a.grad[0, 1, 1].item())
        self.assertGreater(a.grad[1, 1, 0].item(), a.grad[1, 1, 1].item())

    def test_context_is_explicit_and_backward_compatible(self):
        args = (torch.zeros(1, 2, 207), torch.ones(1, 2, dtype=torch.bool), torch.zeros(1, 2))
        inputs = pair_inputs(*args, reply=torch.tensor([6]), budget_before=torch.tensor([1]))
        self.assertEqual(inputs[0, 1, -2:].tolist(), [0.25, 0.125])
        torch.testing.assert_close(inputs[:, :, :624], pair_inputs(*args))
        with self.assertRaises(ValueError):
            pair_inputs(*args, reply=torch.tensor([6]))
        net = RaidPair(context=True)
        self.assertEqual(net(inputs).shape, (1, 2, 2))
        ck = net.checkpoint(
            dict(format="warzone-history-value-v1"),
            (torch.zeros(207), torch.ones(207)),
            risk=1,
            threshold=0,
        )
        self.assertTrue(ck["pair"]["context"])
        self.assertEqual(len(ck["pair"]["hidden"]["weights"][0]), 626)

    def test_match_exact_context_and_never_combine_different_histories(self):
        for changes in (
            {},
            {"prefix": "else"},
            {"budget_before": 3},
            {"continuation": "other"},
            {"courses": ["x", "hold"]},
        ):
            other = decision(attack="b", y=[0, 0], **changes)
            rows = prepare(merge_decisions([decision(), other]), True)["train"]
            self.assertEqual(rows[0]["other"].tolist(), [-2, -2] if changes else [0, 0])
        for k in ("prefix", "budget_before", "courses", "mix_action", "played_index", "stops"):
            r = decision()
            del r[k]
            with self.assertRaises(ValueError):
                prepare(merge_decisions([r]), True)
        with self.assertRaises(ValueError):
            merge_decisions([decision(), decision(prefix="different")])
        with self.assertRaises(ValueError):
            merge_decisions([decision(), decision(match_parent="other")])
        with self.assertRaises(ValueError):
            merge_decisions([decision(), decision(attack="b", split="valid")])

    def test_identity_checks_and_official_forfeit(self):
        x = decision(attack_sha256="one", layout_digest="grid", already_conceded=1)
        for change in (
            dict(attack="b"),
            dict(reply=3, attack_sha256="two"),
            dict(reply=3, match_parent="new"),
            dict(family="else"),
        ):
            with self.assertRaises(ValueError):
                prepare(merge_decisions([x, x | change]), True)
        other = x | dict(attack="b", attack_sha256="two")
        rows = prepare(merge_decisions([x, other]), True)["train"]
        self.assertEqual(rows[0]["other"].tolist(), [1, 0])

    def test_phase_mass_before_family_attack_and_decision(self):
        rows = [decision(reply=i) for i in (2, 4, 25, 49)]
        rows.extend([decision(family="else"), decision(attack="b")])
        weighted = prepare(merge_decisions(rows), True, [25, 49])["train"]
        self.assertEqual([r["weight"] for r in weighted], [0.25, 0.25, 2, 2, 1, 0.5])
        for starts in ([49, 25], [2], [25, 25], [True], [321]):
            with self.assertRaises(ValueError):
                prepare(merge_decisions(rows), True, starts)

    def test_history_ablation_holds_cost_and_context_fixed(self):
        x = torch.zeros(1, 2, 626)
        x[0, 1, [135, 342, 549]] = 1
        x[0, 1, 623:] = 2

        def score(features):
            self.assertEqual(features[0, 1, 623:].tolist(), [2, 2, 2])
            return torch.stack((features[..., [135, 342, 549]].sum(-1), features[..., 623]), -1)

        b = dict(
            pairs=x,
            stars=torch.tensor([[2, 0]]),
            terminal=torch.full((1, 2), -1),
            stock=torch.tensor([[True, False]]),
        )
        result = history_effect(score, [b], 0, 1)
        self.assertEqual(result["saves"], 1)
        self.assertEqual(result["stars_saved"], 2)
        self.assertEqual(x[0, 1, 135], 1)

    def test_warm_start_preserves_logits(self):
        old = RaidPair()
        new = RaidPair(context=True)
        parent = dict(format="warzone-history-value-v1")
        ck = old.checkpoint(parent, (torch.zeros(207), torch.ones(207)), risk=1, threshold=0)
        initialize(new, ck, parent)
        x = torch.randn(8, 626)
        torch.testing.assert_close(old(x[:, :624]), new(x))
        with self.assertRaises(ValueError):
            initialize(new, ck, dict(parent, hidden={}))

    def test_real_batch_and_joint_counts(self):
        parent = dict(
            hidden=dict(weights=[[0.0] * 151], bias=[0.0]),
            weights=[[0.0]] * 4,
            bias=[0.0] * 4,
            center=[0.0] * 151,
            scale=[1.0] * 151,
        )
        rows = prepare(
            merge_decisions([decision(stock="hold"), decision(stock="hold", attack="b", y=[0, 0])]),
            True,
        )["train"]
        b = batch(rows, parent, normalization(parent, rows), True)
        self.assertEqual(summarize(rows, [b])["restored_rescues"], 1)
        self.assertEqual(b["pairs"].shape, (2, 2, 626))


class CollectionTests(unittest.TestCase):
    def test_assigned_late_reply_is_traced_and_checked(self):
        job = dict(variant=0, split="train", policy="s", continuation="digest", reply=36)
        calls = []

        def arena(turns, requests):
            calls.append(turns)
            if "audit" in requests[0]:
                moves = [
                    dict(ply=i, side="attack" if i % 2 else "defence", action=i)
                    for i in range(1, 73)
                ]
                return [{"audit": {"moves": {"candidate": moves}}}]
            self.assertEqual(requests[0]["counterplay"]["replacement"]["ply"], 72)
            return [{"counterplay": dict(ply=72, selected=72, eligible=False)}]

        self.assertEqual(run(job, arena)["status"], "no_options")
        for reply in (0, 321, True, 36.0):
            with self.assertRaises(ValueError):
                run(job | dict(reply=reply), arena)
        self.assertEqual(calls, [72, 72])

    def test_parent_order(self):
        row = decision(mix_action=decision()["stock"])
        _parent_first(row)
        self.assertEqual(row["played_index"], 1)
        self.assertEqual(row["stock_index"], 0)
        self.assertEqual(row["actions"][0], row["mix_action"])
        self.assertEqual(row["courses"], ["hold", None])
        self.assertEqual(row["y"], [0, 1])
        self.assertEqual(row["local"][0][0], 1.0)

    def test_no_fallback_to_earlier_replies(self):
        def arena(turns, requests):
            self.assertEqual(turns, 48)
            self.assertEqual(requests[0]["audit"]["candidate"], "s")
            return [{"audit": {"moves": {"candidate": []}}}]

        job = dict(variant=2, split="train", policy="s", continuation="digest")
        self.assertEqual(run(job, arena)["status"], "ended")
        with self.assertRaises(ValueError):
            run(job | dict(split="test"), arena)
        with self.assertRaises(ValueError):
            _paid(dict(payout={"stars": 1}, termination="repetition"))

    def test_prefix_stops_before_choice(self):
        moves = [dict(action=i, side=i % 2) for i in range(6)]
        h = _prefix(moves, 4)
        moves[3]["action"] = 10
        self.assertEqual(_prefix(moves, 4), h)
        moves[2]["action"] = 10
        self.assertNotEqual(_prefix(moves, 4), h)
