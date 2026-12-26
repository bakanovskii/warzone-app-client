"""Verify the boundary between native outcomes, optimizer input and free games."""

import asyncio
import tempfile
import unittest
from pathlib import Path
from unittest.mock import AsyncMock

from tools.ai.raid_flow import outcome_transfer
from tools.ai.raid_flow import update_review as review
from tools.ai.raid_flow.native import LEAGUE
from tools.ai.raid_flow.store import Store, fingerprint


class ReviewTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        root = self.enterContext(tempfile.TemporaryDirectory())
        self.store = Store(Path(root))
        self.parent = dict(version=4, team=["attack", "leaf", "policy", "value", "plan"])
        self.actor = ["historical", "historical-leaf"]
        self.proposal = dict(
            parent=fingerprint(self.parent),
            team=["new", "new-leaf", "new-policy", "new-value", "plan"],
            adam="first",
            samples="same",
            comparisons="same",
        )
        self.small = dict(
            self.proposal,
            team=["new", "new-leaf", "small-policy", "small-value", "plan"],
            adam="second",
        )

    def record(self, i, stars):
        f = str(i)
        card = dict(split="train", family=f)
        target = dict(stock_index=0, selected_index=2, inputs=[[1], [2], [3]], visits=[1, 0, 95])
        game = dict(
            card,
            attack=fingerprint(self.actor),
            model=fingerprint([LEAGUE, *self.parent["team"][2:]]),
            stars=stars,
            stop="terminal" if stars is not None else "turn_limit",
            frames=[dict(reply=1), dict(reply=2, search_target=target)],
        )
        return dict(
            family=f,
            row=self.store.put_json(dict(defence=game)),
            card=self.store.put_json(card),
            actor_version=4,
            step=5,
            defence_actor=self.actor,
        )

    def test_confirmed_stock_win_corrects_only_the_two_visits_during_fit(self):
        rec = self.record(1, 0)
        pair = dict(
            family="1",
            split="train",
            verified=True,
            better_stars=0,
            worse_stars=2,
            policy_better=[1],
            policy_worse=[3],
        )
        proof = dict(
            status="verified",
            card=rec["card"],
            row=rec["row"],
            pair=pair,
            reply=2,
            stock_stars=0,
            teacher_stars=2,
            target=dict(family="1", reply=2, stock_index=0, selected_index=2),
        )
        rec["outcome_test"] = self.store.put_json(proof)
        row = self.store.json(rec["row"])
        allowed, signals = set(), []
        args = (self.store, self.parent, [rec], {"1"}, [[row], [row]], signals, allowed)
        for _ in range(2):
            tally = review.verified_inputs(*args)
            self.assertEqual(tally, dict(verified=1, stock_better=1, reordered=1))
        self.assertEqual(signals, [pair])
        self.assertEqual(allowed, {"1"})
        root = ("1", [[1], [2], [3]], [1, 0, 95], 0.125)
        updated = review.ordered_roots([row["defence"]], [root])
        self.assertEqual(updated, [("1", root[1], [95, 0, 1], 0.125)])
        self.assertEqual(root[2], [1, 0, 95])
        self.assertNotIn("verified_order", self.store.json(rec["row"])["defence"])
        for change in (dict(card="other"), dict(row="other"), dict(stock_stars=1)):
            rec["outcome_test"] = self.store.put_json(dict(proof, **change))
            with self.assertRaisesRegex(ValueError, "Changed outcome source"):
                review.verified_inputs(*args)
        rec["outcome_test"] = self.store.put_json(dict(proof, pair=dict(pair, policy_better=[3])))
        with self.assertRaisesRegex(ValueError, "Changed outcome features"):
            review.verified_inputs(*args)

    def test_review_excludes_wrong_opponents_splits_and_parents(self):
        rec = self.record(1, 0)
        for change in (
            dict(defence_actor=self.parent["team"][:2]),
            dict(actor_version=3),
            dict(step=6),
            dict(card=self.store.put_json(dict(family="1", split="tune"))),
        ):
            with self.assertRaisesRegex(ValueError, "Unbound defence review"):
                review.checked_game(self.store, self.parent, dict(rec, **change), {"1"})

    async def play(self, before, full, retry):
        rows = [self.record(i, stars) for i, stars in enumerate(before)]
        pool = AsyncMock()
        pool.run.side_effect = [
            dict(stars=s, stop="terminal" if s is not None else "repetition") for s in full + retry
        ]
        refit = AsyncMock(return_value=self.small.copy())
        chosen = await review.choose(
            self.store,
            pool,
            self.parent,
            rows,
            {r["family"] for r in rows},
            self.proposal.copy(),
            refit,
        )
        if retry:
            refit.assert_awaited_once_with(0.25)
        else:
            refit.assert_not_awaited()
        self.assertEqual(pool.run.await_count, len(full + retry))
        for task in pool.run.await_args_list:
            self.assertEqual(task.args[1][:2], self.actor)
            self.assertEqual(task.args[1][-1], "plan")
        return chosen

    async def test_retry_carries_its_own_adam_only_for_dominating_result(self):
        chosen = await self.play([0, 2, None], [1, 1], [0, 1])
        self.assertEqual(chosen["adam"], "second")
        self.assertEqual(chosen["update_review"]["scale"], 0.25)
        self.assertEqual(chosen["update_review"]["before"], [0, 2])
        for scores in ([0, 2, 2], [0, 0, 3], [0, 0, None], [1, 0, 0]):
            chosen = await self.play([0, 1, 1], [1, 0, 0], list(scores))
            self.assertEqual(chosen["adam"], "first")
            self.assertEqual(chosen["update_review"]["scale"], 1.0)

    async def test_skip_retries_and_reject_changes_to_the_attack(self):
        await self.play([1, 2], [], [])
        await self.play([0, 2], [0, 1], [])
        self.small["team"][0] = "different"
        with self.assertRaisesRegex(ValueError, "Mismatched defence retry"):
            await self.play([0], [1], [0])

    async def test_audit_cannot_inject_targets_or_count_equivalent_holds_as_rescues(self):
        rec = dict(self.record(1, 0), refresh=False)
        row = self.store.json(rec["row"])
        game = row["defence"]
        game.update(digest="original")
        game["frames"][1].update(stock=4, played=4, policy_inputs=[1])
        rec["row"] = self.store.put_json(row)
        menu = dict(
            family="1",
            split="train",
            reply=2,
            inputs=[[1], [2], [3]],
            scores=[0, 0, 2],
            actions=[4, 5, 6],
            sources=[0, 1, 2],
            digests=["original", "equivalent", "loss"],
        )
        proof = dict(
            status="verified",
            row=rec["row"],
            card=rec["card"],
            reply=2,
            random_reply=True,
            menu=menu,
        )
        rec["outcome_test"] = self.store.put_json(proof)
        args = (self.store, self.parent, [rec], {"1"}, [[row]])
        counts = review.menu_inputs(*args, "audit")
        self.assertNotIn("verified_menu", game)
        self.assertEqual(counts["holds"], 1)
        self.assertEqual(counts["ties_at_best"], 1)
        pool = AsyncMock()
        pool.run.return_value = dict(stars=0, stop="terminal")
        check = await outcome_transfer.replay(
            self.store, pool, self.parent, [rec], {"1"}, [self.small["team"][2:]]
        )
        self.assertEqual(check["summary"][0]["rescued"], 0)
        self.assertEqual(check["summary"][0]["retained"], 1)
        for change in (
            dict(card="replaced"),
            dict(row="replaced"),
            dict(reply=1),
            dict(menu=dict(menu, digests=["replaced", "equivalent", "loss"])),
            dict(menu=dict(menu, scores=[0, 0, 0])),
        ):
            rec["outcome_test"] = self.store.put_json(dict(proof, **change))
            with self.assertRaises(ValueError):
                review.menu_inputs(*args, "train")

    async def test_transfer_revisits_real_opponents_and_tracks_forgetting_without_training(self):
        student = dict(self.parent, version=0)
        for i in range(1, 10):
            self.store.record(f"students/{i - 1}", student)
            b, t = (0, 3) if i == 7 else (1, 0)
            rec = dict(self.record(i, b), step=i, actor_version=i - 1)
            rec["outcome_test"] = self.store.put_json(
                dict(
                    status="verified",
                    row=rec["row"],
                    card=rec["card"],
                    stock_stars=b,
                    teacher_stars=t,
                )
            )
            block = dict(snapshot=fingerprint(student), records=[rec], verify_defence=True)
            self.store.record(f"samples/{i}", block)
            student = dict(
                self.parent,
                version=i,
                parent=fingerprint(student),
                samples=fingerprint([rec]),
                updates=dict(outcomes=dict(verified=1)),
            )
        student["team"] = self.small["team"]
        pool = AsyncMock()
        entered = set()
        ready = asyncio.Event()

        async def play(task, team):
            family = task["card"]["family"]
            entered.add(family)
            if entered == {"9", "7", "1"}:
                ready.set()
            await asyncio.wait_for(ready.wait(), timeout=2)
            return {
                "9": dict(stop="terminal", stars=0),
                "7": dict(stop="terminal", stars=2),
                "1": dict(stop="turn_limit", stars=None),
            }[family]

        pool.run.side_effect = play
        train = {str(i) for i in range(1, 10)}
        audit = await outcome_transfer.after_fit(self.store, pool, student, train)
        self.assertEqual([v["step"] for v in audit.values()], [9, 7, 1])
        self.assertEqual(audit["0"]["rescued"], 1)
        self.assertEqual(audit["2"]["retained"], 0)
        self.assertEqual(audit["2"]["stars_saved"], -2)
        self.assertEqual(audit["8"]["missing"], 1)
        self.assertEqual(audit["8"]["rescued"], 0)
        self.assertEqual(audit["8"]["stars_saved"], 0)
        for call in pool.run.await_args_list:
            self.assertEqual(call.args[1], self.actor + self.small["team"][2:])
            self.assertEqual(call.args[0]["mode"], "match")
        for changes in (dict(parent="unrelated"), dict(samples="other")):
            with self.assertRaisesRegex(ValueError, "transfer"):
                await outcome_transfer.after_fit(self.store, pool, dict(student, **changes), train)
