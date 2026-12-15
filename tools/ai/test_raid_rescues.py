import unittest

from mine_raid_rescues import rescue_groups
from test_raid_choices import example


def menu(**overrides):
    return (
        example(
            local=[[0.0] * 56, [1.0] * 56],
            y=[0, 2],
            stops=["terminal", "terminal"],
            prefix="prefix",
            start_digest="start",
            attack_sha256="attack",
            match_parent="parent",
            layout_digest="layout",
            continuation="fixed",
            courses=[None, "hold"],
            mix_action="hold",
            played_index=1,
            budget_before=2,
            already_conceded=0,
        )
        | overrides
    )


class RescueTests(unittest.TestCase):
    def test_compare_to_executed_action_and_keep_all_winning_commands(self):
        m = menu()
        for field in ("actions", "courses", "x", "local", "y", "stops", "terminal"):
            m[field].append(m[field][0])
        m["actions"][2] = "fire"
        (result,) = rescue_groups([m])
        self.assertEqual(result["winning_indices"], [0, 2])
        self.assertFalse(list(rescue_groups([menu(played_index=0)])))

    def test_shared_win_requires_settlements_for_every_opponent(self):
        first = menu()
        other = menu(attack="b", attack_sha256="second", y=[0, 0])
        (result,) = rescue_groups([first, other], min_opponents=2)
        self.assertEqual(result["winning_indices"], [0])
        for bad in (
            dict(y=[2, 0]),
            dict(y=[None, 1], stops=["repetition", "terminal"]),
            dict(y=[0, None], stops=["terminal", "turn_limit"]),
        ):
            self.assertFalse(list(rescue_groups([first, other | bad])))

    def test_no_matching_by_features_or_map_alone(self):
        for key in ("prefix", "start_digest", "continuation", "match_parent"):
            self.assertFalse(list(rescue_groups([menu(), menu(**{key: "other"})], min_opponents=2)))
        with self.assertRaisesRegex(ValueError, "Inconsistent"):
            list(rescue_groups([menu(), menu(attack_sha256="other", played_index=0)]))

    def test_include_legacy_zero_after_army_loss_unless_restricted(self):
        m = menu(already_conceded=1)
        self.assertFalse(list(rescue_groups([m], before_first_star=True)))
        self.assertEqual(len(list(rescue_groups([m]))), 1)

    def test_fail_closed_on_invalid_training_data(self):
        for bad in (
            dict(split="valid"),
            dict(split="test"),
            dict(settled_at_stop=True),
            dict(settled_at_stop=0),
            dict(stops=["unplayed", "terminal"]),
            dict(terminal=[1, None]),
            dict(played_index=-1),
            dict(attack_sha256=""),
        ):
            with self.assertRaises(ValueError):
                list(rescue_groups([menu(**bad)]))
        with self.assertRaisesRegex(ValueError, "repeated"):
            list(rescue_groups([menu(), menu(attack="new_alias")]))


if __name__ == "__main__":
    unittest.main()
