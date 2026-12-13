import unittest

from prepare_raid_choices import merge_decisions


def example(**changes):
    return (
        dict(
            family="map",
            placement="original",
            attack="a",
            split="train",
            reply=2,
            actions=["hold", {"move": {"actor": 1, "cell": [2, 1]}}],
            stock={"move": {"cell": [2, 1], "actor": 1}},
            x=[[0.0] * 135, [0.0] * 135],
            history=[0.0] * 16,
            terminal=[None, None],
            y=[1, None],
        )
        | changes
    )


class ChoiceTests(unittest.TestCase):
    def test_local_features_follow_the_command_order(self):
        block = [[0.0] * 56, [1.0] * 56]
        row = example(local=block)
        self.assertEqual(merge_decisions([row, row])[0]["local"], block)
        for bad in (None, block[::-1], block[:1], [[0] * 55] * 2, [[float("nan")] * 56] * 2):
            with self.assertRaisesRegex(ValueError, "local"):
                merge_decisions([row, example(local=bad)])

    def test_equal_features_do_not_identify_a_command(self):
        first = example()
        (merged,) = merge_decisions([first, example(y=[None, 0]), first])
        self.assertEqual(merged["stock_index"], 1)
        self.assertEqual(merged["y"], [1, 0])
        self.assertEqual(first["y"], [1, None])

    def test_keep_opponents_and_turns_separate(self):
        self.assertEqual(
            len(merge_decisions([example(), example(attack="b"), example(reply=3)])), 3
        )
        self.assertEqual(merge_decisions([example(terminal=[None, 2])])[0]["y"], [1, 2])

    def test_reject_different_continuations_even_when_labels_agree(self):
        first = example(continuation="parent", budget_before=2, already_conceded=1)
        for changes in (
            dict(continuation="student"),
            dict(budget_before=1),
            dict(already_conceded=0),
        ):
            with self.assertRaisesRegex(ValueError, "Different"):
                merge_decisions([first, first | changes])

    def test_reject_inconsistent_decisions(self):
        for row in (
            example(y=[0, None]),
            example(y=[1, True]),
            example(y=[1]),
            example(terminal=[0, None]),
            example(history=[1.0] * 16),
            example(stock_index=0),
            example(stock="finish"),
            example(actions=["hold", "hold"]),
            example(split="valid", attack="b"),
        ):
            with self.assertRaises(ValueError):
                merge_decisions([example(), row])
