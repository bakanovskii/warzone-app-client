"""Regression tests for planner losses with no pre-existing teacher line."""

import asyncio
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import AsyncMock, Mock, patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_continuations
from tools.ai import raid_plan_update as plan
from tools.ai.raid_flow import plans, preservation, recovery
from tools.ai.raid_flow.pool import Pool
from tools.ai.raid_flow.store import Store, encode
from tools.ai.test_raid_continuations import game


def model(scale):
    return dict(
        format="warzone-raid-plan-policy-v1",
        output_bias=[0.0],
        hidden=[dict(weights=[0, 1] + [0] * 159, bias=0, output=[scale])],
    )


def play(steps):
    # Only the second decision saves the game. The reference ranks 2 first.
    commands = [{"replay": s["offer"]} if isinstance(s, dict) else s for s in steps]
    result, path = game(payout=lambda h: 0 if h[1] == 2 else 1)(commands + ["stock"] * 3)
    for frame in path:
        frame["line_course"] = "tactical"
        frame["line_offered"] = True
        for item in frame["plan"]["offers"]:
            item["inputs"][-7] = 1
            item["logit"] = -item["action"]
    return result, path[: len(steps)]


class TestRecovery(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.store = Store(temp.name)
        self.reference = self.store.put(encode(model(1)))
        self.key = self.store.put(encode(model(-1)))
        self.entry = dict(card=dict(family="f", split="train"), actor=["a", "b"], line=None)
        self.defence = ["p", "v", self.key]
        self.free = play([])[0]
        self.win = play(["stock", dict(offer=dict(stock=0, action=2))])[0]
        self.pool = AsyncMock()
        self.pool.run.side_effect = self.run_branch

    def run_branch(self, task, team):
        self.assertEqual(self.entry["actor"] + self.defence, team)
        self.assertIsNone(task["teacher"])
        self.assertEqual(task["mode"], "branch")
        return play(task["steps"])

    async def review(self, budget=3):
        return await recovery.review(
            self.store, self.pool, self.entry, self.defence, self.reference, self.free, budget
        )

    async def test_real_candidate_prefix_and_single_correction_only(self):
        one = await self.review(1)
        self.assertNotIn("label", one)
        self.assertEqual(one["attempts"][0]["reply"], 1)
        full = await self.review()
        self.assertEqual(len(full["attempts"]), 3)
        self.assertEqual(full["label"]["reply"], 2)
        self.assertEqual(full["label"]["prefix"], [])
        self.assertEqual(full["label"]["branch_digest"], self.win["digest"])
        self.assertEqual(full["label"]["stock_digest"], self.free["digest"])
        trial = dict(free=self.free, frontier=None, recovery=full)
        rows = plan._repairs(self.reference, self.key, {"f": self.win}, {"f": trial})
        self.assertEqual(rows, [full["label"]])
        with self.assertRaises(ValueError):
            plan.head_targets(rows, [], {"f"})
        for key in ["planner", "reference"]:
            changed = dict(trial, recovery=full | {key: "another"})
            with self.assertRaises(ValueError):
                plan._repairs(self.reference, self.key, {"f": self.win}, {"f": changed})
        changed = deepcopy(trial)
        changed["recovery"]["label"]["branch_digest"] = "0" * 64
        with self.assertRaises(ValueError):
            plan._repairs(self.reference, self.key, {"f": self.win}, {"f": changed})

    async def test_train_only_bound_to_the_actual_candidate_and_native_outcome(self):
        for budget in (True, 0, 5, -1):
            with self.assertRaises(ValueError):
                await self.review(budget)
        self.entry["card"]["split"] = "valid"
        with self.assertRaises(ValueError):
            await self.review()
        self.pool.run.assert_not_awaited()
        self.entry["card"]["split"] = "train"
        self.defence[-1] = self.store.put(encode(model(-2)))
        with self.assertRaisesRegex(ValueError, "match challenger"):
            await self.review()
        self.free["digest"] = "bad"
        with self.assertRaisesRegex(ValueError, "baseline"):
            await self.review()

    async def test_reject_changed_prefix_wrong_command_and_unverified_memory(self):
        _, frames = play(["plan_trace"] * 3)
        for i, key, value in [(0, "after", [1]), (1, "played", 1), (1, "line_offered", False)]:
            child, path = play(["stock", dict(offer=dict(stock=0, action=2))])
            path[i][key] = value
            self.pool.run.side_effect = None
            self.pool.run.return_value = child, path
            with self.assertRaises(ValueError):
                await recovery.replay(self.pool, self.entry["card"], [], self.free, frames, 1, 2)

    async def test_lost_ordinary_win_drives_another_fit_without_changing_free_score(self):
        decks = Mock(steps=1, train={"f"})
        decks.get.return_value = [self.entry["card"]]
        team = self.entry["actor"] + ["p", "v", self.reference]
        state = dict(team=team, version=0)
        final = self.store.put(encode(model(2)))
        fits = []

        def propose(store, source, rows):
            fits.append((source, rows))
            return dict(changed=True), self.key if len(fits) == 1 else final

        def run(task, chosen):
            if task["mode"] == "fork":
                return dict(stock=self.win, labels=[], line=None)
            if task["mode"] == "probe":
                result = self.free if chosen[-1] == self.key else self.win
                return dict(free=result, frontier=None, status="ordinary", exact=False, forced=[])
            return self.run_branch(task, chosen)

        self.pool.run.side_effect = run
        args = (self.store, self.pool, decks, 1, state, [], [])
        with patch.object(plans, "propose", side_effect=propose):
            result = await plans.train_plan(*args, passes=2, recovery_budget=3)
            self.assertEqual(result, await plans.train_plan(*args, passes=2, recovery_budget=3))
            with self.assertRaisesRegex(ValueError, "Changed recovery budget"):
                await plans.train_plan(*args, passes=2)
        self.assertEqual(len(fits), 2)
        self.assertEqual(fits[1][0], self.key)
        self.assertTrue(fits[1][1][0]["recovered"])
        earlier, last = result["history"]
        self.assertEqual(earlier["results"]["lost"], 1)
        self.assertEqual(earlier["recovery_labels"], 1)
        self.assertEqual(last["recovery_checks"], 0)
        self.assertEqual(self.store.json(result["pairs"]), [])
        self.assertEqual(result["feedback_plan"], self.reference)
        self.assertEqual(result["chosen"], 2)

    async def test_constrained_pass_rechecks_a_winning_suffix_and_rejects_a_prompt(self):
        trial = dict(free=self.free, recovery=await self.review())
        repair = trial["recovery"]["label"]
        path = await preservation.winning_path(self.pool, self.entry, self.defence, trial, repair)
        self.assertEqual(path["digest"], self.win["digest"])
        self.assertEqual([x["chosen"] for x in path["items"]], [0, 2, 0])
        self.assertEqual([x["fix"] for x in path["items"]], [False, True, False])

        def altered(task, team):
            outcome, frames = self.run_branch(task, team)
            if outcome == self.win:
                frames[-1]["played"] = 2
            return outcome, frames

        self.pool.run.side_effect = altered
        with self.assertRaisesRegex(ValueError, "Unexpected prompt"):
            await preservation.winning_path(self.pool, self.entry, self.defence, trial, repair)
        self.entry["card"]["split"] = "tune"
        with self.assertRaisesRegex(ValueError, "TRAIN"):
            await preservation.winning_path(self.pool, self.entry, self.defence, trial, repair)

    def test_exact_path_fit_requires_more_complete_paths(self):
        # A small independent parameter can fix a weak choice. Reversing the
        # very same menu in two paths cannot improve both at once.
        parent = model(1)
        parent["hidden"][0]["weights"][:2] = [1, -0.003]
        parent["hidden"][0]["bias"] = 1.0
        keep = dict(menu=[[1, 0] + [0] * 159, [0, 0] + [0] * 159], chosen=0, fix=False)
        change = dict(menu=[[0, 1] + [0] * 159, [0, 0] + [0] * 159], chosen=0, fix=True)
        stable = dict(family="a", items=[keep])
        repair = dict(family="b", items=[keep, change, keep])
        child, stats = preservation.fit(parent, [stable, repair], steps=32)
        self.assertNotEqual(child, parent)
        self.assertEqual((stats["paths_before"], stats["paths_after"]), (1, 2))
        conflict = dict(family="a", items=[dict(change, chosen=1, fix=False)])
        self.assertEqual(preservation.fit(parent, [conflict, repair], steps=32)[0], parent)
        with self.assertRaisesRegex(ValueError, "Invalid fit"):
            preservation.fit(parent, [stable, stable])

    async def test_rescue_finishes_during_another_fork_and_full_traces_are_reused(self):
        _, root = play(["plan_trace"] * 3)
        _, path = play(["stock", dict(offer=dict(stock=0, action=2)), "plan_trace"])
        row = dict(
            raid_continuations._label("f", root[1], path[1], self.free, self.win),
            source="direct",
            parent=0,
        )
        finished = asyncio.Event()
        team = self.entry["actor"] + self.defence
        decks = Mock(steps=1, train={"f", "other"})
        decks.get.return_value = [self.entry["card"], dict(family="other", split="train")]
        slot = AsyncMock()

        async def replay(key, task, weights):
            self.assertTrue(task["full_trace"])
            self.assertEqual(task["card"], self.entry["card"])
            result = self.run_branch(task, weights)
            if result[0] == self.win:
                finished.set()
            return dict(data=result, seconds=1)

        slot.side_effect = replay
        queue = Pool(self.store, "sig", [("pc", slot)], split_forks=True)
        queue.start()
        self.addAsyncCleanup(queue.close)
        run = queue.run

        async def search(task, weights):
            if task["mode"] != "fork":
                return await run(task, weights)
            if task["card"]["family"] == "other":
                await asyncio.wait_for(finished.wait(), 2)
                return dict(stock=self.free, labels=[], line=None)
            return dict(stock=self.free, labels=[row], line=None)

        with (
            patch.object(queue, "run", search),
            patch(
                "tools.ai.raid_star_step._fit", return_value=(model(-1), dict(changed=False))
            ) as fit,
        ):
            result = await plans.train_plan(
                self.store,
                queue,
                decks,
                1,
                dict(team=team, version=0),
                [],
                [team[:2]],
                recovery_budget=1,
                preserve_wins=True,
            )
        self.assertEqual(slot.await_count, 2)
        self.assertEqual(fit.call_count, 1)
        self.assertEqual(self.store.json(result["direct"]), [row])
        self.assertEqual(
            [e["card"]["family"] for e in self.store.json(result["panel"])], result["fresh"]
        )

    async def test_early_replay_cannot_promote_a_bad_suffix_or_an_ordinary_win(self):
        out = dict(stock=self.win, labels=[], line=None)
        limit = asyncio.Semaphore(1)
        await preservation.prepare_rescue(self.pool, self.entry, self.defence, out, limit)
        self.pool.run.assert_not_awaited()
        _, root = play(["plan_trace"] * 3)
        _, path = play(["stock", dict(offer=dict(stock=0, action=2)), "plan_trace"])
        row = dict(
            raid_continuations._label("f", root[1], path[1], self.free, self.win),
            source="direct",
            parent=0,
            branch_digest="wrong",
        )
        with self.assertRaisesRegex(ValueError, "Changed winning continuation"):
            await preservation.prepare_rescue(
                self.pool, self.entry, self.defence, dict(out, stock=self.free, labels=[row]), limit
            )

    async def test_first_direct_rescue_preserves_full_suffix_and_existing_wins(self):
        fix = (await self.review())["label"]
        row = dict(fix, source="direct", parent=0)
        keep = dict(self.entry, card=dict(family="prior", split="train"))
        tasks = []

        def replay(task, team):
            tasks.append(task)
            result, frames = self.run_branch(task, team)
            if task["card"]["family"] == "prior":
                result = self.win
            # One additional late decision beyond the scripted reply horizon.
            while len(frames) < 193:
                frames.append(dict(frames[-1], reply=len(frames) + 1))
            return result, frames

        self.pool.run.side_effect = replay
        args = (
            self.store,
            self.pool,
            [self.entry, keep],
            self.defence,
            {"f": self.free, "prior": self.win},
        )
        with patch(
            "tools.ai.raid_star_step._fit", return_value=(model(1), dict(changed=True))
        ) as fit:
            stats, _ = await preservation.direct_paths(*args, [row])
            self.assertTrue(stats["full_paths"])
            moves = fit.call_args.args[1]
            self.assertEqual(len(moves), 386)
            self.assertEqual(sum(a != b for _, a, b in moves), 1)
            self.assertTrue(all(t["full_trace"] for t in tasks))
        with self.assertRaisesRegex(ValueError, "Changed winning continuation"):
            await preservation.direct_paths(*args, [dict(row, branch_digest="wrong")])
        self.assertIsNone(await preservation.direct_paths(*args, [dict(row, heads_only=True)]))

    async def test_two_required_interventions_use_pre_action_menus_and_whole_suffix(self):
        steps = [
            dict(offer=dict(stock=0, action=1)),
            dict(offer=dict(stock=0, action=2)),
            "plan_trace",
        ]
        win, frames = play(steps)
        line = dict(pivots=[0, 1], frames=frames[:2], teacher=win)
        entry = dict(self.entry, line=line)
        seen = []

        def replay(task, team):
            seen.append(task.get("trace_pivots"))
            result, path = self.run_branch(task, team)
            for frame in path:
                if frame["played"] != frame["stock"]:
                    frame.pop("plan")
            return result, path

        self.pool.run.side_effect = replay
        args = (self.store, self.pool, [entry], self.defence, {"f": self.free}, [])
        with patch(
            "tools.ai.raid_star_step._fit", return_value=(model(1), dict(changed=True))
        ) as fit:
            stats, _ = await preservation.direct_paths(*args, sequences=[entry])
            self.assertEqual(self.store.json(stats["targets"]), [])
            self.assertEqual(self.store.json(stats["sequences"]), [entry])
            self.assertEqual(seen, [None, None, [0, 1]])
            self.assertEqual(
                [(a, b) for _, a, b in fit.call_args.args[1]], [(0, 1), (0, 2), (0, 0)]
            )

        free = play(["plan_trace"] * 3)
        for bad in (
            dict(pivots=[1, 0]),
            dict(teacher=dict(win, digest="changed")),
            dict(frames=[dict(frames[0], after=[]), frames[1]]),
            dict(frames=[frames[0], dict(frames[1], line_course="garrison")]),
        ):
            with self.assertRaises(ValueError):
                await preservation.sequence_moves(
                    self.pool, dict(entry, line=dict(line, **bad)), self.defence, free
                )
        unseen = dict(entry, line=dict(line, frames=[dict(frames[0], played=42), frames[1]]))
        self.assertIsNone(await preservation.sequence_moves(self.pool, unseen, self.defence, free))
        with self.assertRaises(ValueError):
            await preservation.direct_paths(*args, sequences=[dict(entry, actor=["x", "y"])])
        with self.assertRaises(ValueError):
            await preservation.direct_paths(*args, sequences=[entry], anchors=[entry])

    def test_rechecked_sequence_uses_current_evidence_and_never_a_stale_suffix(self):
        entry = dict(self.entry, line=dict(pivots=[1, 2], frames=[0, 1, 2], teacher=self.free))
        trial = dict(
            status="verified",
            free=self.free,
            forced=[0, 1],
            suffix_exact=True,
            evidence=[dict(reply=1, before=self.free), dict(reply=2, after=self.win)],
        )
        self.assertEqual(
            plans.rechecked_line(entry, trial)["line"],
            dict(pivots=[0, 1], frames=[0, 1], teacher=self.win),
        )
        for bad in (dict(status="free_win"), dict(suffix_exact=False), dict(forced=[0])):
            self.assertIsNone(plans.rechecked_line(entry, dict(trial, **bad)))
        with self.assertRaises(ValueError):
            plans.rechecked_line(entry, dict(trial, forced=[0, 2]))

    async def test_archived_retry_can_recover_at_a_different_reply_without_a_fresh_label(self):
        free, ordinary = play(["plan_trace"] * 3)
        win, fixed = play(["plan_trace", dict(offer=dict(stock=0, action=2)), "plan_trace"])
        row = dict(
            raid_continuations._label("f", ordinary[1], fixed[1], free, win),
            source="pupil",
            prefix=[],
            off_pivot=True,
        )
        current = dict(
            status="verified",
            free=free,
            exact=False,
            suffix_exact=False,
            frontier=row,
            forced=[1],
            evidence=[dict(reply=2, before=free, after=win)],
        )
        old = [dict(self.entry, line=dict(pivots=[2]))]
        source = dict(safety=dict(retry=[self.store.put_json(self.entry)]))
        historic = {"f": current}
        retries = plans.archived_retries(self.store, source, old, historic)
        self.assertEqual(retries, historic)
        for bad in (dict(actor=["x", "y"]), dict(card=dict(self.entry["card"], layout=0))):
            self.assertFalse(
                plans.archived_retries(self.store, source, [dict(old[0], **bad)], historic)
            )
        args = (self.store, self.pool, old, self.defence, {"f": free}, [])
        with patch(
            "tools.ai.raid_star_step._fit", return_value=(model(1), dict(changed=True))
        ) as fit:
            stats, _ = await preservation.direct_paths(*args, retries=retries)
        self.assertEqual(self.store.json(stats["targets"]), [row])
        self.assertEqual([(a, b) for _, a, b in fit.call_args.args[1]], [(0, 0), (0, 2), (0, 0)])
        with self.assertRaisesRegex(ValueError, "conditional evidence"):
            await preservation.direct_paths(*args, retries={"f": dict(current, forced=[0])})
        with self.assertRaisesRegex(ValueError, "Unbound planner retry"):
            await preservation.direct_paths(
                *args, retries={"f": dict(current, frontier=dict(row, verified=False))}
            )

    async def test_anchors_recheck_limits_on_current_heads_and_exclude_other_splits(self):
        free, ordinary = play(["plan_trace"] * 3)
        win, fixed = play(["plan_trace", dict(offer=dict(stock=0, action=2)), "plan_trace"])
        label = dict(
            raid_continuations._label("f", ordinary[1], fixed[1], free, win),
            source="direct",
            parent=0,
        )
        prior = dict(card=dict(family="prior", split="train"), actor=self.entry["actor"])
        cap = dict(card=dict(family="cap", split="train"), actor=self.entry["actor"], limit=1)
        parent = dict(
            safety=dict(wins=[self.store.put_json(prior)], limits=[self.store.put_json(cap)])
        )
        with self.assertRaises(ValueError):
            plans.preservation_anchors(self.store, parent, {"prior"}, set(), 1)
        train = {"f", "prior", "cap"}
        self.assertEqual(plans.preservation_anchors(self.store, parent, train, {"prior"}, 1), [cap])
        anchors = plans.preservation_anchors(self.store, parent, train, {"f"}, 1)
        with patch(
            "tools.ai.raid_star_step._fit", return_value=(model(1), dict(changed=True))
        ) as fit:
            stats, _ = await preservation.direct_paths(
                self.store,
                self.pool,
                [self.entry],
                self.defence,
                {"f": self.free},
                [label],
                anchors=anchors,
            )
        # Both replay at one star. Only the cap remains true.
        self.assertEqual(stats["retained"], 1)
        self.assertEqual(len(fit.call_args.args[1]), 6)
        self.assertEqual(sum(a != b for _, a, b in fit.call_args.args[1]), 1)

    async def test_unchanged_planner_still_rechecks_head_losses_on_next_phase(self):
        student = dict(version=2, team=["a", "b", *self.defence])
        entry = dict(card=self.entry["card"], actor=self.entry["actor"])
        feedback = dict(
            panel=self.store.put_json([entry]),
            allowed=["f"],
            plan=self.key,
            baseline=self.store.put_json({"f": self.win}),
            outcomes=self.store.put_json({"f": dict(free=self.win)}),
        )
        self.pool.run.side_effect = None
        self.pool.run.return_value = self.free
        decks = Mock(steps=3, train={"f", "new"})
        decks.get.return_value = [dict(family="new", split="train")]
        await plans.transfer(self.store, self.pool, student, feedback, decks, [])
        self.assertNotIn("transfer", student)
        self.assertEqual(student["head_check"]["dropped"], ["f"])
        self.assertEqual(self.store.json(student["win_review"][0]), entry)
        self.store.record(
            "plans/1", dict(challenges=[], recent=[], pending=[], direct=self.store.put_json([]))
        )
        self.pool.run.return_value = dict(stock=self.free, labels=[], line=None)
        with patch.object(plans, "propose", return_value=(dict(changed=False), self.key)):
            phase = await plans.train_plan(self.store, self.pool, decks, 2, student, [], [])
        self.assertEqual(phase["fresh"], ["new"])
        self.assertEqual(phase["reviewed"], ["f"])
        self.assertEqual(self.pool.run.call_args.args[0], dict(card=entry["card"], mode="fork"))
        self.assertEqual(self.pool.run.call_args.args[1], student["team"])
        self.pool.run.return_value = self.win
        await plans.transfer(self.store, self.pool, student, phase, decks, [])
        self.assertEqual(student["head_check"]["restored"], ["f"])
        self.assertEqual(student["win_review"], [])

    def test_refork_supersedes_stale_targets_even_without_a_new_label(self):
        labels = [dict(family=f) for f in ("a", "b", "c")]
        first = dict(direct=self.store.put_json(labels))
        next_phase = dict(direct=self.store.put_json([]), reviewed=["b"])
        new = dict(family="c", current=True)
        bank = plans.replay_bank(self.store, [first, next_phase], {"c"}, [new])
        self.assertEqual(bank, [labels[0], new])

    async def test_refork_preserves_entire_winning_line_until_it_can_be_probed(self):
        entry = dict(card=self.entry["card"], actor=self.entry["actor"])
        key = self.store.put_json(entry)
        student = dict(version=0, team=["a", "b", *self.defence], win_review=[key])
        decks = Mock(steps=1, train={"f", "new"})
        decks.get.return_value = [dict(family="new", split="train")]
        line = dict(pivots=[3, 4], teacher=self.win)
        self.pool.run.side_effect = [
            dict(stock=self.free, labels=[], line=None),
            dict(stock=self.free, labels=[], line=line),
        ]
        with patch.object(plans, "propose", return_value=(dict(changed=False), self.key)):
            phase = await plans.train_plan(self.store, self.pool, decks, 1, student, [], [])
        self.assertEqual(phase["fresh"], ["new"])
        self.assertEqual(phase["reviewed"], ["f"])
        recent, pending = plans.recent_challenges([phase])
        self.assertFalse(pending)
        self.assertEqual(len(recent), 1)
        challenge = self.store.json(recent[0])
        self.assertEqual(challenge["actor"], entry["actor"])
        self.assertEqual(challenge["line"], line)
        self.assertEqual(self.store.json(phase["pairs"]), [])

        # A burst of four other challenges can defer the line for a phase.
        # It must not be added a second time through the ordinary retry list.
        busy = [
            self.store.put_json(dict(entry, card=dict(family=str(i), split="train"), line=line))
            for i in range(4)
        ]
        decks.train.update(str(i) for i in range(4))
        decks.steps = 3
        self.pool.run.side_effect = [dict(stock=self.free, labels=[], line=None)]
        extended = dict(phase, challenges=busy + recent)
        lookup = self.store.find
        with (
            patch.object(
                self.store, "find", side_effect=lambda k: extended if k == "plans/1" else lookup(k)
            ),
            patch.object(plans, "assess", return_value={}),
            patch.object(plans, "propose", return_value=(dict(changed=False), self.key)),
        ):
            later = await plans.train_plan(self.store, self.pool, decks, 2, student, [], [])
        self.assertEqual(later["pending"], recent)
        self.assertEqual(later["waiting"], [key])
        self.assertFalse(later["challenges"])
        self.assertEqual(plans.recent_challenges([extended, later])[0][0], recent[0])

    async def test_delayed_win_uses_frozen_opponent_across_series_and_requeues_loss(self):
        team = ["a", "b", *self.defence]
        student = dict(offset=30, version=2, team=team)
        anchor = dict(card=self.entry["card"], actor=["x", "y"])
        decks = Mock(train={"f", "g"})

        def phase(entry):
            f = entry["card"]["family"]
            return dict(
                panel=self.store.put_json([entry]),
                allowed=[f],
                plan=self.key,
                baseline=self.store.put_json({f: self.free}),
                outcomes=self.store.put_json({f: dict(free=self.free)}),
            )

        self.pool.run.side_effect = None
        self.pool.run.return_value = self.win
        await plans.transfer(self.store, self.pool, student, phase(anchor), decks, [])
        scheduled = student["scheduled_wins"]
        self.assertEqual(scheduled, [dict(entry=self.store.put_json(anchor), age=32)])
        student.update(offset=36, version=2)
        self.assertEqual(
            await plans.delayed_wins(self.store, self.pool, student, decks, self.key),
            (scheduled, []),
        )
        self.pool.run.assert_awaited_once()
        student["version"] = 4
        entry = dict(card=dict(family="g", split="train"), actor=team[:2])
        barrier = asyncio.Barrier(2)

        async def play(task, weights):
            await asyncio.wait_for(barrier.wait(), timeout=2)
            actor = anchor["actor"] if task["card"]["family"] == "f" else team[:2]
            self.assertEqual(weights, actor + self.defence)
            return self.free

        self.pool.run.side_effect = play
        await plans.transfer(self.store, self.pool, student, phase(entry), decks, [])
        self.pool.run.side_effect = None
        self.pool.run.return_value = self.free
        self.assertEqual(student["scheduled_wins"], [])
        self.assertEqual(student["win_review"], [scheduled[0]["entry"]])
        self.assertEqual(student["head_check"]["metrics"]["paired"], 1)
        self.assertEqual(student["head_check"]["delayed"][0]["actual"], self.free["stars"])

        # A guard review of the same start can already be waiting. A new
        # scheduled key with the old line must not duplicate it on resume.
        with_line = self.store.put_json(dict(anchor, line=dict(pivots=[1])))
        student["scheduled_wins"] = [dict(age=32, entry=with_line)]
        phase_with_retry = dict(phase(entry), waiting=[scheduled[0]["entry"]])
        await plans.transfer(self.store, self.pool, student, phase_with_retry, decks, [])
        self.assertEqual(student["win_review"], [scheduled[0]["entry"]])
        self.assertEqual(student["head_check"]["pending"], 1)

    async def test_off_phase_observation_keeps_the_next_delayed_veto(self):
        anchor = dict(age=445, entry=self.store.put_json(self.entry))
        team = ["x", "y", *self.defence]
        first = dict(version=1, offset=452, team=team, scheduled_wins=[anchor])
        decks = Mock(train={"f", "g"})
        self.pool.run.side_effect = [
            dict(stop="turn_limit", stars=None),
            [self.free, self.win],
            [self.win, self.free],
        ]
        await plans.observe_wins(self.store, self.pool, first, decks)
        self.assertEqual(first["win_retention"], [dict(anchor, family="f", actual=-1)])
        self.assertEqual(first["scheduled_wins"], [anchor])
        self.assertNotIn("win_review", first)
        student = dict(version=2, offset=452, team=team, scheduled_wins=first["scheduled_wins"])
        entry = dict(card=dict(family="g", split="train"), actor=team[:2])
        feedback = dict(
            panel=self.store.put_json([entry]),
            allowed=["g"],
            plan=self.reference,
            baseline=self.store.put_json({"g": self.free}),
            outcomes=self.store.put_json({"g": dict(free=self.win)}),
            preserve_wins=True,
        )
        with patch.object(plans, "forward_check") as forward:
            await plans.transfer(self.store, self.pool, student, feedback, decks, [])
        forward.assert_not_awaited()
        await plans.observe_wins(self.store, self.pool, student, decks)
        self.assertNotIn("win_retention", student)
        self.assertEqual(student["transfer"]["unsafe_wins"], ["f"])
        self.assertFalse(student["transfer"]["qualified"])
        self.assertEqual(student["team"][4], self.key)
        self.assertEqual(student["scheduled_wins"], [])
        self.assertEqual(student["win_review"], [self.store.put_json(entry)])
        self.assertEqual(self.pool.run.await_count, 3)
        self.assertEqual(
            self.pool.run.call_args.args[1],
            self.entry["actor"] + self.defence + self.defence[:2] + [self.reference],
        )

    async def test_waiting_challenge_is_retired_only_after_an_exact_free_win(self):
        queued = dict(card=self.entry["card"], actor=self.entry["actor"])
        key = self.store.put_json(queued)
        other = dict(queued, card=dict(family="g", split="train"))
        for outcome, actor, expected in (
            (self.free, queued["actor"], [key]),
            (self.win, ["x", "y"], [key]),
            (self.win, queued["actor"], []),
        ):
            student = dict(version=2, team=["a", "b", *self.defence])
            feedback = dict(
                waiting=[key],
                panel=self.store.put_json([dict(queued, actor=actor), other]),
                allowed=["f", "g"],
                fresh=["g"],
                prior=self.store.put_json({"f": {}}),
                plan=self.key,
                baseline=self.store.put_json({"f": self.free, "g": self.free}),
                outcomes=self.store.put_json(
                    {"f": dict(free=self.free), "g": dict(free=self.free)}
                ),
            )
            self.pool.run.side_effect = [outcome, self.free]
            await plans.transfer(self.store, self.pool, student, feedback, Mock(), [])
            self.assertEqual(student["win_review"], expected)

    async def test_strict_transfer_cannot_trade_away_a_prior_win(self):
        student = dict(version=2, team=["a", "b", *self.defence])
        entries = [
            dict(card=dict(family=f, split="train"), actor=["a", "b"]) for f in ("a", "b", "c")
        ]
        self.pool.run.side_effect = [
            [self.win, self.free],
            [self.free, self.win],
            [self.free, self.win],
        ]
        feedback = dict(
            panel=self.store.put_json(entries),
            allowed=["a", "b", "c"],
            plan=self.reference,
            baseline=self.store.put_json({"a": self.win, "b": self.free, "c": self.free}),
            outcomes=self.store.put_json({k: dict(free=self.win) for k in ("a", "b", "c")}),
            preserve_wins=True,
        )
        await plans.transfer(self.store, self.pool, student, feedback, Mock(), [])
        self.assertEqual(student["team"][4], self.key)
        self.assertEqual(student["transfer"]["unsafe_wins"], ["a"])
        self.assertFalse(student["transfer"]["qualified"])

    async def test_lost_rescue_is_refitted_on_updated_heads_before_one_forward_check(self):
        fixed = self.store.put(encode(model(2)))
        entry = dict(card=self.entry["card"], actor=self.entry["actor"])
        feedback = dict(
            panel=self.store.put_json([entry]),
            allowed=["f"],
            plan=self.reference,
            baseline=self.store.put_json({"f": self.free}),
            outcomes=self.store.put_json({"f": dict(free=self.win)}),
            recovery_budget=2,
            preserve_wins=True,
        )
        team = ["a", "b", *self.defence]
        fresh = dict(stock=self.free, labels=[dict(family="f")])
        fit = dict(changed=True, source=self.key, output=fixed)
        for accepted in (False, True):
            student = dict(version=2, team=team.copy())
            self.pool.run.side_effect = [[self.free, self.free], fresh, [self.free, self.win]]
            with (
                patch.object(preservation, "direct_paths", return_value=(fit, fixed)) as train,
                patch.object(plans, "forward_check", return_value=dict(accepted=accepted)) as test,
            ):
                await plans.transfer(self.store, self.pool, student, feedback, Mock(), [])
            train.assert_awaited_once_with(
                self.store,
                self.pool,
                [entry],
                self.defence,
                {"f": self.free},
                fresh["labels"],
                sequences=[],
                anchors=[],
            )
            test.assert_awaited_once()
            self.assertEqual(test.call_args.args[3]["plan"], fixed)
            self.assertEqual(student["team"][4], fixed if accepted else self.key)
            self.assertEqual(student["transfer"]["accepted"], accepted)
            self.assertEqual(len(student["win_review"]), int(not accepted))
            self.assertEqual(feedback["plan"], self.reference)
            original = student["transfer"].get("original", student["transfer"])
            self.assertEqual(original["lost_saves"], ["f"])
            self.assertEqual(original["revision"]["searched"], ["f"])
            self.assertEqual(original["revision"]["fit"], fit)
            self.assertIsNone(original["forward"])

        # A defeat on forward blocks is final. No adaptation to these results.
        self.pool.run.side_effect = [[self.free, self.win]]
        with (
            patch.object(preservation, "direct_paths") as train,
            patch.object(plans, "forward_check", return_value=dict(accepted=False)) as test,
        ):
            await plans.transfer(
                self.store, self.pool, dict(version=2, team=team.copy()), feedback, Mock(), []
            )
        train.assert_not_awaited()
        test.assert_awaited_once()

    async def test_preservation_option_rejects_invalid_and_changed_configuration(self):
        decks = Mock(steps=1, train={"f"})
        decks.get.return_value = [self.entry["card"]]
        team = self.entry["actor"] + ["p", "v", self.reference]
        args = (self.store, self.pool, decks, 1, dict(team=team, version=0), [], [])
        with self.assertRaisesRegex(ValueError, "requires recovery"):
            await plans.train_plan(*args, preserve_wins=True)

        def run(task, chosen):
            if task["mode"] == "fork":
                return dict(stock=self.win, labels=[], line=None)
            if task["mode"] == "probe":
                return dict(
                    free=self.free, frontier=None, status="ordinary", exact=False, forced=[]
                )
            return self.run_branch(task, chosen)

        self.pool.run.side_effect = run
        with (
            patch.object(plans, "propose", return_value=(dict(changed=True), self.key)),
            patch.object(preservation, "fit", return_value=(model(-1), dict(changed=False))),
        ):
            result = await plans.train_plan(*args, passes=2, recovery_budget=3, preserve_wins=True)
        self.assertEqual(result["chosen"], 0)
        self.assertEqual(result["history"][0]["recovery_labels"], 1)
        (path,) = self.store.json(result["history"][1]["fit"]["paths_key"])
        self.assertEqual(path["digest"], self.win["digest"])
        with self.assertRaisesRegex(ValueError, "Changed preservation"):
            await plans.train_plan(*args, passes=2, recovery_budget=3)


if __name__ == "__main__":
    unittest.main()
