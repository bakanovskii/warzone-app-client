"""Continuity tests for context, long-lived holds and native rechecks."""

import asyncio
import io
import json
import sys
import tempfile
import unittest
from collections import Counter
from functools import partial
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import AsyncMock, patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_continuations as lines
from tools.ai import raid_experience, raid_search_targets
from tools.ai.raid_flow import context, path_policy, plans
from tools.ai.raid_flow import defence_guard as guard
from tools.ai.raid_flow.pool import Pool
from tools.ai.raid_flow.store import Store, encode
from tools.ai.test_raid_path_policy import example


def result(n):
    return dict(stop="terminal" if n is not None else "turn_limit", stars=n)


class GuardTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.store = Store(tmp.name)
        self.core = [self.store.put(encode(i)) for i in range(5)]
        self.former = [self.store.put(encode(i)) for i in range(6, 9)]
        self.panel = [
            dict(card=dict(family=str(i), split="train"), actor=self.core[:2]) for i in range(15)
        ]
        self.decks = SimpleNamespace(train={e["card"]["family"] for e in self.panel})
        self.row = dict(
            team=self.core.copy(),
            memory=self.store.put_json(
                [
                    dict(family=e["card"]["family"], card=self.store.put_json(e["card"]))
                    for e in self.panel
                ]
            ),
            safety=guard.state(self.former),
        )
        self.row["safety"]["wins"] = [self.store.put_json(e) for e in self.panel[:-1]]
        self.feedback = dict(
            panel=self.store.put_json(self.panel[-1:]), direct=self.store.put_json([])
        )

    async def verify(self, outcome):
        async def game(task, team):
            self.assertEqual(task["mode"], "match")
            family = task["card"]["family"]
            if team[2:] == self.former:
                return result(int(family == "14"))
            self.assertEqual(team, self.core)
            return result(outcome if family == "0" else 0)

        await guard.advance(
            self.store, SimpleNamespace(run=game), self.decks, self.row, self.feedback, 2
        )
        guard.validate(self.store, self.row["safety"], self.store.json(self.row["memory"]))
        self.assertEqual(self.row["team"], self.core)
        return self.store.json(self.row["guard_check"])

    def test_anchor_window_restarts_local_phases_without_starving_older_wins(self):
        safety = dict(wins=list(range(170)))
        visited = []
        for i in [*range(1, 9), 1, 2, 3]:
            batch, following = guard.anchor_window(safety, i)
            self.assertEqual(len(set(batch)), 16)
            visited.extend(batch)
            safety["anchor_cursor"] = following % len(safety["wins"])
        self.assertEqual(visited, list(range(170)) + list(range(6)))
        with self.assertRaisesRegex(ValueError, "anchor cursor"):
            guard.anchor_window(dict(safety, anchor_cursor=170), 1)

    async def test_replay_advances_to_newly_saved_win_at_series_boundary(self):
        self.row.update(guard_replay=True, version=2)
        await self.verify(0)
        safety = self.row["safety"]
        self.assertEqual(safety["anchor_cursor"], 14)
        extended = dict(safety, wins=safety["wins"] + ["a", "b", "c"])
        batch, following = guard.anchor_window(extended, 1)
        self.assertEqual(batch[:4], [safety["wins"][-1], "a", "b", "c"])
        self.assertEqual(following, 12)

    async def test_immediate_capture_keeps_match_results_after_repair_attempt(self):
        # Both outcomes of rediscovery used to overwrite the challenger's
        # complete panel with a single label (or None) before capture.
        from copy import deepcopy

        observed = {}
        for rescue in (None, dict(family="2", reply=1)):
            with self.subTest(rescue=rescue):
                row = dict(deepcopy(self.row), guard_replay=True)
                observed.clear()

                async def game(task, team):
                    family = task["card"]["family"]
                    win = team[2:] == self.former or family != "2"
                    outcome = dict(result(0 if win else 2), digest=family)
                    observed[family, tuple(team[2:])] = outcome
                    return outcome

                async def proof(pool, entry, incumbent, core, search, *, expected):
                    self.assertEqual(entry["card"]["family"], "2")
                    self.assertEqual(expected, observed["2", tuple(self.former)])
                    self.assertEqual(search["stock"], observed["2", tuple(self.core[2:])])
                    return search, dict(status="did_not_hold")

                with (
                    patch.object(guard, "hints", return_value=[dict(family="2", reply=1)]),
                    patch.object(guard, "rediscover", return_value=rescue) as repair,
                    patch.object(guard.path_residual, "propose", return_value=dict(candidate=None)),
                    patch.object(guard.guard_replay, "reprove", side_effect=proof) as check,
                ):
                    await guard.advance(
                        self.store, SimpleNamespace(run=game), self.decks, row, self.feedback, 2
                    )
                    repair.assert_awaited_once()
                    check.assert_awaited_once()
                report = self.store.json(row["guard_check"])
                self.assertEqual(report["baseline"]["lost"], ["2"])
                self.assertEqual(report["guard_replay"]["eligible"], 1)
                self.assertNotIn("next_pairs", row)
                self.assertFalse(report["changed"])

    async def test_old_win_outside_recent_window_can_veto(self):
        for stars in (1, None):
            self.row["safety"]["retry"] = []
            report = await self.verify(stars)
            self.assertEqual(report["baseline"]["gained"], ["14"])
            self.assertEqual(report["archive"]["lost"], ["0"])
            self.assertEqual(self.row["safety"]["defence"], self.former)
            self.assertEqual(self.row["safety"]["retry"], [self.store.put_json(self.panel[0])])
            self.assertEqual(self.row["win_review"], [self.store.put_json(self.panel[0])])
            self.assertNotIn("next_pairs", self.row)
            self.assertFalse(report["changed"])

    async def test_new_win_with_every_old_win_held(self):
        report = await self.verify(0)
        self.assertTrue(report["changed"])
        self.assertEqual(self.row["safety"]["defence"], self.core[2:])
        self.assertEqual(len(self.row["safety"]["wins"]), 15)

    async def test_overlap_checks_only_the_selected_planner(self):
        started, release = asyncio.Event(), asyncio.Event()
        selected = self.core[2:4] + [self.store.put(b"new planner")]

        async def game(task, team):
            if team[2:] == self.former:
                started.set()
                await release.wait()
                return result(int(task["card"]["family"] == "14"))
            self.assertEqual(team[2:], selected)
            return result(0)

        async def transfer():
            await started.wait()
            self.row["team"][-1] = selected[-1]
            release.set()

        async with asyncio.timeout(3):
            await guard.advance(
                self.store,
                SimpleNamespace(run=game),
                self.decks,
                self.row,
                self.feedback,
                2,
                transfer=transfer,
            )
        self.assertEqual(self.row["safety"]["defence"], selected)

    async def test_failed_transfer_cancels_reference_without_a_verdict(self):
        started, stopped = asyncio.Event(), asyncio.Event()
        self.row["safety"]["wins"] = []

        async def game(task, team):
            started.set()
            try:
                await asyncio.Event().wait()
            finally:
                stopped.set()

        async def transfer():
            await started.wait()
            raise RuntimeError("transfer failed")

        async with asyncio.timeout(3):
            with self.assertRaisesRegex(RuntimeError, "transfer failed"):
                await guard.advance(
                    self.store,
                    SimpleNamespace(run=game),
                    self.decks,
                    self.row,
                    self.feedback,
                    2,
                    transfer=transfer,
                )
        self.assertTrue(stopped.is_set())
        self.assertNotIn("guard_check", self.row)
        self.assertEqual(self.row["safety"], guard.state(self.former))

    async def test_guard_reuses_exact_match_for_either_transfer_verdict(self):
        proposed = self.store.put(b"proposed")
        feedback = dict(
            self.feedback,
            allowed=["14"],
            plan=proposed,
            baseline=self.store.put_json({"14": result(1)}),
            outcomes=self.store.put_json({"14": dict(free=result(0))}),
        )
        trial = self.core[:4] + [proposed]
        reference = self.core[:2] + self.former
        other = [self.store.put(b"another attacker"), *trial[1:]]
        calls = Counter()

        async def run(key, task, team):
            self.assertEqual(task, dict(mode="match", card=self.panel[-1]["card"]))
            calls[tuple(team)] += 1
            return dict(data=result(int(team != trial)), seconds=0.1)

        for accepted in (False, True):
            calls.clear()
            row = dict(self.row, version=2, team=self.core.copy(), safety=guard.state(self.former))
            pool = Pool(self.store, str(accepted), [("local", AsyncMock(side_effect=run))])
            pool.start()
            try:
                transfer = partial(plans.transfer, self.store, pool, row, feedback, self.decks, [])
                with patch.object(plans, "forward_check", return_value=dict(accepted=accepted)):
                    await guard.advance(
                        self.store, pool, self.decks, row, feedback, 2, transfer=transfer
                    )
                self.assertEqual(calls, Counter(map(tuple, [reference, self.core, trial])))
                self.assertEqual(row["transfer"]["accepted"], accepted)
                self.assertEqual(row["safety"]["defence"], trial[2:] if accepted else self.former)
                check = self.store.json(row["guard_check"])
                self.assertEqual(check["baseline"]["after"]["14"], int(not accepted))
                self.assertEqual(
                    await pool.run(dict(mode="match", card=self.panel[-1]["card"]), other),
                    result(1),
                )
                self.assertEqual(calls[tuple(other)], 1)
            finally:
                await pool.close()

    async def test_partial_loss_survives_veto_then_graduates_only_on_a_free_win(self):
        await self.verify(1)
        safety = self.row["safety"]
        keys = safety["limits"]
        self.assertEqual([self.store.json(k) for k in keys], [dict(self.panel[-1], limit=1)])
        self.assertTrue(set(keys).isdisjoint(safety["wins"]))
        for value in (0, True, 3, 1.5, None):
            bad = self.store.put_json(dict(self.panel[-1], limit=value))
            with self.assertRaises(ValueError):
                guard.validate(
                    self.store, dict(safety, limits=[bad]), self.store.json(self.row["memory"])
                )
        self.feedback["panel"] = self.store.put_json([])
        await self.verify(0)
        self.assertFalse(self.row["safety"].get("limits"))
        self.assertIn(self.store.put_json(self.panel[-1]), self.row["safety"]["wins"])

    async def test_archive_veto_tries_next_distinct_model_without_leaking_its_loss(self):
        strong = [self.store.put(b"risky"), *self.core[3:]]
        calls = Counter()

        async def game(task, team):
            family = task["card"]["family"]
            calls[tuple(team[2:]), family] += 1
            if team[2:] == strong:
                return result(None if family == "0" else 0)
            return result((2 if team[2:] == self.former else 1) if family == "14" else 0)

        # Two interventions lead to exactly the same inference weights.
        with (
            patch.object(guard, "hints", return_value=[dict(family="14")] * 2),
            patch.object(guard, "rediscover", return_value=dict(family="14")),
            patch.object(
                guard.path_residual,
                "propose",
                return_value=dict(candidate=strong, residual=self.store.put_json([])),
            ),
        ):
            await guard.advance(
                self.store, SimpleNamespace(run=game), self.decks, self.row, self.feedback, 2
            )
        report = self.store.json(self.row["guard_check"])
        checks = report["archive_checks"]
        self.assertEqual([r["defence"] for r in checks], [strong, self.core[2:]])
        self.assertEqual(checks[0]["review"]["lost"], ["0"])
        self.assertEqual(report["archive"], checks[1]["review"])
        self.assertEqual(report["selected"], self.core[2:])
        self.assertEqual(self.row["safety"]["retry"], [])
        self.assertFalse(self.row.get("win_review"))
        self.assertNotIn("next_pairs", self.row)
        for i in range(15):
            self.assertEqual(calls[tuple(strong), str(i)], 1)

    async def test_overflow_losses_rotate_even_when_no_new_candidate_reaches_archive(self):
        recovered = False

        async def game(task, team):
            i = int(task["card"]["family"])
            if team[2:] == self.former:
                return result(int(i == 14))
            return result(int(i < 12 and not recovered))

        async def advance():
            await guard.advance(
                self.store, SimpleNamespace(run=game), self.decks, self.row, self.feedback, 2
            )
            safety = self.row["safety"]
            guard.validate(self.store, safety, self.store.json(self.row["memory"]))
            return safety

        keys = self.row["safety"]["wins"][:12]
        with patch.object(guard, "RECENT", 2):
            first = await advance()
            self.assertEqual(first["retry"], keys[:8])
            self.assertEqual(first["deferred"], keys[8:])
            self.row = self.store.json(self.store.put_json(self.row))
            second = await advance()
            self.assertEqual(second["retry"], keys[8:] + keys[:4])
            self.assertEqual(second["deferred"], keys[4:8])
            self.assertEqual(self.row["win_review"], keys)
            self.assertNotIn("archive", self.store.json(self.row["guard_check"]))
            recovered = True
            final = await advance()
            self.assertEqual(final["retry"], [])
            self.assertNotIn("deferred", final)
            self.assertEqual(final["defence"], self.core[2:])

    def test_deferred_queue_cannot_contain_duplicate_or_unbound_cards(self):
        safety = self.row["safety"]
        seen = safety["wins"][0]
        for deferred in ([seen], [self.store.put_json(self.panel[-1])]):
            with self.assertRaisesRegex(ValueError, "regression"):
                guard.validate(
                    self.store,
                    dict(safety, retry=[seen], deferred=deferred),
                    self.store.json(self.row["memory"]),
                )

    async def test_never_replay_unbound_or_held_out_start(self):
        self.panel[-1]["card"]["split"] = "valid"
        self.feedback["panel"] = self.store.put_json(self.panel[-1:])
        with self.assertRaisesRegex(ValueError, "split"):
            await guard.advance(self.store, None, self.decks, self.row, self.feedback, 1)

    async def test_teacher_advice_is_rederived_on_current_network(self):
        entry = self.panel[0]
        pool = AsyncMock()
        hint = dict(family="0", reply=2, stock_digest="old")
        pool.run.side_effect = [example(False), example(True)]
        label = await guard.rediscover(pool, entry, self.former, hint)
        self.assertTrue(label["heads_only"])
        self.assertNotEqual(label["stock_digest"], hint["stock_digest"])
        pool.run.side_effect = [example(False), example(False)]
        self.assertIsNone(await guard.rediscover(pool, entry, self.former, hint))

    async def test_inference_rescue_reaches_raw_learner_only_after_the_archive_check(self):
        free, win = example(False), example(True)
        current = dict(
            lines._label("14", free[1][1], win[1][1], free[0], win[0]),
            parent=0,
            source="direct",
        )
        self.feedback["direct"] = self.store.put_json([dict(current, stock_digest="old")])
        improved = [self.store.put(b"candidate"), *self.core[3:]]
        result_row = dict(candidate=improved, residual=self.store.put_json([]))
        veto = True

        async def game(task, team):
            family = task["card"]["family"]
            if team[2:] == improved:
                return result(int(veto and family == "0"))
            return result(int(family == "14"))

        with (
            patch.object(guard, "rediscover", return_value=current),
            patch.object(guard.path_residual, "propose", return_value=result_row),
        ):
            pool = SimpleNamespace(run=game)
            await guard.advance(self.store, pool, self.decks, self.row, self.feedback, 1)
            self.assertNotIn("next_pairs", self.row)
            veto = False
            await guard.advance(self.store, pool, self.decks, self.row, self.feedback, 1)
        self.assertEqual(self.row["safety"]["defence"], improved)
        self.assertEqual(self.row["team"], self.core)
        guard.teach(self.store, self.row, self.panel[-1], current)
        queued = self.row["next_pairs"]
        self.assertEqual(queued["defence"], self.core[2:])
        self.assertEqual(self.store.json(queued["pairs"]), [lines.training_pair(current)])
        self.assertEqual(
            {self.store.json(k)["card"]["family"] for k in self.row["win_review"]}, {"0", "14"}
        )
        self.assertEqual(len(self.row["win_review"]), 2)
        entry = self.store.json(self.row["safety"]["retry"][0])
        self.assertEqual(entry["rescue_reply"], 2)
        empty = dict(direct=self.store.put_json([]))
        self.assertEqual(
            list(guard.hints(self.store, self.row, empty, {"14": entry})),
            [dict(family="14", reply=2)],
        )
        self.row["team"] = self.core[:2] + improved
        with self.assertRaisesRegex(ValueError, "Stale"):
            guard.teach(self.store, self.row, self.panel[-1], current)


class ContextTests(unittest.TestCase):
    def test_expanded_weights_and_adam_only_extend_context_columns(self):
        import torch

        with tempfile.TemporaryDirectory() as d:
            store = Store(d)
            unit = dict(weights=[1] * 105, bias=2, output=1)
            key = store.put(encode(dict(format=context.V10, hidden=[unit])))
            team = ["a", "v", key, "oldvalue", "planner"]
            m = torch.arange(105).reshape(1, -1).float()
            state = dict(
                steps=16,
                value_steps=16,
                optimizer=dict(
                    param_groups=[dict(params=[0])],
                    state={0: dict(step=torch.tensor(16.0), exp_avg=m, exp_avg_sq=m * m)},
                ),
            )
            file = io.BytesIO()
            torch.save(dict(weights=team[:4], defence=state), file)
            row = dict(offset=1, team=team, adam=store.put(file.getvalue()))
            new = context.upgrade(store, team, row)
            self.assertEqual(row["team"][2], key)
            p = json.loads(store.get(new["team"][2]))
            self.assertEqual(p["hidden"][0]["weights"], [1] * 105 + [0] * 8)
            self.assertEqual(p["format"], context.V11)
            restored = torch.load(io.BytesIO(store.get(new["adam"])), weights_only=True)
            self.assertEqual(restored["weights"], new["team"][:4])
            v = restored["defence"]["optimizer"]["state"][0]
            self.assertTrue(torch.equal(v["exp_avg"][:, :105], m))
            self.assertTrue(torch.equal(v["exp_avg_sq"][:, :105], m * m))
            self.assertEqual(int(v["exp_avg_sq"][:, 105:].count_nonzero()), 0)
            self.assertEqual(context.upgrade(store, team, new), new)
            self.assertEqual(context.upgrade(store, team, row), new)

    def test_native_labels_keep_context_and_reject_mixed_pre_action_states(self):
        base, win = example(False), example(True)
        a, b = base[1][1], win[1][1]
        for frame in [a, b]:
            frame["policy_inputs"] += [3.0] * 8
        self.assertEqual(path_policy.menu(b)[-1], b["policy_inputs"])
        row = lines._label("f", a, b, base[0], win[0])
        pairs, _ = raid_experience.verified_targets([row], {"f"})
        self.assertEqual(len(pairs["policy"][0][1]), 113)
        b["policy_inputs"][-1] += 1
        with self.assertRaisesRegex(ValueError, "contexts"):
            lines._label("f", a, b, base[0], win[0])
        row["policy_better"] = b["policy_inputs"]
        with self.assertRaisesRegex(ValueError, "context"):
            raid_experience.verified_targets([row], {"f"})

    def test_different_contexts_cannot_share_a_search_distribution(self):
        x = [[i] + [0] * 104 + [2] * 8 for i in [0, 1]]
        target = dict(
            legal=2,
            inputs=x,
            visits=[1, 1],
            budget=2,
            stock_index=0,
            baseline_index=1,
            selected_index=1,
            source_indices=[0, 1],
        )
        frame = dict(policy_inputs=x[0], stock="shot", played="shot", legal=2, search_target=target)
        self.assertEqual(raid_search_targets._teacher(frame)[0], x)
        x[1][-1] = 0
        with self.assertRaises(ValueError):
            raid_search_targets._teacher(frame)
