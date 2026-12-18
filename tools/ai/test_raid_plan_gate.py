import copy
import hashlib
import unittest

if __package__:
    from .raid_plan_gate import select
else:
    from raid_plan_gate import select


def digest(s):
    return hashlib.sha256(s.encode()).hexdigest()


def game(value):
    return dict(
        stop="turn_limit" if value is None else "terminal", stars=value, digest=digest(str(value))
    )


def panel(n=210):
    attacks = {k: digest(k) for k in ("G5", "G8")}
    models = {k: digest(k) for k in ("base", "stable", "wide")}
    layouts = {str(i): digest(str(i)) for i in range(n)}
    roster = dict(
        layouts=layouts, attacks=attacks, defences=models, simulations=dict.fromkeys(models, 24)
    )
    rows = [
        dict(
            family=f,
            start=start,
            attack=a,
            actor=attacker,
            defences=models,
            split="valid",
            matches=dict(base=game(1), stable=game(0), wide=game(1)),
        )
        for f, start in layouts.items()
        for a, attacker in attacks.items()
    ]
    return rows, roster


class PlanGateTests(unittest.TestCase):
    def test_strong_arm_with_equal_budgets(self):
        rows, roster = panel()
        result = select(rows, roster)
        self.assertTrue(result["recommend"])
        self.assertEqual(result["selected"], "stable")
        self.assertEqual(result["one_sided_alpha"], 0.0125)
        self.assertEqual(result, select(reversed(rows), roster))

    def test_removes_incomplete_families_for_every_candidate(self):
        rows, roster = panel()
        rows[0]["matches"]["wide"] = game(None)
        rows[1]["matches"]["stable"] = game(3)
        result = select(rows, roster)
        self.assertEqual(result["maps"], 209)
        self.assertEqual(result["stats"]["stable"]["delta_win"], 1.0)
        self.assertEqual(result["stats"]["stable"]["worst_win"], 419)

    def test_small_tournament_or_few_flips_cannot_win(self):
        rows, roster = panel(55)
        self.assertFalse(select(rows, roster)["recommend"])
        rows, roster = panel()
        for row in rows[38:]:
            row["matches"]["stable"] = game(1)
        self.assertFalse(select(rows, roster)["recommend"])
        self.assertEqual(select(*panel(), draws=100)["selected"], "base")

    def test_wins_at_cost_of_more_stars_are_rejected(self):
        rows, roster = panel()
        for row in rows[200:]:
            row["matches"]["stable"] = game(3)
        result = select(rows, roster)
        self.assertGreater(result["stats"]["stable"]["lower_win"], 0)
        self.assertLess(result["stats"]["stable"]["saved"], 0)
        self.assertFalse(result["recommend"])

    def test_unsafe_stops_or_opponent_regression(self):
        rows, roster = panel()
        for row in rows:
            if row["attack"] == "G8":
                row["matches"]["stable"] = game(1)
        rows[1]["matches"]["stable"] = game(2)
        report = select(rows, roster)
        self.assertFalse(report["recommend"])
        self.assertGreater(report["stats"]["stable"]["lower_saved"], 0)
        rows[1]["matches"]["stable"] = game(None)
        report = select(rows, roster)
        self.assertFalse(report["recommend"])
        self.assertIn(
            "More unsettled games against a frozen opponent", report["stats"]["stable"]["reasons"]
        )

    def test_distinct_geometry_equal_opponents_and_holdout(self):
        rows, roster = panel(3)
        with self.assertRaises(ValueError):
            select(rows, roster, excluded={"2"})
        for bad in (rows[1:], rows + [rows[0]]):
            with self.assertRaises(ValueError):
                select(bad, roster)
        for key, value in [
            ("start", digest("other")),
            ("actor", digest("other")),
            ("split", "tune"),
            ("matches", {}),
            ("defences", {}),
        ]:
            with self.assertRaises(ValueError):
                select([dict(rows[0], **{key: value})] + rows[1:], roster)
        for axis, name, value in [
            ("simulations", "stable", 48),
            ("layouts", "0", digest("1")),
            ("attacks", "G5", digest("G8")),
        ]:
            broken = copy.deepcopy(roster)
            broken[axis][name] = value
            with self.assertRaises(ValueError):
                select(rows, broken)
        rows[0]["matches"]["base"]["settled_at_stop"] = True
        with self.assertRaises(ValueError):
            select(rows, roster)
