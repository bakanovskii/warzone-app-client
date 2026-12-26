"""Private indexes require two independent, full TRAIN continuations."""

import gzip
import json
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_continuations as lines
from tools.ai.raid_flow.store import FILES, Store, digest, encode, fingerprint
from tools.ai.raid_second_chance import collect


class SecondChanceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.run = self.root / "run"
        self.out = self.root / "review"

    def record(self, *, late=False, loss=False, teacher=False, corrupt=None):
        store = Store(self.run)
        team = [store.put(k.encode()) for k in FILES]
        signature = digest(b"protocol")
        card = dict(
            bot=True,
            placement="empirical",
            family="private-start",
            split="train",
            mission=dict(opponent=dict(name="")),
            position=dict(pvp=dict(messages=[]), result=None, unit_balance_v4=True, units=[]),
        )
        cards = self.root / "cards"
        cards.mkdir()
        deck = gzip.compress(encode(card))
        (cards / "train1.gz").write_bytes(deck)
        meta = encode(dict(split="train", families=[card["family"]], sha256=digest(deck)))
        (cards / "train1.json").write_bytes(meta)
        store.record("protocol", dict(signature=signature, registry=dict(train1=digest(meta))))
        student = store.record("students/0", dict(team=team, version=0))
        n, reply, tail = (192, 192, 0) if late else (40, 3, 5)
        step = "teacher_offer" if teacher else "puct"
        move = {"move": {"actor": 1, "cell": [12, 15]}}
        shot = {"shot": {"actor": 1, "target": 2}}
        menu = [
            dict(
                action=action,
                inputs=[index] + [0] * 153 + [1, 0, 0, 0, 0, 0, 0],
                logit=1 - index,
                source_index=index,
            )
            for index, action in enumerate([move, shot])
        ]
        pivot = dict(
            reply=reply,
            attack="hold",
            stock=move,
            played=move,
            legal=3,
            inputs=[1],
            line_course="tactical",
            plan=dict(offers=menu, baseline=shot),
            policy_inputs=[0] * 105,
        )
        prefix = [
            dict(
                reply=i,
                attack="hold",
                stock=move,
                played=move,
                after=[i % 256] * 16,
                line_course="garrison",
            )
            for i in range(1, reply)
        ]
        left = prefix + [pivot]
        right = deepcopy(prefix) + [dict(pivot, played=shot, line_offered=True)]
        if teacher:
            extra = dict(action="hold", inputs=[2] + menu[0]["inputs"][1:], logit=2, source_index=2)
            right[-1].update(
                teacher_index=2, played="hold", plan=dict(offers=menu + [extra], baseline=shot)
            )
        if tail:
            right.append(dict(prefix[0], reply=reply + 1))
        x = dict(stars=0 if loss else 2, stop="terminal", digest=digest(b"before"))
        y = dict(stars=2 if loss else 0, stop="terminal", digest=digest(b"after"))
        label = lines._label(card["family"], pivot, right[reply - 1], x, y)
        row = dict(label, node=1, parent=0, source="direct")
        if late:
            row["audit"] = dict(root_size=n, step=step, tail_size=tail)
        if corrupt:
            corrupt(row, right, card)
        for steps, result in [
            (["plan_trace"] * n, [x, left]),
            (["stock"] * (reply - 1) + [step] + ["plan_trace"] * tail, [y, right]),
        ]:
            task = dict(
                mode="branch",
                card=card,
                steps=steps,
                teacher=reply if "teacher_offer" in steps else None,
            )
            store.record(
                "jobs/" + fingerprint([signature, task, team]),
                dict(mode="branch", result=store.put_json(result)),
            )
        store.record(
            "plans/1",
            dict(
                parent=fingerprint(student),
                version=0,
                panel=store.put_json([dict(card=card, actor=team[:2])]),
                direct=store.put_json([row, row, dict(row, parent=1)]),
                baseline=store.put_json({card["family"]: x}),
            ),
        )

    def test_legacy_recovery_is_read_only_and_redacts_starts(self):
        self.record()
        before = {p: p.stat().st_mtime_ns for p in self.run.rglob("*")}
        summary = collect(self.run, self.out)
        self.assertEqual(summary, collect(self.run, self.out))
        self.assertEqual(before, {p: p.stat().st_mtime_ns for p in self.run.rglob("*")})
        self.assertEqual(summary["kinds"], {"rescue": 1})
        data = (self.out / "candidates.jsonl").read_bytes()
        self.assertEqual(digest(data), summary["sha256"])
        self.assertNotIn(b"private-start", data)
        self.assertNotIn(b"opponent", data)
        case = json.loads(data)
        self.assertEqual(case["reply"], 3)
        self.assertEqual(set(case["weights"]), set(FILES))
        self.assertEqual(case["alternative"]["stars"], 0)
        self.assertNotEqual(case["ordinary"]["digest"], case["alternative"]["digest"])
        self.assertNotEqual(case["ordinary"]["job"], case["alternative"]["job"])

    def test_last_reply_and_lost_win(self):
        self.record(late=True, loss=True)
        self.assertEqual(collect(self.run, self.out)["kinds"], {"lost_win": 1})
        case = json.loads((self.out / "candidates.jsonl").read_bytes())
        self.assertEqual(case["reply"], 192)
        self.assertEqual(case["ordinary"]["stars"], 0)

    def test_extra_teacher_command(self):
        self.record(late=True, teacher=True)
        self.assertEqual(collect(self.run, self.out)["kinds"], {"rescue": 1})
        case = json.loads((self.out / "candidates.jsonl").read_bytes())
        self.assertEqual(case["alternative"]["command"], "hold")

    def test_missing_teacher_index(self):
        self.record(late=True, teacher=True, corrupt=lambda r, b, c: b[-1].pop("teacher_index"))
        with self.assertRaisesRegex(ValueError, "teacher provenance"):
            collect(self.run, self.out)
        self.assertFalse(self.out.exists())

    def rejected(self, mutator, reason):
        self.record(corrupt=mutator)
        with self.assertRaisesRegex(ValueError, reason):
            collect(self.run, self.out)
        self.assertFalse(self.out.exists())

    def test_rejects_changed_preceding_memory(self):
        self.rejected(lambda r, b, c: b[0].update(line_course="tactical"), "history mismatch")

    def test_rejects_scripted_suffix(self):
        self.rejected(lambda r, b, c: b[-1].update(played="hold"), "Forced continuation")

    def test_rejects_changed_label(self):
        self.rejected(lambda r, b, c: r.update(worse_stars=3), "Label disagrees")

    def test_rejects_non_training_card(self):
        self.rejected(lambda r, b, c: c.update(split="valid"), "Non-TRAIN")

    def test_rejects_extra_command_metadata(self):
        self.rejected(
            lambda r, b, c: b[2]["played"]["shot"].update(name="private"), "action fields"
        )

    def test_cannot_write_into_source(self):
        self.record()
        with self.assertRaisesRegex(ValueError, "outside training"):
            collect(self.run, self.run / "bank")


if __name__ == "__main__":
    unittest.main()
