import unittest

from raid_lineage import confirmation, continue_attack, opponents


class LineageTests(unittest.TestCase):
    def test_follow_up(self):
        r = dict(
            recommend=False,
            primary=dict(coverage=0.94, families=51, improvement_win=0.03, improvement_stars=-0.12),
            all_scheduled=dict(missing=dict(new=1, parent=1), scenarios=116),
        )
        self.assertFalse(continue_attack(r))
        self.assertFalse(continue_attack(r, experimental=True))
        r["primary"]["improvement_stars"] = 0.01
        self.assertTrue(continue_attack(r))
        self.assertTrue(continue_attack(r, experimental=True))
        self.assertFalse(r["recommend"])
        r["all_scheduled"]["missing"]["new"] = 5
        self.assertFalse(continue_attack(r))

    def test_roster(self):
        self.assertEqual(
            opponents(2, "x", "y", "x", "z", ["x", "a", "a", "b"]),
            dict(actor="x", anchor="y", challenger="z", rival="b"),
        )
        self.assertEqual(
            opponents(1, "x", "y", "z", "x", ["z"]), dict(actor="x", anchor="y", champion="z")
        )

    def test_confirm(self):
        a = dict(recommend=True, reasons=[])
        b = dict(recommend=False, reasons=["stars"])
        first = dict(attack=b, defence=a)
        with self.assertRaises(ValueError):
            confirmation(first, first, [1], [1])
        result = confirmation(first, dict(attack=a, defence=b), [1], [2])
        self.assertFalse(result["attack"]["recommend"])
        self.assertFalse(result["defence"]["recommend"])
        self.assertTrue(first["defence"]["recommend"])
        self.assertTrue(confirmation(first, first, [1], [2])["defence"]["recommend"])


class StudentTests(unittest.TestCase):
    def test_inheritance(self):
        from raid_lineage import student_source

        row = dict(
            recommend=False,
            primary=dict(families=50, coverage=0.96, improvement_win=0.04, improvement_stars=-0.12),
            all_scheduled=dict(missing=dict(parent=2, new=2)),
        )
        self.assertEqual(student_source("attack", row, changed=True), "learner")
        self.assertEqual(student_source("defence", row, changed=False), "learner")
        row["primary"]["improvement_stars"] = 0.04
        self.assertEqual(student_source("attack", row, changed=True), "candidate")
        self.assertEqual(student_source("defence", row, changed=True, rollback=True), "champion")
        row["confirmation"] = {"recommend": False}
        self.assertEqual(student_source("defence", row, changed=True), "learner")

    def test_crossed(self):
        from raid_lineage import select_actor

        parent = [0, 1, 1, 3] * 6
        scores = dict(actor=parent, challenger=[1, 1, 1, 2] * 6, rival=[0, 1, 2, 3] * 6)
        self.assertEqual(select_actor(scores)["selected"], "rival")
        scores["rival"][0] = None
        self.assertEqual(select_actor(scores)["selected"], "actor")
        with self.assertRaises(ValueError):
            select_actor(dict(actor=parent, bad=[False] * 24))
        self.assertEqual(select_actor(dict(actor=[0], other=[3]))["selected"], "actor")

    def test_sparring_does_not_duplicate_selected_opponents(self):
        from raid_lineage import sparring_actor

        actors = {k: dict(identity=k) for k in ("a", "b", "c")}
        panel = dict(
            actors=actors,
            metrics={
                k: dict(wins=w, stars=w, missing=0)
                for k, w in zip(actors, (12, 10, 9), strict=True)
            },
        )
        assigned = {"actor": "a", "anchor": "b"}
        self.assertEqual(sparring_actor(panel, assigned), actors["c"])
        self.assertIsNone(sparring_actor(panel, dict(assigned, challenger="f")))
        self.assertIsNone(sparring_actor(panel, dict(assigned, rival="c")))
