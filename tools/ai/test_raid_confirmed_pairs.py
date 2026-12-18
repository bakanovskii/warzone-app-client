import unittest

if __package__:
    from .raid_defence_pairs import confirmed_menu, confirmed_objective
else:
    from raid_defence_pairs import confirmed_menu, confirmed_objective


def sample(stars):
    if stars is None:
        return dict(stop="turn_limit", payout=None, stars=None)
    return dict(stop="terminal", payout=dict(stars=stars), stars=stars)


def classify(*outcomes):
    return confirmed_objective(
        [
            (str(i), dict(sample(a), digest=f"{i}-a"), dict(sample(b), digest=f"{i}-b"))
            for i, (a, b) in enumerate(outcomes)
        ]
    )


class ConfirmedPairTests(unittest.TestCase):
    def test_require_second_witness(self):
        self.assertEqual(classify((1, 0), (2, 0), (0, 0)), "rescue")
        self.assertEqual(classify((0, 2), (0, 1)), "hold")
        self.assertEqual(classify((3, 1), (2, 1)), "stars")
        self.assertEqual(classify((1, 3), (2, 3)), "stars")
        self.assertEqual(classify((1, 0), (2, 1)), "unconfirmed")
        self.assertEqual(classify((1, 0), (1, 0), (0, 1)), "conflict")
        self.assertEqual(classify((1, 0), (1, None)), "missing")

    def test_no_self_confirmation(self):
        with self.assertRaises(ValueError):
            classify((0, 1))
        with self.assertRaises(ValueError):
            confirmed_objective([("same", sample(0), sample(1))] * 2)

    def test_decisive_witness_must_itself_have_a_new_continuation(self):
        def trial(actor, path, a, b):
            return actor, dict(sample(a), digest=path + "-a"), dict(sample(b), digest=path + "-b")

        for outcome, label in [((1, 0), "rescue"), ((0, 2), "hold"), ((3, 1), "stars")]:
            discovery = trial("one", "x", *outcome)
            duplicate = trial("two", "x", *outcome)
            tie = trial("three", "y", 1, 1)
            witness = trial("three", "y", *outcome)
            self.assertEqual(confirmed_objective([discovery, duplicate]), "identical")
            self.assertEqual(confirmed_objective([discovery, duplicate, tie]), "unconfirmed")
            self.assertEqual(confirmed_objective([discovery, duplicate, witness]), label)
        with self.assertRaises(ValueError):
            confirmed_objective([("one", sample(1), sample(0)), ("two", sample(1), sample(0))])


def frame(idx):
    return dict(
        prefix="p",
        reply=1,
        attack="attack",
        inputs=[1],
        stock=0,
        legal=4,
        played=idx,
        policy_inputs=[float(idx)] + [0.0] * 104,
        after=idx,
    )


def trials(a, b):
    return [
        (k, dict(sample(a), digest=k + "s"), dict(sample(b), digest=k + "a")) for k in ("a", "b")
    ]


class ConfirmedMenuTests(unittest.TestCase):
    def test_rescue_outranks_a_smaller_loss_regardless_of_order(self):
        win = frame(1), trials(3, 0)
        fewer = frame(2), trials(3, 1)
        for choices in ([win, fewer], [fewer, win]):
            (_, x, counts, _), kind = confirmed_menu("a", frame(0), choices)
            self.assertEqual(kind, "rescue")
            self.assertEqual(dict(zip(x[:, 0], counts, strict=True)), {0: 1, 1: 81, 2: 9})
        self.assertEqual(confirmed_menu("a", frame(0), [win])[0][2].tolist(), [1, 9])
        with self.assertRaises(ValueError):
            confirmed_menu("a", frame(0), [win, (frame(2), trials(2, 1))])

    def test_multiple_independent_alternatives_and_duplicates(self):
        one = frame(1), trials(1, 0)
        two = frame(2), trials(1, 2)
        (family, inputs, counts, inclusion), kind = confirmed_menu("a", frame(0), [one, two, one])
        self.assertEqual((family, kind, inclusion), ("a", "rescue", 1.0))
        self.assertEqual(counts.tolist(), [9, 81, 1])
        self.assertEqual(inputs[:, 0].tolist(), [0.0, 1.0, 2.0])
        self.assertIsNone(confirmed_menu("a", frame(0), [(frame(1), trials(2, 2))]))

    def test_mismatch_and_alias(self):
        stock = frame(0)
        for bad in (
            dict(frame(1), prefix="y"),
            dict(frame(1), policy_inputs=stock["policy_inputs"]),
            frame(0),
        ):
            with self.assertRaises(ValueError):
                confirmed_menu("a", stock, [(bad, trials(1, 0))])
        with self.assertRaises(ValueError):
            confirmed_menu("a", stock, [(frame(1), trials(1, 0)), (frame(1), trials(1, 2))])
