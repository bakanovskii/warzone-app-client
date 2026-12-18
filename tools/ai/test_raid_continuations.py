"""Small deterministic games. No arena process, optimizer or training data."""

import hashlib
import unittest
from copy import deepcopy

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


class Tests(unittest.TestCase):
    def setUp(self):
        self.data = lines.extract("f", tree(), 3)
        self.line = self.data["line"]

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

    def test_no_credit_for_drift_or_absent_move(self):
        line = dict(self.line, pivots=[0, 2])
        p = lines.probe("f", line, game((2,)))
        self.assertEqual(p["status"], "prefix_drift")
        self.assertIsNone(p["frontier"])

        def remove(steps, path):
            path[-1]["plan"]["offers"].pop(1)

        p = lines.probe("f", self.line, game(tamper=remove))
        self.assertEqual(p["status"], "outside_menu")
        self.assertIsNone(p["frontier"])
        self.assertEqual(
            lines.probe("f", self.line, game(), max_forced=1)["status"], "prefix_limit"
        )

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

    def test_protect_previously_won_positions(self):
        base = {"a": {"stars": 2}, "b": {"stars": 0}}
        for b in (3, None):
            r = planner.score(base, {"a": {"free": {"stars": 0}}, "b": {"free": {"stars": b}}})
            self.assertFalse(r["eligible"])
        with self.assertRaises(ValueError):
            planner.score(base, {"a": {"free": {"stars": 0}}})
        with self.assertRaisesRegex(ValueError, "Free rollout"):
            lines.probe("f", self.line, lambda _: game()(["puct"] * 3))


if __name__ == "__main__":
    unittest.main()
