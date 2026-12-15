import unittest

from raid_early_lines import opening_paths, second_pairs, split_frames
from raid_horizon import sample_frames


def frame(reply, action):
    return dict(
        reply=reply,
        attack="same",
        played=action,
        stock=0,
        legal=3,
        inputs=[0] * 135,
        policy_inputs=[action] + [0] * 104,
        attack_inputs=[action] + [0] * 128 + [1] + [0] * 5,
    )


def game(stars):
    return dict(
        stars=stars,
        stop="terminal" if stars is not None else "turn_limit",
        payout=dict(stars=stars) if stars is not None else None,
    )


def line(base=3, single=1, plan=0):
    _, stock = split_frames([frame(1, 1), frame(2, 0)], 1)
    _, override = split_frames([frame(1, 1), frame(2, 2)], 1)
    return "f", game(base), (stock, game(single)), (override, game(plan))


class EarlyLinesTests(unittest.TestCase):
    def test_seeded_openings_retain_each_first_step(self):
        paths = [["stock"] * 6 + [s] for s in ("teacher", "shot", "focus", "move")]
        proposed = opening_paths(paths, 8)
        self.assertEqual(opening_paths(paths, 8), proposed)
        self.assertEqual([p[:-1] for p in proposed], paths)
        self.assertEqual(len({p[-1] for p in proposed}), len(paths))
        for bad in ([], [["stock"] * 7 + ["shot"]], [["move", "focus"]], [["stock"]]):
            with self.assertRaises(ValueError):
                opening_paths(bad, 8)

    def test_prefix_and_early_termination(self):
        frames = [frame(1, 0), frame(2, 1)]
        first, second = split_frames(frames, 2)
        self.assertIsNone(second)
        self.assertEqual(first, sample_frames(frames, 7, fork=True)[0])
        frames[0]["played"] = 1
        with self.assertRaises(ValueError):
            split_frames(frames, 2)

    def test_only_second_action_receives_the_paired_label(self):
        out, counts, stats = second_pairs([line(), line(0, 0, 2)])
        self.assertEqual(stats["plans"], 2)
        self.assertEqual(stats["rescues_after_single_loss"], 1)
        self.assertEqual(stats["plan_throws"], 1)
        self.assertEqual(counts["win"], 2)
        for k in ("policy", "value"):
            self.assertEqual([(a[0], b[0]) for _, a, b in out[k]], [(2, 0), (0, 2)])

    def test_no_joint_credit_or_unofficial_labels(self):
        out, counts, stats = second_pairs([line(3, 0, 0), line(1, None, 0), line(1, 2, None)])
        self.assertFalse(any(out.values()))
        self.assertEqual(counts["ties"], 1)
        self.assertEqual(counts["unfinished"], 2)
        self.assertEqual(stats["plan_rescues"], 2)
        self.assertEqual(stats["rescues_after_single_loss"], 0)
        self.assertEqual(stats["plan_unresolved"], 1)

    def test_mismatch_and_duplicate_rejected(self):
        for bad in (dict(prefix="x"), dict(attack="other"), dict(played=0)):
            case = line()
            case[3][0].update(bad)
            with self.assertRaises(ValueError):
                second_pairs([case])


if __name__ == "__main__":
    unittest.main()
