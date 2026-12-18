import unittest

if __package__:
    from .raid_switch_feedback import collect_switch, needs_localization, switch_example
else:
    from raid_switch_feedback import collect_switch, needs_localization, switch_example


def branch(count, stars, digest):
    return dict(
        count=count, digest=digest, result=dict(termination="terminal", payout=dict(stars=stars))
    )


def record():
    fork = dict(reply=3, attacks=[1, 2, 3], prefix="root", teacher="b", student="a")
    return dict(
        actors={"g5": "p", "g8": "q"},
        first=dict(fork=fork, runs=[branch(2, 0, "f"), branch(3, 3, "g")]),
        second=dict(fork=dict(fork), runs=[branch(2, 0, "h"), branch(3, 1, "i")]),
        offers=[dict(action=a, logit=v, inputs=[v] * 161) for a, v in [("a", 2), ("b", 1)]],
    )


class SwitchTests(unittest.TestCase):
    def pair(self, d, split="train"):
        return switch_example("map", 2, d, discovery="p", witness="q", split=split)

    def test_schedule_full_disagreement_even_if_first_move_ties(self):
        old = dict(stars=0, stop="terminal")
        trial = dict(base=old, single=old, child=dict(stars=2, stop="terminal"))
        self.assertTrue(needs_localization(trial))
        trial["child"] = dict(stop="turn_limit", stars=None)
        self.assertFalse(needs_localization(trial))

    def test_collect_checks_original_endpoints_before_second_attack(self):
        calls = []

        def query(actor, turns, **opts):
            calls.append((actor, turns, opts["audit"]["switch_boundary"]))
            return dict(audit=dict(runs=[branch(0, 0, "a"), branch(4, 2, "b")]))

        old = dict(stars=0, stop="terminal", digest="a")
        original = dict(actor="p", base=old, single=old, child=old)

        def run():
            return collect_switch(
                query,
                original,
                discovery="p",
                witness="q",
                teacher="parent",
                student="new",
                turns=8,
            )

        self.assertIsNone(run())
        self.assertFalse(calls)
        original["child"] = dict(stars=2, stop="terminal", digest="b")
        self.assertNotIn("second", run())
        self.assertEqual(calls, [("p", 8, [])])
        original["child"]["digest"] = "wrong"
        with self.assertRaises(ValueError):
            run()
        original["actor"] = "q"
        with self.assertRaises(ValueError):
            run()

    def test_student_preference_both_directions(self):
        d = record()
        ex, kind = self.pair(d)
        self.assertEqual((ex["positive"], ex["negative"], kind), (1, 0, "rescue"))
        for k in ("first", "second"):
            d[k]["runs"] = [branch(2, 1, k + "a"), branch(3, 0, k + "b")]
        ex, kind = self.pair(d)
        self.assertEqual((ex["positive"], ex["negative"], kind), (0, 1, "hold"))

    def test_no_memory_only_or_censored_credit(self):
        d = record()
        del d["first"]["fork"]
        d["first"]["memory_only"] = True
        self.assertEqual(self.pair(d), (None, "memory_only"))
        d = record()
        d["second"]["runs"][1]["result"] = dict(termination="turn_limit", payout=None)
        self.assertEqual(self.pair(d), (None, "missing"))

    def test_common_prefix_and_adjacent_counts_required(self):
        for change in ("prefix", "count", "actor", "payout"):
            d = record()
            z = d["second"]
            if change == "prefix":
                z["fork"]["prefix"] = "other"
            elif change == "count":
                z["runs"][0]["count"] = 1
            elif change == "actor":
                d["actors"]["g8"] = "p"
            else:
                z["runs"][0]["result"]["settled_at_stop"] = "turn_limit"
            with self.assertRaises(ValueError):
                self.pair(d)

    def test_stale_witness_and_holdout_not_used(self):
        d = record()
        d["second"]["runs"] = d["first"]["runs"]
        self.assertEqual(self.pair(d), (None, "identical"))
        with self.assertRaises(ValueError):
            self.pair(record(), "valid")
