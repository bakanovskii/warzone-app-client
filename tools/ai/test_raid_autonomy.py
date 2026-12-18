import unittest
from collections import Counter

import numpy as np

if __package__:
    from .raid_autonomy import distill, gumbel_records, opponent_mix, paired_gate
else:
    from raid_autonomy import distill, gumbel_records, opponent_mix, paired_gate


class AutoTests(unittest.TestCase):
    def test_mix_is_reproducible_without_relying_on_file_order(self):
        families = [str(i) for i in range(20)]
        pools = {k: [k] for k in ("champion", "archive", "aggressive", "unusual", "imitation")}
        rows = opponent_mix(families, pools, seed=1)
        self.assertEqual(
            Counter(k for k, _ in rows),
            dict(champion=8, archive=5, aggressive=3, unusual=2, imitation=2),
        )
        self.assertEqual(rows, opponent_mix(families[::-1], pools, seed=1)[::-1])
        for bad in [families[:19], families[:1] * 20]:
            with self.assertRaises(ValueError):
                opponent_mix(bad, pools, seed=1)

    def test_conditional_targets_and_bad_roots(self):
        g = dict(
            actions=["a", "b"],
            legal=9,
            budget=24,
            inputs=[[0] * 105] * 2,
            source_indices=[2, 4],
            visits=[21, 3],
            selected_index=1,
            target=[0.2, 0.8],
        )
        frame = dict(reply=3, played="b", gumbel=g)
        game = dict(family="f", frames=[frame], split="train")
        ((_, _, p),) = gumbel_records([game], 24, split="train")
        np.testing.assert_array_equal(p, [0.2, 0.8])
        for change in (
            dict(visits=[22, 3]),
            dict(visits=[0, 24]),
            dict(selected_index=0),
            dict(source_indices=[0, 0]),
            dict(target=[0.1, 0.1]),
            dict(target=[float("nan"), 1]),
        ):
            with self.assertRaises(ValueError):
                gumbel_records(
                    [dict(game, frames=[dict(frame, gumbel=dict(g, **change))])], 24, split="train"
                )
        with self.assertRaises(ValueError):
            gumbel_records([game], 24, split="tune")
        with self.assertRaises(ValueError):
            distill({}, [("f", 0, 0)], [("f", 0, 0)], device="cpu")

    def test_native_student(self):
        checkpoint = dict(hidden=[dict(weights=[0.01] * 105, bias=0.1, output=0.1)])
        x = np.zeros((2, 105))
        x[0, 0] = 1
        data = [("train", x, [0.8, 0.2])]
        child, report = distill(checkpoint, data, [("tune", x, [0.8, 0.2])], device="cpu", steps=2)
        self.assertLess(report["after"]["nll"], report["before"]["nll"])
        self.assertNotEqual(child, checkpoint)

    def test_signed_gates_and_incomplete_rows(self):
        y = np.tile([[2, 0], [1, 0]], (240, 1, 1))

        def gate(y, attack=False):
            return paired_gate(y, attack=attack, attempts=8)["promote"]

        self.assertTrue(gate(y))
        self.assertFalse(gate(y, True))
        self.assertTrue(gate(y[:, :, ::-1], True))
        self.assertFalse(gate(y[:20]))
        y[0, 1, 1] = -1
        self.assertFalse(gate(y))
        y[:] = [2, 1]
        self.assertFalse(gate(y))
        y[:] = [0, 0]
        self.assertFalse(gate(y))
        y[:] = [0, 4]
        with self.assertRaises(ValueError):
            gate(y)
