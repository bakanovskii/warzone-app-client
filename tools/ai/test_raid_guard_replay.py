"""Regression cases for scheduling exact TRAIN losses across planner phases."""

import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow import guard_replay as replay
from tools.ai.raid_flow.store import Store, fingerprint


class TestGuardReplay(unittest.TestCase):
    def setUp(self):
        td = tempfile.TemporaryDirectory()
        self.addCleanup(td.cleanup)
        self.store = Store(td.name)
        self.rows = []
        self.entries = []
        for i in range(10):
            card = dict(split="train", family=f"f{i}")
            self.rows.append(
                dict(
                    card=self.store.put_json(card),
                    family=card["family"],
                    last=0,
                    visits=1,
                    difficulty=0,
                )
            )
            self.entries.append(
                dict(card=card, actor=[self.store.put_json([i, j]) for j in range(2)])
            )
        self.keys = [self.store.put_json(e) for e in self.entries]
        self.train = {e["card"]["family"] for e in self.entries}
        self.safety = dict(wins=self.keys[:6], retry=self.keys[:5], deferred=[self.keys[5]])
        self.source = dict(
            version=0,
            memory=self.store.put_json(self.rows),
            safety=self.safety,
            win_review=self.keys[:8],
        )
        self.active = [dict(card=dict(family=f"new{i}")) for i in range(6)]

    def select(self, old=(), queued=(), previous=()):
        return replay.select(
            self.store, self.source, self.train, previous, self.active, list(old), queued
        )

    def test_exact_budget_actor_and_ordinary_slot(self):
        rows, waiting, report = self.select()
        self.assertEqual(len(rows), 4)
        self.assertEqual(len(report["selected"]), 3)
        self.assertEqual(report["shared"], 0)
        self.assertIn(self.entries[6], rows)
        self.assertEqual([self.entries.index(e) for e in rows], [2, 3, 4, 6])
        self.assertEqual(waiting, [self.keys[i] for i in (0, 1, 5, 7)])
        self.assertEqual(self.select(), (rows, waiting, report))

    def test_rotate_deferred_losses_and_protect_busy_line(self):
        rows, _, info = self.select(previous=[dict(reviewed=["f2"])])
        self.assertIn(self.entries[5], rows)
        self.assertNotIn(self.entries[2], rows)
        self.assertEqual(info["due"], 6)
        rows, waiting, info = self.select(old=[self.entries[2]], queued=[self.keys[3]])
        self.assertNotIn(self.entries[2], rows)
        self.assertIn(self.keys[2], waiting)
        self.assertIn(self.entries[3], rows)
        self.assertEqual(info["archived"], ["f3"])
        self.assertEqual(info["busy"], 1)

    def test_same_family_different_actor_remains_due(self):
        wrong = dict(self.entries[2], actor=self.entries[9]["actor"])
        self.source["win_review"] = [self.store.put_json(wrong)]
        rows, waiting, _ = self.select()
        self.assertIn(self.entries[2], rows)
        self.assertEqual(waiting, self.source["win_review"])
        self.assertNotIn(wrong, rows)

    def test_no_reused_answer_and_no_extra_slots(self):
        key = self.store.put_json(dict(self.entries[3], rescue_reply=3, line=dict(old=True)))
        self.safety["wins"][3] = self.safety["retry"][3] = key
        rows, waiting, info = self.select(queued=[key])
        self.assertIn(self.entries[3], rows)
        self.assertEqual(info["archived"], ["f3"])
        self.assertNotIn(self.keys[3], waiting)
        self.safety.update(retry=[], deferred=[])
        self.source["win_review"] = []
        self.assertFalse(self.select()[0])

    def test_previous_rollout_prevents_duplicate_fork(self):
        e = self.entries[2]
        records = [dict(card=self.rows[2]["card"], refresh=True, defence_actor=e["actor"])]
        self.source.update(version=1, samples=fingerprint(records))
        self.store.record("samples/1", dict(records=records))
        rows, _, info = self.select()
        self.assertEqual(info["shared"], 0)
        self.assertNotIn(e, rows)
        self.source["samples"] = fingerprint([])
        with self.assertRaisesRegex(ValueError, "Unbound previous"):
            self.select()

    def test_malformed_queue_and_holdout_are_rejected(self):
        self.safety["retry"].append(self.keys[9])
        with self.assertRaisesRegex(ValueError, "Invalid protected"):
            self.select()
        self.safety["retry"].pop()
        self.train.remove("f2")
        with self.assertRaisesRegex(ValueError, "Unbound replay"):
            self.select()
        self.train.add("f2")
        card = dict(family="f0", split="valid")
        self.source["win_review"].append(self.store.put_json(dict(self.entries[0], card=card)))
        with self.assertRaisesRegex(ValueError, "Unbound"):
            self.select()


class TestReproof(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        from tools.ai.test_raid_continuations import game

        self.entry = dict(card=dict(split="train", family="one"), actor=["p", "v"])
        self.student = ["active", "v", "plan"]
        self.reference = ["old", "v", "plan"]
        self.calls = []
        self.tamper = None
        self.loses = False
        self.hide = False
        self.game = game
        self.search = dict(stock=game(learned=[0, 2])(["plan_trace"] * 3)[0], labels=[], line=None)

    async def play(self, task, team):
        self.assertEqual(team[:2], self.entry["actor"])
        self.assertEqual(task["card"], self.entry["card"])
        self.assertTrue(task["full_trace"])
        self.calls.append(team)
        prior = team[2:] == self.reference
        choices = [dict(replay=z["offer"]) if isinstance(z, dict) else z for z in task["steps"]]
        result, path = self.game(learned=[0, 1, 2] if prior else [0, 2])(choices)
        for i, row in enumerate(path):
            row["line_course"] = "tactical"
            if isinstance(choices[i], dict):
                row["line_offered"] = True
            for offer in row["plan"]["offers"]:
                offer["inputs"][-7] = 1
            row["policy_inputs"] = [i, row["played"]] + [0] * 103 + ([] if prior else [1] * 8)
        if self.hide and not prior:
            path[1]["plan"]["offers"].pop(1)
        if isinstance(choices[1], dict):
            if self.loses:
                result["stars"] = 3
            if self.tamper:
                self.tamper(path)
        return result, path

    async def attempt(self):
        return await replay.reprove(
            SimpleNamespace(run=self.play), self.entry, self.reference, self.student, self.search
        )

    async def test_only_the_new_controller_supplies_a_target(self):
        from tools.ai.raid_plan_update import head_targets

        result, track = await self.attempt()
        self.assertEqual(track["status"], "verified")
        self.assertEqual(track["reply"], 2)
        self.assertEqual(result["line"]["pivots"], [1])
        [pair] = head_targets([], result["labels"], {"one"})
        self.assertEqual(pair["better_stars"], 0)
        self.assertEqual(len(pair["policy_better"]), 113)
        self.assertEqual(self.search["labels"], [])
        self.assertEqual([x[2:] for x in self.calls], [self.reference, self.student, self.student])

    async def test_delayed_audit_tracks_both_copies_without_teaching_or_resetting_age(self):
        with tempfile.TemporaryDirectory() as root:
            store = Store(root)
            result, proof = await self.attempt()
            label = result["labels"][0]
            row = dict(
                entry=store.put_json(self.entry),
                pair=proof["pair"],
                label=store.put_json(label),
                included=True,
                queued=True,
            )
            self.calls.clear()
            parent = dict(offset=30, version=2)
            pool = SimpleNamespace(run=self.play)
            for delay in range(10):
                if delay == 2:
                    parent = dict(parent, offset=34, version=0)
                state = dict(
                    parent=fingerprint(parent),
                    offset=parent["offset"],
                    version=parent["version"] + 1,
                    team=self.entry["actor"] + self.student,
                    safety=dict(defence=self.reference),
                    guard_execution=[] if delay else [row],
                )
                await replay.follow_up(store, pool, parent, state, {"one"})
                self.assertEqual("execution_queue" in state, delay < 8)
                self.assertNotIn("next_pairs", state)
                self.assertEqual("execution_retention" in state, delay in (2, 8))
                if delay in (2, 8):
                    a, b = state["execution_retention"]
                    self.assertEqual((a["delay"], b["delay"]), (delay, delay))
                    self.assertEqual((a["role"], b["role"]), ("student", "playing"))
                    self.assertEqual((a["decision"], b["decision"]), ("outscored", "played"))
                    self.assertNotIn("forced_stars", a)
                    self.assertTrue(b["same_followup"])
                    self.assertFalse(b["lost_later"])
                if delay == 1:
                    with self.assertRaisesRegex(ValueError, "Unbound delayed"):
                        list(replay.pending_audits(store, state, set()))
                    bad = dict(state, execution_queue=state["execution_queue"] * 2)
                    with self.assertRaisesRegex(ValueError, "Unbound delayed"):
                        list(replay.pending_audits(store, bad, {"one"}))
                parent = state
            self.assertEqual(len(self.calls), 4)

    async def test_execution_requires_matching_position_and_committed_course(self):
        result, _ = await self.attempt()
        label = result["labels"][0]
        task = dict(card=self.entry["card"], steps=["plan_trace"] * 3, full_trace=True)
        game, frames = await self.play(task, self.entry["actor"] + self.reference)
        lost = replay.execution(label, dict(game, stars=2), frames)
        self.assertTrue(lost["same_after"] and lost["same_course"] and lost["lost_later"])
        frames[1]["line_course"] = "other"
        changed = replay.execution(label, dict(game, stars=2), frames)
        self.assertTrue(changed["same_after"])
        self.assertFalse(changed["same_course"] or changed["same_followup"])
        self.assertNotIn("lost_later", changed)
        frames[1].update(line_course="tactical", after=[42])
        changed = replay.execution(label, game, frames)
        self.assertTrue(changed["same_course"])
        self.assertFalse(changed["same_after"] or changed["same_followup"])
        frames[1]["legal"] += 1
        self.assertEqual(replay.execution(label, game, frames)["decision"], "different_observation")

    async def test_execution_audit_separates_inclusion_selection_and_actual_result(self):
        from tools.ai import raid_continuations as lines

        with tempfile.TemporaryDirectory() as root:
            store = Store(root)
            result, proof = await self.attempt()
            (label,) = result["labels"]
            proof.update(queued=True, label=store.put_json(label))
            guard = dict(
                core=self.student,
                panel=store.put_json([self.entry]),
                guard_replay=dict(checks=[proof]),
            )
            parent = dict(
                team=self.entry["actor"] + self.student, guard_check=store.put_json(guard)
            )
            student = dict(
                team=parent["team"],
                parent=fingerprint(parent),
                comparisons=store.put_json([lines.training_pair(label)]),
            )
            pool = SimpleNamespace(run=self.play)

            async def check(state):
                (row,) = await replay.after_update(store, pool, parent, state, {"one"})
                return row

            row = await check(student)
            self.assertTrue(row["included"])
            self.assertEqual(row["decision"], "outscored")
            self.assertEqual(row["forced_stars"], 0)
            self.assertEqual(row["planner_rank"], 2)
            self.loses = True
            self.assertEqual((await check(student))["forced_stars"], 3)
            self.assertEqual(
                (await check(dict(student, team=self.entry["actor"] + self.reference)))["decision"],
                "played",
            )
            self.hide = True
            self.assertEqual((await check(student))["decision"], "absent")
            with self.assertRaisesRegex(ValueError, "Missing rescue"):
                await check(dict(student, comparisons=None))
            with self.assertRaisesRegex(ValueError, "Unbound capture"):
                await replay.after_update(store, pool, parent, student, set())
            with self.assertRaisesRegex(ValueError, "Wrong capture"):
                await check(dict(student, parent="other"))

    async def test_rejected_defence_supplies_a_fresh_pair_before_the_next_update(self):
        from tools.ai.raid_flow import defence_guard as guard

        with tempfile.TemporaryDirectory() as root:
            store = Store(root)
            safety = guard.state(self.reference)
            safety["wins"] = [store.put_json(self.entry)]
            student = dict(
                guard_replay=True,
                team=self.entry["actor"] + self.student,
                safety=safety,
                memory=store.put_json(
                    [dict(family="one", card=store.put_json(self.entry["card"]))]
                ),
            )
            held = self.game(learned=[0, 1, 2])(["plan_trace"] * 3)[0]
            lost = self.search["stock"]

            async def play(task, team):
                if task["mode"] == "match":
                    return held if team[2:] == self.reference else lost
                return await self.play(task, team)

            pool = SimpleNamespace(run=play)
            feedback = dict(panel=store.put_json([self.entry]), direct=store.put_json([]))
            await guard.advance(store, pool, SimpleNamespace(train={"one"}), student, feedback, 1)
            report = store.json(student["guard_check"])
            self.assertFalse(report["changed"])
            self.assertEqual(student["safety"]["defence"], self.reference)
            [proof] = report["guard_replay"]["checks"]
            self.assertEqual(proof["status"], "verified")
            self.assertEqual(proof["stock"], lost["digest"])
            self.assertEqual(proof["historical"], held["digest"])
            self.assertEqual(student["next_pairs"]["defence"], self.student)
            [pair] = store.json(student["next_pairs"]["pairs"])
            self.assertEqual(pair["better_stars"], 0)
            self.assertEqual(len(pair["policy_better"]), 113)
            again = await guard.capture_losses(
                store, pool, student, [self.entry], [held], [lost], 1
            )
            self.assertEqual(again, dict(eligible=0, checks=[]))
            self.assertEqual(len(self.calls), 3)
            student["team"][-1] = "other"
            with self.assertRaisesRegex(ValueError, "Stale defence target"):
                await guard.capture_losses(store, pool, student, [self.entry], [held], [lost], 1)

    async def test_capture_audit_checks_the_same_winner_and_keeps_other_pending_targets(self):
        from tools.ai.raid_flow import defence_guard as guard

        with tempfile.TemporaryDirectory() as root:
            store = Store(root)
            pending = dict(defence=self.student, pairs=store.put_json([dict(family="elsewhere")]))
            student = dict(
                team=self.entry["actor"] + self.student,
                safety=guard.state(self.reference),
                next_pairs=pending,
            )
            held = self.game(learned=[0, 1, 2])(["plan_trace"] * 3)[0]
            args = ([self.entry], [held], [self.search["stock"]], 1)
            control = dict(student, audit_guard_capture=True)
            pool = SimpleNamespace(run=self.play)
            check = await guard.capture_losses(store, pool, control, *args)
            first = self.calls.copy()
            self.calls.clear()
            fit = await guard.capture_losses(store, pool, student, *args)
            self.assertEqual(len(first), 3)
            self.assertEqual(first, self.calls)
            self.assertEqual(control["next_pairs"], pending)
            self.assertEqual(store.json(pending["pairs"]), [dict(family="elsewhere")])
            self.assertEqual(
                [x["family"] for x in store.json(student["next_pairs"]["pairs"])],
                ["elsewhere", "one"],
            )
            [audit] = check["checks"]
            [learned] = fit["checks"]
            self.assertEqual(audit["status"], "verified")
            self.assertEqual(audit, dict(learned, queued=False))
            self.assertTrue(learned["queued"])

    async def test_immediate_proof_requires_both_exact_matches_and_a_settled_loss(self):
        from tools.ai.raid_flow import defence_guard as guard
        from tools.ai.test_raid_continuations import outcome

        with tempfile.TemporaryDirectory() as root:
            store = Store(root)
            student = dict(
                team=self.entry["actor"] + self.student, safety=guard.state(self.reference)
            )
            pool = SimpleNamespace(run=self.play)
            held = outcome([1, 1, 1], 0)
            lost = self.search["stock"]
            for before, after in [(held, held), (held, outcome([], None)), (lost, lost)]:
                report = await guard.capture_losses(
                    store, pool, student, [self.entry], [before], [after], 1
                )
                self.assertFalse(report["checks"])
            self.assertFalse(self.calls)
            for before, after in [(outcome([1], 0), lost), (held, outcome([0], 2))]:
                with self.assertRaisesRegex(ValueError, "changed a baseline"):
                    await guard.capture_losses(
                        store, pool, student, [self.entry], [before], [after], 1
                    )
            self.assertNotIn("next_pairs", student)

    async def test_no_intervention_on_wins_unsettled_or_existing_solution(self):
        from tools.ai.test_raid_continuations import outcome

        for stars in (0, None):
            self.search["stock"] = outcome([1], stars)
            self.assertEqual((await self.attempt())[1]["status"], "not_needed")
        self.search.update(stock=outcome([1], 2), line=dict(pivots=[3]))
        self.assertEqual((await self.attempt())[1]["status"], "not_needed")
        self.assertFalse(self.calls)

    async def test_absence_or_failed_recovery_does_not_create_target(self):
        self.hide = True
        self.assertEqual((await self.attempt())[1]["status"], "absent")
        self.assertEqual(len(self.calls), 2)
        self.hide = False
        self.loses = True
        result, track = await self.attempt()
        self.assertEqual(track["status"], "did_not_hold")
        self.assertIs(result, self.search)

    async def test_unsettled_recovery_is_neither_a_loss_nor_a_target(self):
        async def unfinished(task, team):
            result, path = await self.play(task, team)
            if isinstance(task["steps"][1], dict):
                result.update(stars=None, stop=stop)
            return result, path

        for stop in ("turn_limit", "repetition"):
            result, proof = await replay.reprove(
                SimpleNamespace(run=unfinished),
                self.entry,
                self.reference,
                self.student,
                self.search,
            )
            self.assertIs(result, self.search)
            self.assertEqual(proof["status"], "unfinished")
            self.assertEqual(proof["stop"], stop)
            self.assertIsNone(proof["actual"])
            self.assertFalse(result["labels"])

    async def test_wrong_position_course_or_assisted_finish_rejected(self):
        for changed in (
            lambda p: p[0].update(after=[42]),
            lambda p: p[1].update(line_course="garrison"),
            lambda p: p[2].update(line_offered=True),
            lambda p: p[1].update(attack=[7]),
        ):
            self.tamper = changed
            with self.assertRaises(ValueError):
                await self.attempt()
        self.entry["card"]["split"] = "valid"
        self.tamper = None
        with self.assertRaisesRegex(ValueError, "Invalid guard"):
            await self.attempt()


if __name__ == "__main__":
    unittest.main()
