import unittest

from raid_progress import paired_step, training_choice, tuning_choice


def report(win=0.01, stars=0.03):
    return dict(
        recommend=False,
        primary=dict(families=50, coverage=0.95, improvement_win=win, improvement_stars=stars),
        all_scheduled=dict(missing=dict(parent=0, new=0)),
    )


class ProgressTests(unittest.TestCase):
    def test_noop_preserves_learner(self):
        old = report(-0.05, -0.13)
        old["primary"]["improvement_win_ci95"] = [-0.1, -0.01]
        self.assertEqual(training_choice(old, None, changed=False)[0], "learner")
        self.assertEqual(training_choice(old, None, changed=False, rollback=True)[0], "champion")

    def test_need_parent_even_when_champion_is_weaker(self):
        self.assertEqual(training_choice(report(0.09), report(-0.02), changed=True)[0], "learner")
        self.assertEqual(training_choice(report(-0.01), report(), changed=True)[0], "candidate")
        with self.assertRaises(ValueError):
            training_choice(report(), None, changed=True)
        with self.assertRaises(ValueError):
            training_choice(dict(recommend=True), None, changed=True)

    def test_missing_results_and_failure(self):
        d = report()
        d["all_scheduled"].update(
            missing=dict(parent=0, new=1),
            missing_sensitivity=dict(
                total_improvement_stars_bounds=[-1, 2], total_improvement_win_bounds=[1, 2]
            ),
        )
        self.assertEqual(training_choice(report(), d, changed=True)[0], "candidate")
        d["all_scheduled"]["missing_sensitivity"]["total_improvement_win_bounds"] = [0, 1]
        self.assertEqual(training_choice(report(), d, changed=True)[0], "learner")
        self.assertEqual(
            training_choice(
                dict(report(), confirmation=dict(recommend=False)), report(), changed=True
            )[0],
            "learner",
        )

    def test_missing_games_on_parent_or_both_arms(self):
        for parent, new in ((4, 4), (1, 0), (0, 1)):
            with self.subTest(parent=parent, new=new):
                direct = report(win=0, stars=8 / 104)
                bounds = dict(
                    total_improvement_win_bounds=[-5, 3],
                    total_improvement_stars_bounds=[-5, 19],
                )
                direct["all_scheduled"].update(
                    missing=dict(parent=parent, new=new), missing_sensitivity=bounds
                )
                choice, reason = training_choice(report(), direct, changed=True)
                self.assertEqual(choice, "learner")
                self.assertIn("unresolved", reason)
                bounds["total_improvement_stars_bounds"] = [2, 8]
                self.assertEqual(training_choice(report(), direct, changed=True)[0], "candidate")

    def test_partial_tuning_control(self):
        rows = [dict(parent=[1, 3], value=[0, 2], policy=[0, 3]) for _ in range(25)]
        self.assertEqual(tuning_choice(rows)["selected"], "value")
        rows[0] = dict(rows[0], value=[None, 2])
        self.assertEqual(tuning_choice(rows)["selected"], "policy")
        self.assertEqual(tuning_choice(rows[:7])["selected"], "parent")
        with self.assertRaises(ValueError):
            tuning_choice([*rows, dict(parent=[0, 1])])

    def test_matched_identities(self):
        args = dict(
            layouts={"f": "a" * 64},
            before="b" * 64,
            after="c" * 64,
            opponents=dict(anchor="d" * 64),
            seed=1,
        )

        def row(d, s):
            return dict(
                family="f",
                attack_sha256="d" * 64,
                defence_sha256=d * 64,
                layout_digest="a" * 64,
                start_digest="e" * 64,
                outcome=dict(
                    stop="terminal",
                    payout=dict(stars=s, honor=0),
                    stars=s,
                    hq=False,
                    plies=3,
                    digest=d,
                ),
            )

        data = [row("b", 1), row("c", 0), row("f", 0)]
        self.assertEqual(paired_step("defence", data, **args)["primary"]["improvement_win"], 1)
        attack = [
            dict(r, attack_sha256=r["defence_sha256"], defence_sha256=r["attack_sha256"])
            for r in data
        ]
        self.assertEqual(paired_step("attack", attack, **args)["primary"]["improvement_win"], -1)
        for records in [
            data[:1],
            data + [data[0]],
            [data[0], dict(data[1], start_digest="f" * 64)],
        ]:
            with self.assertRaises(ValueError):
                paired_step("defence", records, **args)
