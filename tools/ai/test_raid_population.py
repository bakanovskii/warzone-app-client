import gzip
import json
import tempfile
import unittest
from pathlib import Path

from prepare_raid_population import MINI, families, layout, prepare, rows, validate, verified, write


def replay(number, offset, size=1):
    def unit(ident, x, uid, own=False):
        return dict(
            id=ident,
            uid=uid,
            kind="unit" if own else "building",
            x=x,
            y=10,
            w=1,
            h=1,
            hp=4,
            own=own,
            pending=False,
            attack=1,
            speed=1,
            distance=1,
            direction="se",
        )

    units = [unit(1000, 10, "unit_000001"), unit(1001, 10 + offset, "unit_000002")]
    units.extend(unit(2001, 20 + i, f"player_{i + 1}", True) for i in range(size))
    return dict(
        raid=number,
        bot=True,
        recorded_defender=MINI,
        expected={"stars": 3},
        steps=["private"],
        mission=dict(
            title="", opponent=dict(name="", level=20), triggers=[], mission="online_raid"
        ),
        start=dict(
            units=units,
            mission="online_raid",
            phase="battle",
            energy=0,
            queue=[],
            result=None,
            pending_deaths=[],
            triggers=[],
            log=[],
            unit_balance_v2=True,
            unit_balance_v3=True,
            pvp=dict(
                messages=[],
                attackers=[],
                intro=14,
                destruction_percent=50,
                headquarters_destroyed=False,
            ),
        ),
    )


def export(directory, cutoff, samples, statuses=None, rejected=()):
    directory.mkdir()
    manifest = dict(
        kind="manifest",
        cutoff_ms=cutoff,
        through_ms=cutoff + 10,
        statuses={"exported": len(samples)},
    )
    with gzip.open(directory / "production-replays.jsonl.gz", "wt") as f:
        for record in [manifest, *samples]:
            f.write(json.dumps(record) + "\n")
    exact = sum(r["recorded_defender"] == MINI and r["raid"] not in rejected for r in samples)
    verification = {MINI: {"exact": exact, "native_mismatch": len(rejected)}}
    report = dict(manifest=manifest, verification=verification, mismatched_raid_numbers=rejected)
    (directory / "verification.json").write_text(json.dumps(report))
    if statuses is not None:
        (directory / "statuses.jsonl").write_text("".join(json.dumps(s) + "\n" for s in statuses))
    return directory


class PopulationTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_filter_uses_exact_bot_replays_only(self):
        sample = [replay(i, i) for i in range(1, 5)]
        sample[0]["bot"] = False
        sample[1]["recorded_defender"] = "rule-based"
        path = export(self.root / "first", 0, sample, rejected=[3])
        _, selected = verified(path)
        self.assertEqual(
            selected, [{"position": sample[3]["start"], "mission": sample[3]["mission"]}]
        )
        report = path / "verification.json"
        value = json.loads(report.read_bytes())
        value["verification"][MINI]["compatible_honor_floor"] = 1
        report.write_text(json.dumps(value))
        with self.assertRaisesRegex(ValueError, "individual"):
            verified(path)

    def test_misaligned_status_and_time_order_rejected(self):
        first = export(self.root / "one", 5, [replay(1, 1)])
        second = export(self.root / "two", 10, [replay(1, 2)], [(2, "exact")])
        with self.assertRaisesRegex(ValueError, "status"):
            verified(second)
        (second / "statuses.jsonl").write_text('[1,"exact"]\n')
        with self.assertRaisesRegex(ValueError, "overlap"):
            prepare([first, second], [], [])

    def test_reject_unsafe_fields_and_incomplete_starts(self):
        for inject in (
            lambda p, m: p.update(account_id=12),
            lambda p, m: m["opponent"].update(name="private"),
            lambda p, m: p["units"][0].update(uid="12345"),
            lambda p, m: p["pvp"].update(messages=["message"]),
            lambda p, m: p.update(energy=1),
            lambda p, m: p["units"][-1].update(pending=True),
            lambda p, m: p["units"][1].update(uid=p["units"][0]["uid"]),
        ):
            r = replay(1, 1)
            inject(r["start"], r["mission"])
            with self.assertRaises(ValueError):
                validate(r["start"], r["mission"])

    def test_layout_similarity_is_transitive_and_independent_of_order(self):
        a = frozenset((1000 + i, i, i + 1, 2, 1) for i in range(4))
        b = a | {(1008, 8, 2, 1, 1)}
        c = b | {(1009, 9, 2, 1, 1)}
        mirrored = frozenset((k, -y, x, h, w) for k, x, y, w, h in c)
        other = frozenset({(1000, 0, 1, 2, 1)})
        result = families([a, c, other, mirrored, b])
        self.assertEqual(result, families([b, mirrored, other, c, a]))
        self.assertEqual(len({result[i] for i in (a, b, c, mirrored)}), 1)
        self.assertNotEqual(result[other], result[a])
        p = replay(1, 3)["start"]
        initial = layout(p)
        for u in p["units"]:
            u["x"] += 5
        self.assertEqual(initial, layout(p))

    def test_mirror_accounts_for_building_sizes(self):
        a = frozenset([(1000, 0, 0, 4, 4), (1001, 8, 2, 1, 2), (1002, 12, -7, 3, 3)])
        b = frozenset([(1000, 0, 0, 4, 4), (1001, -5, 2, 1, 2), (1002, -11, -7, 3, 3)])
        groups = families([a, b])
        self.assertEqual(groups[a], groups[b])
        self.assertEqual(groups, families([b, a]))

    def test_holdout_precedence_and_reproducibility(self):
        old = replay(1, 1, 12)
        first = export(self.root / "one", 0, [old, replay(2, 2), replay(3, 3), replay(4, 1)])
        second = export(
            self.root / "two",
            10,
            [replay(1, 2), replay(2, 3), replay(3, 1), replay(4, -3)],
            [(i, "exact") for i in range(1, 5)],
        )
        previous = self.root / "archive.jsonl"
        previous.write_text(
            json.dumps({"position": old["start"], "mission": old["mission"]}) + "\n"
        )
        splits, report = prepare([first, second], [("old", previous)], [])
        self.assertEqual(report["archives"]["old"]["overlaps"], {"train": 1, "valid": 0, "test": 0})
        self.assertEqual(report["archives"]["old"]["same_deployment"]["train"], 1)
        self.assertEqual(report["splits"]["train"]["over_eight"], 1)
        self.assertEqual(report["splits"]["train"]["medians"]["spread"], 11)
        self.assertEqual(report["population"]["starts"], 8)
        self.assertEqual(sum(report["dropped"].values()), 5)
        for name, offset in (("train", 1), ("valid", 2), ("test", -3)):
            (case,) = splits[name]
            self.assertEqual(case["split"], name)
            self.assertEqual(case["placement"], "original")
            self.assertEqual(case["position"]["units"][1]["x"], 10 + offset)
            self.assertEqual(
                set(case), {"mission", "position", "family", "raid", "placement", "split"}
            )
        self.assertEqual(splits["train"][0]["position"], old["start"])
        a, b = self.root / "a", self.root / "b"
        write(a, splits, report)
        write(b, splits, report)
        for path in a.iterdir():
            self.assertEqual(path.read_bytes(), (b / path.name).read_bytes())
        self.assertEqual(list(rows(a / "train.gz")), splits["train"])
        with self.assertRaises(FileExistsError):
            write(a, splits, report)
