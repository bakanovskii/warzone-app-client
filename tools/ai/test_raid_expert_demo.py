"""Desktop deployment, maneuver and native order audit regressions."""

import io
import json
import unittest

if __package__:
    from .raid_expert_demo import _attach, review
else:
    from raid_expert_demo import _attach, review


def examples():
    unit = dict(uid="player_1", id=2009, x=64, y=62, own=True)
    target = dict(uid="lab-1", id=2005, x=70, y=62, own=False)
    setup = dict(
        phase="placement", mission="online_raid", result=None, energy=0, units=[unit, target]
    )
    moved = dict(setup, units=[dict(unit, x=65), target])
    battle = dict(moved, phase="battle")
    free = dict(battle, maneuver="player_1", energy=1)
    after = dict(battle, energy=1)

    def row(i, kind, cmd, a, b, **kwargs):
        return dict(
            format="warzone-attack-demo-v1",
            index=i,
            scripted=False,
            kind=kind,
            command=cmd,
            before=a,
            after=b,
            energy_delta=b["energy"] - a["energy"],
            **kwargs,
        )

    return [
        row(0, "placement", {"Reposition": ["player_1", [49, 46]]}, setup, moved),
        row(
            1,
            "start",
            "Start",
            moved,
            battle,
            mission={"mission": "online_raid"},
            scenario="strongpoint",
            simulations=24,
        ),
        row(2, "fire", {"AttackAll": "lab-1"}, battle, free),
        row(3, "free_skip", "Skip", free, after),
    ]


def stream(rows):
    return io.BytesIO(b"".join(json.dumps(r).encode() + b"\n" for r in rows))


class DemoReview(unittest.TestCase):
    def test_confirmed_placement_partial_volley_and_free_action(self):
        report = review(stream(examples()))
        self.assertEqual(report["deployment"], [dict(uid="player_1", type_id=2009, cell=[49, 46])])
        a, b = report["decisions"]
        self.assertEqual(a["command"], {"AttackAll": "lab-1"})
        self.assertEqual((b["kind"], b["energy_delta"]), ("free_skip", 0))
        self.assertIsNone(report["result"])
        self.assertEqual(review(stream(examples()[:2]))["decisions"], [])

    def test_scripted_data_never_mixed(self):
        rows = [dict(r, scripted=True) for r in examples()]
        with self.assertRaises(ValueError):
            review(stream(rows))
        self.assertTrue(review(stream(rows), scripted=True)["scripted"])
        rows[-1]["scripted"] = False
        with self.assertRaises(ValueError):
            review(stream(rows), scripted=True)

    def test_reject_broken_prefix_and_cost(self):
        rows = examples()
        for last in [
            dict(rows[-1], index=4),
            dict(rows[-1], kind="skip"),
            dict(rows[-1], energy_delta=1),
            dict(rows[-1], before=dict(rows[-1]["before"], units=[])),
            dict(rows[-1], command={"Move": ["player_2", [1, 2]]}, kind="free_move"),
        ]:
            with self.assertRaises(ValueError):
                review(stream([*rows[:-1], last]))
        with self.assertRaises(ValueError):
            review(stream(rows[:1]))
        with self.assertRaises(ValueError):
            review(io.BytesIO(stream(rows).getvalue().rstrip()))

    def test_distinguish_legal_target_from_equivalent_order(self):
        order = review(stream(examples()))["decisions"][0]
        result = dict(accepted=True, available=True, equivalent=None, native_match=False)
        line = dict(raid=0, base=0, step=2, result=result)
        _attach([order], [json.dumps(line)])
        self.assertTrue(order["available"])
        self.assertIsNone(order["equivalent"])
        self.assertFalse(order["same_after_reply"])
        for lines in ([], [dict(line, step=1)], [dict(line, result=dict(accepted=False))]):
            with self.assertRaises(ValueError):
                _attach([order], list(map(json.dumps, lines)))


if __name__ == "__main__":
    unittest.main()
