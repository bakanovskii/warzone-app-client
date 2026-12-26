"""Offline planner selection and replay contracts. No optimizer or native matches."""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import AsyncMock, Mock, patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_plan_update as plan
from tools.ai.raid_flow import panels, plans
from tools.ai.raid_flow.store import Store


def outcome(stars):
    return dict(
        free=dict(stars=stars),
        status="free_win" if stars == 0 else "ordinary",
        frontier=None,
        forced=[],
        exact=False,
    )


class TestSelection(unittest.TestCase):
    def test_planner_requires_replication_and_map_stability(self):
        win = [[1, 0], [1, 1]]
        loss = [[0, 1], [1, 1]]
        tie = [[1, 1], [1, 1]]
        gap = [[1, -1], [1, 1]]
        good = [win, win, win, tie, tie]
        self.assertTrue(panels.planner_decision(good, good)["accepted"])
        for other in [[tie] * 5, [win] + [tie] * 4, [loss] * 5, [gap] + good[1:]]:
            for a, b in [(good, other), (other, good)]:
                self.assertFalse(panels.planner_decision(a, b)["accepted"])
        # A map can determine pooled win/loss stability even if star gains
        # clear both panels individually.
        close = [win, loss, [[3, 1], [3, 1]], [[3, 1], [3, 1]]]
        report = panels.planner_decision(close, close)
        self.assertEqual(report["reasons"], ["unstable"])
        self.assertEqual(report["unstable"], [0, 4])
        with self.assertRaises(ValueError):
            panels.planner_decision(good, good[:-1])

    def test_planner_cannot_trade_away_one_opponent_across_both_blocks(self):
        win = [[1, 0], [1, 1]]
        trade = [[1, 0], [0, 1]]
        first = [win] * 3 + [trade] * 2
        swapped = [row[::-1] for row in first]
        for rows, deltas in ((first, [10, -4]), (swapped, [-4, 10])):
            report = panels.planner_decision(rows, rows)
            self.assertEqual(report["metrics"][-1]["wins_by_opponent"], deltas)
            self.assertFalse(report["accepted"])
            self.assertEqual(report["reasons"], ["combined_opponent_fewer_wins"])
        report = panels.planner_decision(first, swapped)
        self.assertEqual(report["metrics"][-1]["wins_by_opponent"], [3, 3])
        self.assertTrue(report["accepted"])

    def test_both_fresh_and_combined_must_pass(self):
        # A star gained on a new start can't hide a lost archived win.
        for before, after, fresh, combined in [
            ((2, 0), (1, 1), True, False),
            ((2, 0), (1, None), True, False),
            ((2, 1), (1, 3), True, False),
            ((0, 3), (1, 0), False, True),
            ((2, 1), (1, 0), True, True),
        ]:
            with self.subTest(before=before, after=after):
                trial = {"new": outcome(after[0]), "old": outcome(after[1])}
                best, _, _, steps, _, _ = plan.curriculum(
                    "parent",
                    {"new": dict(stars=before[0])},
                    {"old": outcome(before[1])},
                    {},
                    [],
                    lambda *_: (dict(changed=True), "candidate"),
                    lambda *_, trial=trial: (trial, "trial"),
                )
                metrics = steps[0]["results"]
                self.assertEqual(metrics["fresh"]["eligible"], fresh)
                self.assertEqual(metrics["combined_eligible"], combined)
                self.assertEqual(metrics["eligible"], fresh and combined)
                self.assertEqual(best, "candidate" if fresh and combined else "parent")

    def test_complete_comparison_panel_required(self):
        with self.assertRaises(ValueError):
            plan.panel_score({"old": dict(stars=1)}, {"old": outcome(0)}, {"new"})
        with self.assertRaises(ValueError):
            plan.panel_score({"old": dict(stars=1)}, {}, {"old"})


class TestReplay(unittest.TestCase):
    def test_new_lines_first_then_oldest_check(self):
        previous = [
            dict(challenges=["a", "b", "c"], recent=[], pending=[]),
            dict(challenges=["d"], recent=["a", "b", "c"], pending=[]),
            dict(challenges=["e"], recent=["d", "a"], pending=[]),
        ]
        self.assertEqual(plans.recent_challenges(previous, 3), (["e", "b", "c"], []))

    def test_burst_survives_the_replay_window_and_resume(self):
        keys = [str(i) for i in range(22)]
        previous = [dict(challenges=keys, recent=[], pending=[])]
        seen = []
        for _ in range(11):
            selected, pending = plans.recent_challenges(previous[-6:], 2)
            self.assertEqual(len(selected), 2)
            seen += selected
            previous.append(dict(challenges=[], recent=selected, pending=pending))
        self.assertEqual(seen, keys)
        self.assertEqual(previous[-1]["pending"], [])
        self.assertEqual(plans.recent_challenges(previous[-6:]), ([], []))


class TestTransfer(unittest.IsolatedAsyncioTestCase):
    async def test_unaccepted_planner_cannot_supply_feedback_for_the_heads(self):
        from tools.ai import raid_continuations as lines
        from tools.ai.test_raid_continuations import game, tree

        with tempfile.TemporaryDirectory() as tmp:
            store = Store(tmp)
            decks = Mock(steps=1, train={"fresh", "old"})
            decks.get.return_value = [dict(family="fresh", split="train")]
            source = dict(version=0, team=["a", "b", "p", "v", "original"])
            line = lines.extract("old", tree(), 3)["line"]
            original = lines.probe("old", line, game())
            alternate = lines.probe("old", line, game((1, 2), payout=lambda h: 0 if all(h) else 1))
            history = [dict(card=dict(family="old", split="train"), line=line, actor=["a", "b"])]
            pool = AsyncMock()

            def reply(task, team):
                if task["mode"] == "probe":
                    self.assertTrue(task["review"])
                    return original
                return dict(stock=dict(stars=2), line=None, labels=[])

            pool.run.side_effect = reply
            proposed = (
                "challenger",
                1,
                {"old": alternate, "fresh": outcome(2)},
                [],
                [alternate["frontier"]],
                0,
            )
            with patch.object(plan, "curriculum_async", return_value=proposed):
                feedback = await plans.train_plan(
                    store, pool, decks, 1, source, history, [], review=True
                )
            self.assertEqual(feedback["feedback_plan"], "original")
            self.assertEqual(feedback["plan"], "challenger")
            self.assertNotEqual(
                lines.training_pair(original["frontier"]),
                lines.training_pair(alternate["frontier"]),
            )
            self.assertEqual(
                store.json(feedback["pairs"]), [lines.training_pair(original["frontier"])]
            )
            with self.assertRaisesRegex(ValueError, "review option"):
                await plans.train_plan(store, pool, decks, 1, source, history, [])

    async def test_deepest_first_keeps_gradient_order(self):
        entries = [
            dict(
                card=dict(family=f, split="train"),
                actor=["p", "v"],
                line=dict(pivots=list(range(n))) if n else None,
            )
            for f, n in [("a", 0), ("b", 1), ("c", 2)]
        ]
        pool = AsyncMock()
        pool.run.return_value = outcome(2)
        result = await plans.assess(pool, entries, ["d", "v", "plan"])
        self.assertEqual(list(result), ["a", "b", "c"])
        self.assertEqual(
            [x.args[0]["card"]["family"] for x in pool.run.await_args_list], ["c", "b", "a"]
        )
        pool = AsyncMock(split_forks=True, branch_priority={"fast": 1})
        pool.run.return_value = outcome(2)
        self.assertEqual(await plans.assess(pool, entries, ["d", "v", "plan"]), result)
        self.assertEqual([x.kwargs for x in pool.run.await_args_list], [{"probe_count": 3}] * 3)

    async def test_next_check_uses_original_actor_and_current_defence_after_resume(self):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(tmp)
            decks = Mock(steps=3, train={"first", "later"})
            decks.get.side_effect = lambda split, i: [
                dict(family="first" if i == 1 else "later", split=split)
            ]
            source = dict(version=0, team=["a", "b", "p", "v", "plan"])
            next_source = dict(version=2, team=["c", "d", "p2", "v2", "plan2"])
            line = dict(pivots=[2])
            pool = AsyncMock()

            def response(task, team):
                if task["mode"] == "probe":
                    self.assertEqual(task["card"]["family"], "first")
                    self.assertEqual(task["line"], line)
                    self.assertEqual(team, ["a", "b", "p2", "v2", "plan2"])
                    return outcome(1)
                self.assertEqual(task["mode"], "fork")
                return dict(stock=dict(stars=1), line=line, labels=[])

            pool.run.side_effect = response
            with patch.object(
                plans.asyncio,
                "to_thread",
                side_effect=lambda fn, store, parent, rows: (dict(changed=False), parent),
            ):
                initial = await plans.train_plan(store, pool, decks, 1, source, [], [])
                restored = Store(tmp)
                next_plan = await plans.train_plan(restored, pool, decks, 2, next_source, [], [])
                cached = await plans.train_plan(restored, pool, decks, 2, next_source, [], [])
                with self.assertRaisesRegex(ValueError, "Changed planner pass count"):
                    await plans.train_plan(restored, pool, decks, 2, next_source, [], [], passes=2)
            self.assertEqual(next_plan["recent"], initial["challenges"])
            self.assertEqual(next_plan["pending"], [])
            self.assertEqual(next_plan, cached)
            self.assertEqual(pool.run.await_count, 3)

    async def compare(self, pairs, history=(), repeat=(1, 0)):
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(tmp)
            entries = [dict(card=dict(family=f, split="train"), actor=["a", "b"]) for f in pairs]
            feedback = dict(
                panel=store.put_json(entries),
                allowed=list(pairs),
                plan="proposed",
                baseline=store.put_json({f: dict(stars=1) for f in pairs}),
                outcomes=store.put_json({f: outcome(0) for f in pairs}),
                prior=store.put_json({f: outcome(1) for f in history}),
            )
            student = dict(
                version=2,
                team=["a", "b", "p", "v", "parent"],
                memory=store.put_json([dict(family=f) for f in pairs]),
            )
            controls = [["x", "y"], ["z", "w"]]
            blocks = {
                n: [dict(family=f"next{n}/{i}", split="train") for i in range(4)] for n in [3, 4]
            }
            decks = Mock(steps=4, train={c["family"] for rows in blocks.values() for c in rows})
            decks.get.side_effect = lambda split, i: blocks[i]
            pool = AsyncMock()

            def outcome_pair(task, team):
                f = task["card"]["family"]
                self.assertEqual(team[2:], ["p", "v", "parent", "p", "v", "proposed"])
                if f in pairs:
                    return [dict(stars=s) for s in pairs[f]]
                self.assertIn(team[:2], controls)
                self.assertEqual(task["mode"], "match")
                self.assertTrue(task["pair"])
                return [
                    dict(stars=s, stop="terminal")
                    for s in ((1, 0) if f.startswith("next3") else repeat)
                ]

            pool.run.side_effect = outcome_pair
            await plans.transfer(store, pool, student, feedback, decks, controls)
            report = student["transfer"]
            self.assertEqual(pool.run.await_count, len(pairs) + (16 if report["qualified"] else 0))
            if report["qualified"]:
                self.assertEqual(store.find("planner-check/2/schedule")["blocks"], [3, 4])
                self.assertEqual(store.find("planner-check/2/decision"), report["forward"])
            self.assertEqual(student["team"][4], "proposed" if report["accepted"] else "parent")
            return report

    async def test_first_block_gain_cannot_hide_a_second_block_loss(self):
        report = await self.compare({"a": (1, 0)}, repeat=(0, 1))
        self.assertTrue(report["qualified"])
        self.assertFalse(report["accepted"])
        self.assertIn("second_fewer_wins", report["forward"]["reasons"])

    async def test_split_forward_matches_preserve_cards_actors_sides_and_unfinished_games(self):
        controls = [["x", "y"], ["z", "w"]]
        cards = [
            dict(
                family=f"map{i}",
                split="train",
                position=dict(units=[dict(own=True, kind="unit")] * size),
            )
            for i, size in enumerate([2, 1, 3, 10])
        ]
        decks = Mock(steps=4, train={c["family"] for c in cards})
        decks.get.side_effect = lambda split, i: cards[:2] if i == 3 else cards[2:]
        pool = AsyncMock(split_forks=True, branch_priority={"fast": 2}, slots=list(range(4)))

        def result(task, team, *, prefer_fast):
            self.assertTrue(prefer_fast)
            self.assertNotIn("pair", task)
            i = cards.index(task["card"])
            k = controls.index(team[:2])
            side = ["old", "new"].index(team[4])
            if (i, k, side) == (1, 1, 0):
                return dict(stars=None, stop="repetition")
            return dict(stars=(i + 2 * k + side) % 4, stop="terminal")

        pool.run.side_effect = result
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(tmp)
            student = dict(version=2, team=["a", "b", "p", "v", "old"], memory=store.put_json([]))
            report = await plans.forward_check(
                store, pool, student, dict(allowed=[], plan="new"), decks, controls
            )
            self.assertEqual(pool.run.await_count, 16)
            self.assertEqual(pool.run.await_args_list[0].args[0]["card"], cards[-1])
            self.assertEqual(
                store.json(report["scores"]),
                [[[0, 1], [2, 3]], [[1, 2], [-1, 0]], [[2, 3], [0, 1]], [[3, 0], [1, 2]]],
            )

    async def test_forward_check_rejects_repeated_or_seen_starts_before_matches(self):
        with tempfile.TemporaryDirectory() as tmp:
            s = Store(tmp)
            student = dict(
                version=2,
                team=["a", "b", "p", "v", "old"],
                memory=s.put_json([dict(family="seen")]),
            )
            pool = AsyncMock()
            for bad in ["seen", "fit", "other"]:
                decks = Mock(steps=4, train={bad, "other"})
                decks.get.side_effect = [[dict(family=f, split="train")] for f in [bad, "other"]]
                with self.assertRaisesRegex(ValueError, "Repeated"):
                    await plans.forward_check(
                        s,
                        pool,
                        student,
                        dict(allowed=["fit"], plan="new"),
                        decks,
                        [["x", "y"], ["z", "w"]],
                    )
            pool.run.assert_not_awaited()

    async def test_only_a_settled_loss_converted_by_the_plan_counts(self):
        for before in [None, 0, 2]:
            with self.subTest(before=before):
                report = await self.compare({"a": (before, 0), "b": (2, 1)})
                self.assertTrue(report["eligible"])
                self.assertEqual(report["kept"], int(before == 2))
                self.assertEqual(report["already_won"], int(before == 0))
                self.assertEqual(report["unsettled_before"], int(before is None))
                self.assertEqual(report["accepted"], before == 2)

    async def test_archive_gain_cannot_hide_regression_after_head_update(self):
        report = await self.compare({"a": (0, 1), "b": (2, 0)}, history=["b"])
        self.assertTrue(report["combined_eligible"])
        self.assertFalse(report["fresh"]["eligible"])
        self.assertEqual(report["kept"], 1)
        self.assertFalse(report["accepted"])


if __name__ == "__main__":
    unittest.main()
