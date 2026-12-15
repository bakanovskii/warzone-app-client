"""Integration tests for the bounded defence loop and the strict league gate."""

import hashlib
import unittest
from itertools import product

from run_raid_line_cycle import check_schedule, run_cycle, run_self_play
from test_raid_league import outcome


def digest(s):
    return hashlib.sha256(s.encode()).hexdigest()


def schedule():
    return [
        dict(
            train=["train"],
            panels={k: [f"{k}{i}_{j}" for j in range(20)] for k in ("archive", "fresh")},
        )
        for i in [1, 2]
    ]


class Adapter:
    def __init__(self):
        self.parents = []
        self.records = []

    def collect(self, i, parent, families):
        self.parents.append(parent)

    def fit(self, i, parent):
        return digest(f"gen{i}")

    def freeze(self, i, parent, child, panels):
        self.panels = panels
        return {
            k: dict(
                attacks={"a": digest("a")},
                defences={"parent": parent, "new": child},
                layouts={f: digest(f) for f in group},
            )
            for k, group in panels.items()
        }

    def matches(self, i, name, parent, child):
        for f, (arm, model) in product(self.panels[name], [("parent", parent), ("new", child)]):
            win = arm == "new" and not (i == 1 and name == "fresh")
            yield dict(
                family=f,
                attack="a",
                defence=arm,
                start_digest=digest("s" + f),
                attack_sha256=digest("a"),
                defence_sha256=model,
                layout_digest=digest(f),
                outcome=outcome(0 if win else 2, f + arm),
            )

    def record(self, r):
        self.records.append(r)


class CycleTests(unittest.TestCase):
    def test_one_failed_panel_blocks_promotion_and_next_generation_retries(self):
        adapter = Adapter()
        rounds = schedule()
        rounds.append(dict(train=["train"], panels={k: [k + "last"] for k in ("archive", "fresh")}))
        report = run_cycle(adapter, rounds, digest("g2"))
        self.assertEqual(adapter.parents, [digest("g2"), digest("g2"), digest("gen2")])
        self.assertEqual(report, adapter.records)
        self.assertEqual([r["reason"] for r in report], ["rejected", "passed", "rejected"])

    def test_reject_contamination_before_collection(self):
        for f in ["train", "archive1_0", "fresh2_1"]:
            rounds = schedule()
            rounds[1]["panels"]["fresh"][0] = f
            with self.assertRaises(ValueError):
                check_schedule(rounds)

    def test_reject_duplicate_starts_or_mutable_roster(self):
        rounds = schedule()
        rounds[0]["train"] *= 2
        with self.assertRaisesRegex(ValueError, "training family"):
            check_schedule(rounds)
        rounds = schedule()
        adapter = Adapter()

        def alter(index, parent, child, panels):
            panels["fresh"][0] = "train"
            return Adapter.freeze(adapter, index, parent, child, panels)

        adapter.freeze = alter
        with self.assertRaisesRegex(ValueError, "validation families"):
            run_cycle(adapter, rounds, digest("g2"))
        self.assertEqual(rounds, schedule())

    def test_no_candidate_or_no_change_keeps_current_parent(self):
        a = Adapter()
        a.fit = lambda i, parent: None if i == 1 else parent
        result = run_cycle(a, schedule(), digest("g2"))
        self.assertEqual([r["reason"] for r in result], ["insufficient_examples", "unchanged"])
        self.assertEqual(a.parents, [digest("g2")] * 2)

    def test_missing_game_or_changed_identity_cannot_promote(self):
        for change in (
            None,
            dict(defence_sha256=digest("wrong")),
            dict(start_digest=digest("wrong")),
        ):
            a = Adapter()

            def altered(*args, change=change, a=a):
                stream = Adapter.matches(a, *args)
                first = next(stream)
                if change:
                    yield first | change
                yield from stream

            a.matches = altered
            with self.assertRaises(ValueError):
                run_cycle(a, schedule(), digest("g2"))
            self.assertEqual(a.records, [])


class PlanningTests(unittest.TestCase):
    def test_stratified_and_disjoint(self):
        from plan_raid_line_cycle import plan_waves

        families = {str(i): (i // 13,) for i in range(13 * 32 + 2)}
        options = dict(generations=4, training_per_block=9, seed=131226)
        waves, reserve = plan_waves(families, **options)
        self.assertEqual((waves, reserve), plan_waves(dict(reversed(families.items())), **options))
        assigned = [f for wave in waves for group in wave.values() for f in group]
        self.assertEqual(len(set(assigned)), 416)
        self.assertFalse(set(assigned).intersection(reserve))
        self.assertEqual(len(reserve), 2)
        for wave in waves:
            self.assertEqual(len(wave["train"]), 72)
            self.assertEqual(len(wave["valid"]), 32)
            self.assertEqual({families[f][0] for f in wave["valid"]}, set(range(32)))
        with self.assertRaises(ValueError):
            plan_waves({"one": (0,)}, **options)


class DualAdapter:
    def __init__(self):
        self.attacks = []
        self.defences = []
        self.records = []

    def train_attack(self, i, families, a, d):
        self.attacks.append((a, d))
        return digest(f"attacker{i}")

    def train_defence(self, i, families, a, d):
        self.defences.append((a, d))
        return digest(f"defender{i}")

    def freeze(self, i, parents, children, panels):
        def axis(side, reference, other):
            entries = {"parent": parents[side]}
            if children[other] != parents[other]:
                entries[reference] = digest(reference)
            if children[side] != parents[side]:
                entries["new"] = children[side]
            return entries

        self.rosters = {
            k: dict(
                attacks=axis("attack", "old", "defence"),
                defences=axis("defence", "mini", "attack"),
                layouts={f: digest(f) for f in group},
            )
            for k, group in panels.items()
        }
        return self.rosters

    def matches(self, i, name, parents, children):
        r = self.rosters[name]
        for f, a, d in product(r["layouts"], r["attacks"], r["defences"]):
            # The direct challenger matchup contradicts each round's frozen-opponent result.
            if a == d == "new":
                stars = 0 if i == 1 else 3
            elif i == 1:
                stars = int(a == "new")
            else:
                stars = int(d != "new")
            yield dict(
                family=f,
                attack=a,
                defence=d,
                start_digest=digest("s" + f),
                layout_digest=r["layouts"][f],
                attack_sha256=r["attacks"][a],
                defence_sha256=r["defences"][d],
                outcome=outcome(stars, f"{i}-{f}-{a}-{d}"),
            )

    def record(self, report):
        self.records.append(report)


class SelfPlayTests(unittest.TestCase):
    def test_promote_each_side_only_against_frozen_opponents(self):
        a = DualAdapter()
        rounds = [
            dict(train=["train"], panels={"common": [f"{i}-{k}" for k in range(20)]})
            for i in [1, 2]
        ]
        reports = run_self_play(a, rounds, digest("a"), digest("d"))
        self.assertEqual(a.records, reports)
        self.assertEqual(
            a.attacks, [(digest("a"), digest("d")), (digest("attacker1"), digest("d"))]
        )
        self.assertEqual(
            a.defences, [(digest("attacker1"), digest("d")), (digest("attacker2"), digest("d"))]
        )
        self.assertEqual(
            reports[-1]["champions"], dict(attack=digest("attacker1"), defence=digest("defender2"))
        )

    def test_missing_attack_labels_falls_back_to_parent_and_tests_defence(self):
        a = DualAdapter()
        a.train_attack = lambda *_: None
        first, second = run_self_play(a, schedule(), digest("a"), digest("d"))
        self.assertEqual(a.defences, [(digest("a"), digest("d"))] * 2)
        self.assertEqual(first["parents"], first["champions"])
        self.assertIsNone(second["candidates"]["attack"])
        self.assertEqual(second["status"], "evaluated")
        self.assertEqual(second["champions"], dict(attack=digest("a"), defence=digest("defender2")))
        for name, result in second["panels"].items():
            self.assertEqual(set(result), {"defence"})
            self.assertEqual(result["defence"]["primary"]["paired"], 40)
            self.assertEqual(set(second["rosters"][name]["attacks"]), {"parent", "old"})

    def test_attack_only_promotion_is_inherited(self):
        a = DualAdapter()
        a.train_defence = lambda i, families, opponent, parent: parent
        first, second = run_self_play(a, schedule(), digest("a"), digest("d"))
        self.assertEqual(first["champions"], dict(attack=digest("attacker1"), defence=digest("d")))
        self.assertEqual(first["champions"], second["parents"])
        self.assertEqual(a.attacks[-1], (digest("attacker1"), digest("d")))
        self.assertEqual(first["champions"], second["champions"])
        for name, result in first["panels"].items():
            self.assertEqual(set(result), {"attack"})
            self.assertEqual(set(first["rosters"][name]["defences"]), {"parent", "mini"})

    def test_no_changes_skip_validation(self):
        a = DualAdapter()
        a.train_defence = lambda i, families, opponent, parent: None if i == 1 else parent
        a.train_attack = lambda i, families, parent, defence: parent if i == 1 else None
        a.freeze = lambda *_: self.fail("No candidate should have triggered a tournament")
        for r in run_self_play(a, schedule(), digest("a"), digest("d")):
            self.assertEqual(r["parents"], r["champions"])
            self.assertEqual(r["status"], "incomplete_candidates")
            self.assertFalse(r["panels"])

    def test_one_side_must_pass_every_panel(self):
        a = DualAdapter()
        a.train_defence = lambda *_: None

        def matches(i, name, *args):
            for row in DualAdapter.matches(a, i, name, *args):
                if name == "fresh" and row["attack"] == "new":
                    row["outcome"] = outcome(0)
                yield row

        a.matches = matches
        (r,) = run_self_play(a, schedule()[:1], digest("a"), digest("d"))
        self.assertTrue(r["panels"]["archive"]["attack"]["recommend"])
        self.assertFalse(r["panels"]["fresh"]["attack"]["recommend"])
        self.assertEqual(r["parents"], r["champions"])

    def test_one_side_rejects_partial_or_mutated_rosters_before_promotion(self):
        for change in ("reference", "parent", "new", "missing_game", "changed_digest"):
            a = DualAdapter()
            a.train_defence = lambda *_: None

            def freeze(*args, change=change, a=a):
                rosters = DualAdapter.freeze(a, *args)
                axis = rosters["fresh"]["defences"]
                if change == "reference":
                    del axis["mini"]
                elif change in ("parent", "new"):
                    axis[change] = digest("unexpected")
                return rosters

            def matches(i, name, *args, change=change, a=a):
                if change not in ("missing_game", "changed_digest"):
                    self.fail("All panels must be frozen before matches")
                if name == "fresh" and change == "changed_digest":
                    a.rosters[name]["defences"]["mini"] = digest("replacement")
                stream = DualAdapter.matches(a, i, name, *args)
                if name == "fresh" and change == "missing_game":
                    next(stream)
                yield from stream

            a.freeze = freeze
            a.matches = matches
            with self.assertRaises(ValueError):
                run_self_play(a, schedule()[:1], digest("a"), digest("d"))
            self.assertFalse(a.records)

    def test_changed_roster_or_reused_layout_rejected_before_tournament(self):
        for changed in ("attacks", "defences", "layouts"):
            a = DualAdapter()

            def freeze(*args, changed=changed, a=a):
                roster = DualAdapter.freeze(a, *args)
                if changed == "layouts":
                    roster["fresh"][changed]["fresh1_0"] = roster["archive"][changed]["archive1_0"]
                else:
                    roster["fresh"][changed]["parent"] = digest("different")
                return roster

            a.freeze = freeze
            with self.assertRaises(ValueError):
                run_self_play(a, schedule()[:1], digest("a"), digest("d"))
            self.assertFalse(a.records)
