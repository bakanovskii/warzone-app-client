"""Small deterministic games. No arena process, optimizer or training data."""

import asyncio
import hashlib
import unittest
from copy import deepcopy
from unittest.mock import patch

if __package__:
    from . import raid_continuations as lines
    from . import raid_plan_update as planner
else:
    import raid_continuations as lines
    import raid_plan_update as planner


def outcome(history, stars):
    return dict(
        stars=stars,
        stop="terminal" if stars is not None else "turn_limit",
        digest=hashlib.sha256(bytes(history)).hexdigest(),
    )


def game(learned=(), length=3, payout=None, tamper=None):
    """The attack responds to every prior command. Victory needs all interventions."""

    def run(steps):
        history = []
        path = []
        for i, step in enumerate(steps[:length]):
            stock = int(i in learned)
            command = stock
            if isinstance(step, dict):
                replay = step["replay"]
                if replay["stock"] != stock:
                    raise ValueError("Stale stock command")
                command = replay["action"]
            elif step == "puct":
                command = 1
            reply = list(history)
            history.append(command)
            menu = [
                dict(action=a, inputs=[i, a] + [0] * 159, logit=int(a == stock)) for a in range(3)
            ]
            frame = dict(
                reply=i + 1,
                attack=reply,
                after=list(history),
                played=command,
                stock=stock,
                legal=3,
                inputs=[i],
                policy_inputs=[command] + [0] * 104,
                attack_inputs=[command] + [0] * 128 + [1] + [0] * 5,
                plan=dict(offers=menu, baseline=1),
            )
            path.append(frame)
        if tamper:
            tamper(steps, path)
        stars = payout(history) if payout else 0 if all(history) else 2
        return outcome(history, stars), path

    return run


def tree(length=3, **options):
    nodes = []
    for depth in range(length + 1):
        steps = ["puct"] * depth
        result, path = game(length=length, **options)(steps + ["plan_trace"] * (length - depth))
        nodes.append(
            dict(
                parent=max(0, depth - 1),
                i=depth - 1,
                steps=steps,
                usable=True,
                result=result,
                path=path,
            )
        )
    return nodes


class AlternativeTests(unittest.TestCase):
    """A failed historical route must never supply a prefix for the new sibling."""

    def setUp(self):
        self.line = lines.extract("f", tree(), 3)["line"]
        self.line["pivots"] = [2]
        self.calls = []

    def replay(self, *, learned=(0,), hide=True, winning=2, bad=None):
        def run(steps):
            self.calls.append(steps)
            actual = [
                dict(replay=s["offer"]) if isinstance(s, dict) and "offer" in s else s
                for s in steps
            ]
            actual += ["stock"] * (3 - len(steps))
            result, path = game(learned, payout=lambda h: 0 if h[1] == winning else 2)(actual)
            for f in path:
                f["line_course"] = "tactical"
                for o in f["plan"]["offers"]:
                    o["inputs"][-7] = 1
                if f["stock"] != f["played"]:
                    f["line_offered"] = True
            if hide:
                path[1]["plan"]["offers"].pop(1)
            if bad and isinstance(steps[-1], dict) and "offer" in steps[-1]:
                bad(path)
            return result, path

        return run

    def test_outside_menu_uses_a_current_action_and_free_prefix(self):
        t = lines.probe("f", self.line, self.replay(), redirect=True)
        self.assertEqual(self.calls[1], ["stock", dict(offer=dict(stock=0, action=2))])
        self.assertEqual(t["redirect"]["prior_status"], "outside_menu")
        self.assertEqual((t["calls"], t["free"]["stars"], t["forced"]), (2, 2, [1]))
        (row,) = planner._frontiers({"f": t})
        self.assertTrue(row["redirected"])
        self.assertEqual(row["prefix"], [])
        self.assertEqual(len(planner.head_targets([row], [], {"f"})), 1)
        self.assertFalse(planner._demonstrated(row, dict(status="free_win", matched=3, forced=[])))
        forged = deepcopy(t)
        forged["redirect"]["reply"] += 1
        with self.assertRaisesRegex(ValueError, "Unbound"):
            planner._frontiers({"f": forged})

    def test_old_forced_line_does_not_leak_into_new_comparison(self):
        t = lines.probe("f", self.line, self.replay(hide=False), redirect=True)
        self.assertEqual(t["redirect"]["prior_status"], "suffix_failed")
        self.assertEqual(self.calls[-1], ["stock", dict(offer=dict(stock=0, action=2))])
        self.assertEqual(t["calls"], 4)
        self.assertEqual(len(t["evidence"]), 1)
        self.assertEqual(t["evidence"][0]["before"], t["free"])
        self.assertEqual(len(planner._frontiers({"f": t})), 1)

    def test_counterplay_and_changed_memory_use_current_board(self):
        for field, value, reason in [
            ("attack", [9], "different_response"),
            ("line_course", "garrison", "different_course"),
        ]:
            line = deepcopy(self.line)
            line["frames"][1][field] = value
            if field == "line_course":
                line["frames"][1].update(played=0, after=[1, 0])
            t = lines.probe("f", line, self.replay(), redirect=True)
            self.assertEqual(t["redirect"]["prior_status"], reason)
            self.assertEqual(t["status"], "verified")

    def test_no_retry_of_wins_successful_replays_or_exhausted_budget(self):
        for run, limit, status in [
            (self.replay(winning=0), 2, "free_win"),
            (self.replay(winning=1, hide=False), 2, "verified"),
            (self.replay(), 0, "outside_menu"),
        ]:
            t = lines.probe("f", self.line, run, redirect=True, max_forced=limit)
            self.assertEqual(t["status"], status)
            self.assertNotIn("redirect", t)

    def test_review_preserves_free_wins_and_never_credits_the_losing_action(self):
        for learned, exact, expected in [((0,), False, 2), ((0, 1, 2), True, 3)]:
            trial = lines.probe(
                "f",
                self.line,
                self.replay(learned=learned, winning=int(exact), hide=False),
                redirect=True,
                review=True,
            )
            self.assertEqual((trial["status"], trial["exact"]), ("free_win", exact))
            self.assertEqual((trial["calls"], trial["forced"], trial["evidence"]), (2, [], []))
            self.assertEqual(planner._frontiers({"f": trial}), [])
            self.assertEqual(trial["redirect"]["reply"], expected)
            if exact:
                # The third move has no effect on this game's outcome.
                self.assertEqual(planner.review_targets({"f": trial}, {"f"}), [])
                continue
            (pair,) = planner.review_targets({"f": trial}, {"f"})
            self.assertEqual((pair["better_stars"], pair["worse_stars"]), (0, 2))
            self.assertEqual(pair["policy_better"][0], 0)
            self.assertFalse(trial["comparison"]["prefer_forced"])
            with self.assertRaisesRegex(ValueError, "Unregistered"):
                planner.review_targets({"f": trial}, set())

    def test_review_binds_both_star_directions_to_actual_free_siblings(self):
        for a, b in [(2, 3), (3, 2), (2, 2), (2, None), (2, 0)]:

            def settle(steps, a=a, b=b):
                result, path = self.replay()(steps)
                return outcome(path[-1]["after"], b if isinstance(steps[-1], dict) else a), path

            trial = lines.probe("f", self.line, settle, redirect=True, review=True)
            rows = planner.review_targets({"f": trial}, {"f"})
            self.assertEqual(len(planner._frontiers({"f": trial})), int(b == 0))
            if b in (a, None, 0):
                self.assertEqual(rows, [])
                continue
            (pair,) = rows
            self.assertEqual((pair["better_stars"], pair["worse_stars"]), (2, 3))
            self.assertEqual(pair["policy_better"][0], 2 if a > b else 0)
            for key, value in [
                ("reply", 1),
                ("family", "g"),
                ("parent", 1),
                ("prefer_forced", a < b),
                ("stock_digest", "x" * 64),
                ("branch_digest", "y" * 64),
            ]:
                bad = deepcopy(trial)
                bad["comparison"][key] = value
                with self.assertRaisesRegex(ValueError, "review evidence"):
                    planner.review_targets({"f": bad}, {"f"})

    def test_review_respects_call_budget_and_requires_explicit_activation(self):
        with self.assertRaisesRegex(ValueError, "requires alternatives"):
            lines.probe("f", self.line, self.replay(), review=True)
        t = lines.probe(
            "f", self.line, self.replay(winning=0), redirect=True, review=True, max_forced=0
        )
        self.assertEqual(t["calls"], 1)
        self.assertNotIn("redirect", t)

    def test_curriculum_checks_the_free_result_and_releases_only_current_evidence(self):
        baseline = lines.probe("f", self.line, self.replay(), redirect=True)
        solved = lines.probe(
            "f", self.line, self.replay(learned=(0, 1, 2), winning=1, hide=False), redirect=True
        )
        self.assertTrue(solved["exact"])
        fresh = dict(free=outcome([0], 2), status="ordinary", frontier=None, exact=False)
        fitted = []

        def fit(step, parent, targets):
            fitted.append(targets)
            return dict(changed=True), step

        def check(step, proposal):
            return {"f": baseline if step == 1 else solved, "fresh": fresh}, str(proposal)

        _, step, _, history, retained, _ = planner.curriculum(
            0, {"fresh": fresh["free"]}, {"f": baseline}, {}, [], fit, check
        )
        self.assertEqual(step, 2)
        self.assertEqual(fitted, [[baseline["frontier"]]] * 2)
        self.assertEqual([s["alternative_checks"] for s in history], [1, 0])
        self.assertEqual([s["alternative_rescues"] for s in history], [1, 0])
        self.assertEqual([s["results"]["saved"] for s in history], [0, 1])
        self.assertEqual(retained, [])

    def test_no_credit_for_failed_or_unsettled_alternative(self):
        for stars in (1, 2, None):
            run = self.replay()

            def no_win(steps, play=run, value=stars):
                result, path = play(steps)
                if isinstance(steps[-1], dict):
                    result = outcome([1, 2, 0], value)
                return result, path

            t = lines.probe("f", self.line, no_win, redirect=True)
            self.assertEqual(t["redirect"]["after"]["stars"], stars)
            self.assertEqual(planner._frontiers({"f": t}), [])
            self.assertEqual(t["forced"], [])

    def test_reject_changed_prefix_wrong_action_and_forced_suffix(self):
        for tamper in [
            lambda p: p[0].update(line_course="garrison"),
            lambda p: p[1].update(played=1),
            lambda p: p[2].update(played=1),
        ]:
            with self.assertRaisesRegex(ValueError, "Different alternative"):
                lines.probe("f", self.line, self.replay(bad=tamper), redirect=True)


class Tests(unittest.TestCase):
    def setUp(self):
        self.data = lines.extract("f", tree(), 3)
        self.line = self.data["line"]

    def test_rounding_can_request_a_replay_but_never_supply_a_label(self):
        _, frames = game(length=1)(["plan_trace"])
        base = frames[0]
        for i, offer in enumerate(base["plan"]["offers"]):
            offer.update(source_index=i, prior=0.09458936016630434)
        other = dict(deepcopy(base), teacher_index=1, played=1)
        self.assertIs(lines.comparison_frame(base, other), base)
        other["plan"]["offers"][0]["prior"] = 0.09458936016630431
        with self.assertRaises(lines.PriorRoundingMismatch):
            lines.comparison_frame(base, other)
        for change in (
            dict(prior=0.094589360166304),
            dict(prior=float("nan")),
            dict(prior=None),
            dict(visits=8),
            dict(logit=1.0000000000000002),
            dict(source_index=7),
        ):
            bad = deepcopy(other)
            bad["plan"]["offers"][0].update(change)
            with self.subTest(change=change), self.assertRaises(ValueError) as caught:
                lines.comparison_frame(base, bad)
            self.assertNotIsInstance(caught.exception, lines.PriorRoundingMismatch)
        with self.assertRaisesRegex(ValueError, "Teacher action"):
            lines.comparison_frame(base, dict(other, teacher_index=2))

    def test_credit_requires_playable_suffix(self):
        self.assertEqual(self.line["pivots"], [0, 1, 2])
        self.assertEqual([x["reply"] for x in self.data["labels"]], [3])
        for learned, reply in [((), 3), ((2,), 2), ((1, 2), 1)]:
            p = lines.probe("f", self.line, game(learned))
            self.assertEqual(p["frontier"]["reply"], reply)
            self.assertEqual(p["frontier"]["prefix"], list(range(reply - 1)))
            self.assertEqual(p["free"]["stars"], 2)
            self.assertEqual(p["calls"], reply + 1)
            self.assertFalse(p["exact"])
            self.assertEqual(p["evidence"][-1]["after"]["stars"], 0)
        final = lines.probe("f", self.line, game(range(3)))
        self.assertEqual((final["calls"], final["status"], final["exact"]), (1, "free_win", True))
        self.assertIsNone(final["frontier"])

    def test_changed_solution_is_a_real_win(self):
        p = lines.probe("f", self.line, game(payout=lambda h: 0))
        self.assertEqual(p["status"], "free_win")
        self.assertFalse(p["exact"])
        self.assertFalse(p["forced"])

    def test_sign_reversal_and_missing_result(self):
        # The first move is harmful alone. Never credit or discourage it prematurely.
        data = lines.extract("f", tree(payout=lambda h: 0 if all(h) else 3 if h[0] else 1), 3)
        self.assertEqual([(t["reply"], t["worse_stars"]) for t in data["labels"]], [(3, 3)])
        p = lines.probe("f", self.line, game(payout=lambda h: 0 if all(h) else None))
        self.assertIsNone(p["frontier"])
        self.assertEqual(p["status"], "unsettled_comparator")
        p = lines.probe("f", self.line, game(payout=lambda h: None))
        self.assertEqual(p["status"], "suffix_failed")
        self.assertIsNone(p["frontier"])

    def test_new_response_or_changed_trajectory(self):
        p = lines.probe(
            "f", self.line, game(tamper=lambda steps, frames: frames[0].update(attack="new"))
        )
        self.assertEqual(p["status"], "different_response")
        self.assertIsNone(p["frontier"])

        def mismatch(steps, frames):
            if isinstance(steps[0], dict):
                frames[0]["after"] = [99]

        with self.assertRaisesRegex(ValueError, "divergence"):
            lines.probe("f", self.line, game(tamper=mismatch))

        def suffix(steps, frames):
            if isinstance(steps[0], dict):
                frames[2]["played"] = 1

        with self.assertRaisesRegex(ValueError, "Forced suffix"):
            lines.probe("f", self.line, game(tamper=suffix))

    def test_recheck_a_new_turn_with_and_without_a_prefix(self):
        line = dict(self.line, pivots=[0, 2])
        for learned, prefix in [((2,), [0]), ((0, 2), [])]:
            p = lines.probe("f", line, game(learned))
            self.assertEqual(p["status"], "verified")
            self.assertFalse(p["exact"])
            self.assertEqual(p["free"]["stars"], 2)
            self.assertEqual(p["forced"], prefix + [1])
            self.assertEqual(p["matched"], 3)
            t = p["frontier"]
            self.assertTrue(t["off_pivot"])
            self.assertEqual(t["prefix"], prefix)
            self.assertEqual(t["reply"], 2)
            self.assertEqual(t["stock_digest"], p["evidence"][-1]["before"]["digest"])
            self.assertEqual(t["branch_digest"], p["evidence"][-1]["after"]["digest"])
            self.assertEqual(planner._frontiers({"f": p}), [t])
            self.assertEqual(planner.score({"f": p["free"]}, {"f": p})["saved"], 0)
        p = lines.probe("f", line, game((0, 2), payout=lambda h: 0 if all(h) else None))
        self.assertEqual(p["status"], "unsettled_comparator")
        self.assertIsNone(p["frontier"])

    def test_check_changed_solution_even_if_the_suffix_differs(self):
        line = dict(self.line, pivots=[2])
        p = lines.probe("f", line, game((0,), payout=lambda h: 0 if h[1] else 3))
        self.assertTrue(p["frontier"]["off_pivot"])
        self.assertFalse(p["suffix_exact"])
        self.assertEqual(p["matched"], 2)
        self.assertEqual(p["free"]["stars"], 3)
        # A forced win is only a target. The following child chooses freely.
        solved = lines.probe("f", line, game((0, 1), payout=lambda h: 0 if h[1] else 3))
        self.assertTrue(planner._demonstrated(p["frontier"], solved))
        self.assertFalse(planner._demonstrated(p["frontier"], p))
        self.assertFalse(solved["exact"])
        self.assertEqual(solved["status"], "free_win")

    def test_no_credit_for_absent_move(self):
        def remove(steps, path):
            path[-1]["plan"]["offers"].pop(1)

        p = lines.probe("f", self.line, game(tamper=remove))
        self.assertEqual(p["status"], "outside_menu")
        self.assertIsNone(p["frontier"])
        self.assertEqual(
            lines.probe("f", self.line, game(), max_forced=1)["status"], "prefix_limit"
        )

    def test_rechecked_moves_require_native_options(self):
        line = dict(self.line, pivots=[2])

        def manipulate(change):
            def mutate(steps, frames):
                if isinstance(steps[1], dict):
                    # The native override carries no planner trace.
                    del frames[1]["plan"]
                else:
                    change(frames[1]["plan"]["offers"])

            return lines.probe("f", line, game((0, 2), tamper=mutate))

        self.assertEqual(manipulate(lambda _: None)["status"], "verified")
        for change in (
            lambda menu: menu.pop(1),
            lambda menu: menu[0].update(logit=-1),
            lambda menu: menu[2].update(action=1),
            lambda menu: menu[2].update(inputs=[1, 1 + 1e-10] + [0] * 159),
        ):
            result = manipulate(change)
            self.assertEqual(result["status"], "outside_menu")
            self.assertIsNone(result["frontier"])
        with self.assertRaisesRegex(ValueError, "indices"):
            manipulate(lambda menu: menu[1].update(source_index=7))

    def test_mismatched_comparator_rejected(self):
        p = lines.probe("f", self.line, game())
        with self.assertRaisesRegex(ValueError, "evidence"):
            planner._frontiers({"other": p})
        broken = deepcopy(p)
        broken["evidence"][-1]["before"] = p["free"]
        with self.assertRaisesRegex(ValueError, "evidence"):
            planner._frontiers({"f": broken})
        with self.assertRaisesRegex(ValueError, "unassisted"):
            planner._frontiers({"f": dict(p, status="free_win", frontier=None)})
        broken = deepcopy(p)
        broken["frontier"]["prefix"] = [0]
        with self.assertRaisesRegex(ValueError, "evidence"):
            planner._frontiers({"f": broken})

    def test_direct_and_hold(self):
        nodes = tree(length=1, payout=lambda h: 3 if h[0] else 0)
        del nodes[0]["path"][0]["attack_inputs"]
        data = lines.extract("f", nodes, 0)
        self.assertIsNone(data["line"])
        (t,) = data["labels"]
        self.assertFalse(t["prefer_forced"])
        self.assertEqual(t["positive"], 0)
        pair = lines.training_pair(t)
        self.assertIsNone(pair["value_better"])
        self.assertIsNone(pair["value_worse"])
        self.assertEqual(len(pair["policy_better"]), 105)

    def test_broken_prefix_rejected(self):
        nodes = tree()
        nodes[3]["path"][0]["stock"] = 4
        with self.assertRaisesRegex(ValueError, "history"):
            lines.extract("f", nodes, 3)
        nodes = tree()
        nodes[3]["steps"].append("puct")
        with self.assertRaisesRegex(ValueError, "forced command"):
            lines.extract("f", nodes, 3)

    def test_native_menus_only(self):
        (row,) = self.data["labels"]
        self.assertEqual(planner.examples([row, deepcopy(row)]), [row])
        for change in (
            dict(verified=False),
            dict(via_followup=True),
            dict(source="oracle"),
            dict(split="tune"),
            dict(split="valid"),
            dict(positive=2),
            dict(worse_stars=0),
            dict(stock_digest=row["branch_digest"]),
        ):
            with self.assertRaises(ValueError):
                planner.examples([dict(row, **change)])
        self.assertEqual(len(row["menu"]), 3)
        self.assertEqual(planner.weights([row, dict(row, family="g")]), [0.5, 0.5])
        self.assertEqual(planner.propose({}, [])[1]["reason"], "no_verified_comparison")

    def test_five_commands_and_five_free_suffixes(self):
        line = lines.extract("f", tree(length=5), 5)["line"]
        for stop in reversed(range(5)):
            probe = lines.probe("f", line, game(range(stop + 1, 5), length=5))
            self.assertEqual(probe["frontier"]["reply"], stop + 1)
            self.assertEqual(probe["free"]["stars"], 2)

    def test_choice_outside_the_pair_has_no_inferred_score(self):
        (row,) = self.data["labels"]
        counts = planner.menu_choices([row] * 4, [row["positive"], row["negative"], 2, 2])
        self.assertEqual(counts, dict(better=1, worse=1, outside_pair=2))
        for bad in ([-1], [True], [len(row["menu"])], [], [0, 1]):
            with self.assertRaises(ValueError):
                planner.menu_choices([row], bad)

    def test_curriculum_only_releases_proven_moves(self):
        batches = []

        def fake_update(step, parent, targets):
            self.assertEqual(parent, step - 1)
            batches.append(sorted(x["reply"] for x in targets))
            return {"changed": True}, step

        def evaluate(step, plan):
            self.assertEqual(step, plan)
            trial = lines.probe("f", self.line, game(range(3 - step, 3)))
            return {"f": trial}, str(step)

        best, _, checked, history, retained, _ = planner.curriculum(
            0,
            {"f": outcome([0, 0, 0], 2)},
            {},
            {"f": [0, 1, 2]},
            self.data["labels"],
            fake_update,
            evaluate,
        )
        self.assertEqual(batches, [[3], [2, 3], [1, 2, 3]])
        self.assertEqual(best, 3)
        self.assertTrue(checked["f"]["exact"])
        self.assertEqual([x["results"]["saved"] for x in history], [0, 0, 1])
        self.assertEqual(sorted(x["reply"] for x in retained), [1, 2])

    def test_histories_reach_both_heads_only_with_current_evidence(self):
        old = lines.probe("old", dict(self.line, pivots=[2]), game((2,)))
        direct = self.data["labels"]
        stale = dict(direct[0], family="old")
        base = {"f": outcome([0, 0, 0], 2)}
        batches = []

        def fit(step, source, targets):
            batches.append([(r["family"], r["reply"]) for r in targets])
            return {"changed": True}, step

        def check(step, plan):
            # The original archive needs two prompts, the first update removes
            # one of them but cannot claim a free victory until the second.
            older = lines.probe("old", dict(self.line, pivots=[2]), game(range(2 - step, 3)))
            fresh = lines.probe("f", self.line, game(range(3)))
            return {"old": older, "f": fresh}, str(step)

        _, best, _, history, eligible, retained = planner.curriculum(
            0, base, {"old": old}, {"f": [0, 1, 2]}, direct + [stale], fit, check
        )
        self.assertEqual(best, 2)
        self.assertEqual(history[0]["suffix_progress"], 1)
        self.assertEqual([x["solved"] for x in history], [1, 2])
        self.assertEqual(batches, [[("old", 2), ("f", 3)], [("old", 1), ("old", 2), ("f", 3)]])
        self.assertEqual(retained, 2)
        allowed = {"old", "f"}
        pairs = planner.head_targets(eligible, direct, allowed, fresh={"f"})
        self.assertEqual([r["family"] for r in pairs], ["old", "old", "f"])
        self.assertTrue(all(r["verified"] and len(r["policy_better"]) == 105 for r in pairs))
        with self.assertRaisesRegex(ValueError, "batch"):
            planner.head_targets(eligible, direct, {"f"}, fresh={"f"})
        with self.assertRaisesRegex(ValueError, "batch"):
            planner.head_targets(eligible, [stale], allowed, fresh={"f"})
        with self.assertRaisesRegex(ValueError, "batch"):
            planner.head_targets([stale], direct, allowed, fresh={"f"})

    def test_rechecked_target_supersedes_repeated_or_reversed_comparison(self):
        direct = self.data["labels"][0]
        t = lines.probe("f", self.line, game())["frontier"]
        conflict = dict(
            direct,
            positive=direct["negative"],
            negative=direct["positive"],
            x_better=direct["x_worse"],
            x_worse=direct["x_better"],
            stock_digest="c" * 64,
        )
        self.assertEqual(planner.examples([conflict, t, direct, t]), [t])
        self.assertEqual(
            planner.head_targets([t], [conflict, direct], {"f"}), [lines.training_pair(t)]
        )
        for prefix in ([1, 0], [1, 1], [2], [-1], [True]):
            with self.assertRaisesRegex(ValueError, "pupil"):
                planner.examples([dict(t, prefix=prefix)])

    def test_replay_preserves_current_examples_and_budget(self):
        t = lines.probe("f", self.line, game())["frontier"]
        bank = [dict(self.data["labels"][0], family=str(i)) for i in range(24)]
        bank.append(self.data["labels"][0])
        with patch.object(planner, "MAX_ROWS", 4), patch.object(planner, "MAX_OFFERS", 9):
            rows = planner._batch([t], bank, {"f"}, {})
        self.assertEqual([r["family"] for r in rows], ["f", "23"])
        rows = planner._batch([t], bank, {"f"}, {})
        mass = planner.weights(rows)
        self.assertAlmostEqual(sum(mass), 1.0)
        self.assertAlmostEqual(mass[0], 0.5)

    def test_dropped_labels_cannot_reappear_without_a_recheck(self):
        old = lines.probe("f", self.line, game((2,)))
        base = {"other": outcome([0], 2)}

        def check(step, plan):
            # An unrelated win drops the old proof on pass 1. A separate
            # active target keeps the curriculum running until pass 2.
            solved = lines.probe(
                "f", self.line, game(range(3) if step == 2 else (), payout=lambda h: 0)
            )
            extra = lines.probe("other", self.line, game(range(3) if step == 2 else ()))
            return {"f": solved, "other": extra}, str(step)

        _, _, _, _, rows, _ = planner.curriculum(
            0,
            base,
            {"f": old},
            {"other": [0, 1, 2]},
            [],
            lambda step, source, targets: ({"changed": True}, step),
            check,
        )
        self.assertEqual([r["family"] for r in rows], ["other"])

    def test_protect_previously_won_positions(self):
        base = {"a": {"stars": 2}, "b": {"stars": 0}}
        for b in (3, None):
            r = planner.score(base, {"a": {"free": {"stars": 0}}, "b": {"free": {"stars": b}}})
            self.assertFalse(r["eligible"])
        with self.assertRaises(ValueError):
            planner.score(base, {"a": {"free": {"stars": 0}}})
        with self.assertRaisesRegex(ValueError, "Free rollout"):
            lines.probe("f", self.line, lambda _: game()(["puct"] * 3))


class AsyncTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        data = lines.extract("f", tree(), 3)
        self.line = data["line"]
        self.args = (0, {"f": outcome([0, 0, 0], 2)}, {}, {"f": [0, 1, 2]}, data["labels"])

    async def test_async_matches_sync_and_yields_during_rechecks(self):
        def fit(step, source, targets):
            return {"changed": True, "labels": [r["reply"] for r in targets]}, source + 1

        def evaluate(step, plan):
            return {"f": lines.probe("f", self.line, game(range(3 - step, 3)))}, str(plan)

        waiting, release = asyncio.Event(), asyncio.Event()

        async def fit_async(*args):
            await asyncio.sleep(0)
            return fit(*args)

        async def check_async(*args):
            waiting.set()
            await release.wait()
            return evaluate(*args)

        expected = planner.curriculum(*self.args, fit, evaluate)
        task = asyncio.create_task(planner.curriculum_async(*self.args, fit_async, check_async))
        await asyncio.wait_for(waiting.wait(), timeout=2)
        self.assertFalse(task.done())
        release.set()
        self.assertEqual(await task, expected)

    async def test_no_proposal_skips_check_and_cancel_propagates(self):
        async def unchanged(step, original, targets):
            return {"changed": False}, original

        async def cancel(*args):
            raise asyncio.CancelledError

        result = await planner.curriculum_async(*self.args, unchanged, cancel)
        self.assertEqual(result[1], 0)
        with self.assertRaises(asyncio.CancelledError):
            await planner.curriculum_async(*self.args, cancel, cancel)


if __name__ == "__main__":
    unittest.main()
