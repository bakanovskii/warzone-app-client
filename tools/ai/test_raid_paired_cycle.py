"""Compatibility of shared planner choices against distinct frozen attacks."""

import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_paired_cycle as paired
from tools.ai import raid_paired_feedback as feedback
from tools.ai import raid_paired_learner as heads
from tools.ai import raid_paired_review as review
from tools.ai import raid_star_step as stars
from tools.ai.raid_flow.decks import current_start
from tools.ai.raid_flow.store import Store, encode, fingerprint
from tools.ai.test_raid_win_bank import example
from tools.ai.test_raid_win_replay import deployment


class PairedTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.store = Store(tmp.name)
        self.parent, team, _, self.goal, self.frame = example()
        self.store.put(encode(self.parent))
        self.card = self.store.put_json(current_start(deployment("double", 3)))
        self.actors = [team[:2], ["other", team[1]]]
        self.frame.update(attack=10, stars=0, inputs=[0] * 161, legal=2)
        for j, o in enumerate(self.frame["plan"]["offers"]):
            o["inputs"][:2] = [0, j]
        self.seed = dict(model=team[2:], bank=[])
        self.fresh = [dict(card=self.card, actor=a) for a in self.actors]
        self.before = [3, 2]
        self.forced = [2, 2]
        self.actual = [2, 2]
        self.pool = SimpleNamespace(run=self.game)
        self.requests = []

    async def game(self, task, team):
        side = self.actors.index(team[:2])
        step = task["steps"][0]
        self.requests.append((side, step))
        f = deepcopy(self.frame)
        # Commands are specific to their game even when inputs match.
        command = 1 + side
        f["plan"]["offers"][1]["action"] = command
        result = self.before[side]
        if step != "plan_trace":
            self.assertEqual(step["offer"], dict(stock=0, action=command))
            result = self.forced[side]
            f["played"] = command
            del f["plan"]
        elif team[2:] != self.seed["model"]:
            f.update(played=command, stock=command)
            f["plan"]["offers"][1]["logit"] = 3
            result = self.actual[side]
        if result is None:
            return dict(stop="turn_limit", stars=None), [f]
        return dict(self.goal, stars=result), [f]

    async def initial(self):
        receipt = await stars.protect(
            self.store, self.pool, self.seed, self.fresh, excluded=set(), keep_losses=True
        )
        return receipt["state"]

    async def step(self, state):
        return await paired.advance(
            self.store,
            self.pool,
            state,
            [self.card],
            self.actors,
            excluded=set(),
            budget=1,
            steps=32,
        )

    async def test_preserve_other_opponent_by_changing_its_move(self):
        state = await self.initial()
        self.assertEqual([x["limit"] for x in state["saves"]], [3, 2])
        out = await self.step(state)
        self.assertEqual(out["status"], "accepted")
        self.assertEqual([x["limit"] for x in out["state"]["saves"]], [2, 2])
        self.assertEqual(out["state"]["bank"], [])
        a, b = out["records"][0]["lessons"]
        self.assertNotIn("companion", a)
        self.assertTrue(b["companion"])
        self.assertEqual([a["action"], b["action"]], [1, 2])
        with self.assertRaisesRegex(ValueError, "Companion requires"):
            await stars.advance(self.store, self.pool, state, [b], excluded=set())

    async def test_shared_move_can_retain_a_win(self):
        self.before[1] = self.forced[1] = self.actual[1] = 0
        out = await self.step(await self.initial())
        self.assertEqual(out["status"], "accepted")
        self.assertEqual(out["records"][0]["choices"], [1, 0])
        self.assertEqual(len(out["records"][0]["trials"]), 2)
        self.assertEqual(out["state"]["bank"], [self.fresh[1]])

    async def test_tied_total_loss_requires_a_finish_but_no_imitation(self):
        self.before[1] = self.forced[1] = self.actual[1] = 3
        state = await self.initial()
        out = await self.step(state)
        self.assertEqual(out["status"], "accepted")
        self.assertEqual(len(out["records"][0]["lessons"]), 1)
        self.assertEqual(out["update"]["stats"]["decisions"], 1)
        self.assertEqual([x["limit"] for x in out["state"]["saves"]], [2, 3])
        self.actual[1] = None
        out = await self.step(state)
        self.assertEqual(out["status"], "rejected")
        self.assertEqual(out["state"], state)

    async def test_limit_rejects_without_truncating_the_bank(self):
        state = await self.initial()
        with patch.object(stars, "MAX_OFFERS", 1):
            out = await self.step(state)
            self.assertEqual(out["status"], "rejected")
            self.assertEqual(out["state"], state)
            stats = out["update"]["stats"]
            self.assertEqual(stats["reason"], "offer_limit")
            self.assertEqual((stats["steps"], stats["offers"], stats["limit"]), (0, 4, 1))
            menu = [o["inputs"] for o in self.frame["plan"]["offers"]]
            menu[0][0] = float("nan")
            with self.assertRaisesRegex(ValueError, "Bad planner menu"):
                stars._fit(self.parent, [(menu, 0, 1)], steps=32, device="cpu")

    async def test_second_actor_regression_blocks_both_before_fitting(self):
        state = await self.initial()
        for self.forced[1] in (3, None):
            with patch.object(stars, "_fit") as fit:
                out = await self.step(state)
                self.assertEqual(out["status"], "no_improvement")
                self.assertEqual(out["records"][0]["blocked"], 1)
                self.assertEqual(out["state"], state)
                fit.assert_not_called()

    async def test_free_regression_rolls_back_even_after_a_good_demonstration(self):
        self.actual[1] = 3
        state = await self.initial()
        out = await self.step(state)
        self.assertEqual(out["status"], "rejected")
        self.assertEqual(out["state"], state)
        self.assertTrue(out["update"]["stats"]["changed"])

    async def test_no_previous_triple_is_duplicated_or_dropped_at_next_intake(self):
        state = await self.initial()
        self.requests.clear()
        out = await stars.protect(self.store, self.pool, state, [], excluded=set())
        self.assertEqual(state, out["state"])
        self.assertEqual(self.requests, [])
        for actors, cards, excluded in (
            (self.actors[:1], [self.card], set()),
            (self.actors, [self.card] * 2, set()),
            (self.actors, [self.card], {"double"}),
            ([self.actors[0], ["missing", "actor"]], [self.card], set()),
        ):
            with self.assertRaises(ValueError):
                await paired.collect(self.store, self.pool, state, cards, actors, excluded=excluded)
        self.assertEqual(self.requests, [])

    def test_float32_conflicts_stop_before_optimizer(self):
        menu = [o["inputs"] for o in self.frame["plan"]["offers"]]
        same = deepcopy(menu)
        same[1][1] += 1e-10
        rows = [(menu, 0, 1), (same, 0, 0)]
        child, stats = stars._fit(self.parent, rows, steps=128, device="cpu")
        self.assertEqual(child, self.parent)
        self.assertEqual(stats["conflicts"], 1)
        self.assertEqual(stats["steps"], 0)
        self.assertFalse(stats["changed"])
        same[0][1] = -0.0
        self.assertEqual(stars.menu_key(menu), stars.menu_key(same))

    def test_long_path_only_tolerates_softmax_roundoff(self):
        x = deepcopy(self.frame)
        x["plan"]["offers"][0]["prior"] = 0.07291634605131811
        y = deepcopy(x)
        y["plan"]["offers"][0]["prior"] = 0.07291634605131812
        self.assertTrue(stars._same_frame(x, y))
        x["attack_prediction"] = [0.2, 0.2, 0.5, 0.1]
        y["attack_prediction"] = [0.2, 0.2, 0.5, 0.10000000000000002]
        self.assertTrue(stars._same_frame(x, y))
        self.assertFalse(stars._same_frame(x, dict(y, attack_prediction=[0.1, 0.2, 0.5, 0.2])))
        self.assertFalse(stars._same_frame(x, dict(y, played=1)))
        for key, value in (("prior", 0.07292), ("logit", 2.00001), ("action", 42)):
            z = deepcopy(y)
            z["plan"]["offers"][0][key] = value
            self.assertFalse(stars._same_frame(x, z))

    async def test_full_suffix_cannot_change_a_single_prior_frame(self):
        async def game(task, team):
            goal, frames = await self.game(task, team)
            if task["steps"][0] != "plan_trace":
                frames.extend(dict(reply=i, stock=0, played=0) for i in range(2, 193))
                if task.get("full_trace"):
                    frames[-1]["stock"] = 8
            return goal, frames

        with patch.object(stars, "_fit") as fit:
            with self.assertRaises(ExceptionGroup) as failure:
                await paired.advance(
                    self.store,
                    SimpleNamespace(run=game),
                    await self.initial(),
                    [self.card],
                    self.actors,
                    excluded=set(),
                )
            self.assertRegex(str(failure.exception.exceptions[0]), "Long trace changed")
            fit.assert_not_called()

    async def test_retry_uses_the_same_parent_and_keeps_both_paths_together(self):
        state = await self.initial()
        first = [dict(side=i, choice=1) for i in (0, 1)]
        second = [dict(side=i, choice=2) for i in (0, 1)]
        records = [dict(lessons=first, alternatives=[second])]
        changed = dict(state, saves=[dict(state["saves"][0], limit=2), state["saves"][1]])
        reports = [
            dict(stats={}, state=state, accepted=False),
            dict(stats={}, state=changed, accepted=True),
        ]
        with (
            patch.object(paired, "collect", return_value=records),
            patch.object(stars, "advance", side_effect=reports) as fit,
        ):
            out = await self.step(state)
            self.assertEqual([x.args[2] for x in fit.call_args_list], [state, state])
            self.assertEqual([x.args[3] for x in fit.call_args_list], [first, second])
            self.assertEqual(out["status"], "accepted")
            self.assertEqual([x["accepted"] for x in out["attempts"]], [False, True])

    async def test_retry_can_isolate_a_deployment_within_the_fit_budget(self):
        state = await self.initial()
        pairs = [[dict(card=card, side=i) for i in (0, 1)] for card in ("a", "b")]
        records = [dict(lessons=pair, alternatives=[]) for pair in pairs]
        self.assertEqual(list(paired._batches(records)), [pairs[0] + pairs[1], *pairs])
        with (
            patch.object(paired, "collect", return_value=records),
            patch.object(
                stars, "advance", return_value=dict(stats={}, state=state, accepted=False)
            ) as fit,
        ):
            out = await paired.advance(
                self.store, self.pool, state, [self.card], self.actors, excluded=set(), max_fits=2
            )
        self.assertEqual(fit.await_count, 2)
        self.assertEqual(out["status"], "rejected")
        self.assertEqual(out["attempts"][-1]["lessons"], pairs[0])

    def test_reject_contradictory_rankings_from_the_two_opponents(self):
        x, y = [1.0] + [0] * 104, [0.0] * 105
        row = dict(
            family="double",
            split="train",
            verified=True,
            better_stars=1,
            worse_stars=2,
            policy_better=x,
            policy_worse=y,
            value_better=None,
            value_worse=None,
        )
        opposite = dict(row, policy_better=y, policy_worse=[1 + 1e-10] + x[1:])
        same = dict(row, policy_worse=x)
        valid = dict(row, policy_better=[2.0] + x[1:])
        kept, skipped = feedback._consistent([row, opposite, same, valid], {"double"})
        self.assertEqual(kept, [valid])
        self.assertEqual(skipped, dict(opposed=2, no_distinct_inputs=1))
        with self.assertRaises(ValueError):
            feedback._consistent([row], {"outside"})

    async def test_feedback_requires_original_models_and_replayed_results(self):
        state = await self.initial()
        out = await self.step(state)
        for original, error in ((out["state"], "Stale feedback"), (state, "Mismatched paired")):
            with self.assertRaisesRegex(ValueError, error):
                await feedback.extract(
                    self.store,
                    self.pool,
                    original,
                    dict(out, records=[]),
                    [self.card],
                    self.actors,
                    excluded=set(),
                )
        self.forced[0] = 1
        with self.assertRaises(ExceptionGroup) as failure:
            await feedback.extract(
                self.store, self.pool, state, out, [self.card], self.actors, excluded=set()
            )
        self.assertIn("Changed branch", [str(e) for e in failure.exception.exceptions])

    async def test_increase_budget_on_stall_and_stop_after_exhaustion(self):
        self.forced = self.before[:]
        seen = []
        state = await self.initial()
        out = await paired.train(
            self.store,
            self.pool,
            state,
            [self.card],
            self.actors,
            excluded=set(),
            rounds=3,
            budgets=(1, 3),
            checkpoint=lambda i, b, r: seen.append((i, b, r["status"])),
        )
        self.assertEqual(seen, [(0, 1, "no_improvement"), (0, 3, "no_improvement")])
        self.assertEqual(out["accepted"], 0)
        self.assertEqual(out["state"], state)

    async def test_stalled_search_to_student_keeps_attack_and_alternates_defence(self):
        state = await self.initial()
        self.forced = self.before[:]
        report = await self.step(state)
        team = self.actors[0] + state["model"]
        parent = dict(team=team, offset=10, version=2, adam="moments")
        trained = []
        requests = []

        async def game(task, weights):
            if task["mode"] == "branch":
                return await self.game(task, weights)
            side = self.actors.index(weights[:2])
            requests.append((task["mode"], task["deep"], task["seed"]))
            return dict(
                self.goal,
                stars=self.before[side],
                family="double",
                split="train",
                attack=fingerprint(weights[:2]),
                model=fingerprint([heads.LEAGUE, *weights[2:]]),
            )

        def learner(p, batches, signals, allowed):
            trained.append((p, batches, signals, allowed))
            return ["new", *p["team"][1:]], "next", {}

        async def run(p, r):
            return await heads.propose(
                self.store,
                SimpleNamespace(run=game),
                learner,
                p,
                r,
                [self.card],
                self.actors,
                seed=19,
                excluded=set(),
            )

        with self.assertRaisesRegex(ValueError, "stalled"):
            await run(parent, dict(report, status="accepted"))
        with self.assertRaisesRegex(ValueError, "snapshots"):
            await run(dict(parent, team=self.actors[1] + state["model"]), report)
        self.assertEqual(requests, [])
        proposal = await run(parent, report)
        self.assertEqual(requests, [("joint", True, 19), ("defence", False, 19)])
        self.assertFalse(proposal["promoted"])
        self.assertEqual(proposal["version"], 3)
        self.assertEqual(proposal["adam"], "next")
        p, batches, signals, allowed = trained[0]
        self.assertEqual((p, signals, allowed), (parent, [], {"double"}))
        self.assertEqual([b[0]["attack"]["stars"] for b in batches], [3] * 4)
        self.assertEqual([b[0]["defence"]["stars"] for b in batches], [3, 2, 3, 2])
        self.goal = dict(self.goal, digest="b" * 64)
        # A teacher that silently changed the commands must not reach Adam,
        # even if it preserved the same final number of stars.
        with patch.object(feedback, "extract", return_value=dict(signals=[], allowed=["double"])):
            with self.assertRaises(ExceptionGroup) as failure:
                await run(parent, report)
        self.assertRegex(str(failure.exception.exceptions[0]), "Teacher game changed")
        self.assertEqual(len(trained), 1)

    async def test_recover_screen_after_interruption_and_never_combine_both_changes(self):
        self.before = [0, 1]
        state = await self.initial()
        parent = dict(team=self.actors[0] + state["model"])
        report = dict(state=state)
        source = fingerprint(state)
        evidence = dict(allowed=["double"], actors=self.actors, source=source)
        child = dict(
            source=source,
            parent=fingerprint(parent),
            search=fingerprint(report),
            feedback=self.store.put_json(evidence),
            team=["a", "v", "d", "w", state["model"][-1]],
        )
        runs = []

        async def game(task, team):
            runs.append(team)
            self.assertEqual(task["mode"], "match")
            if team[:2] == child["team"][:2]:
                self.assertEqual(team[2:], state["model"])
                return dict(self.goal, stars=2)
            self.assertEqual(team[2:], child["team"][2:])
            if team[:2] == self.actors[0]:
                return dict(stop="turn_limit", stars=None)
            return self.goal

        async def run(pool):
            return await review.on_stall(
                self.store,
                pool,
                None,
                parent,
                report,
                [self.card],
                self.actors,
                seed=3,
                excluded=set(),
            )

        with patch.object(heads, "propose", return_value=child) as train:
            with patch.object(review, "screen", side_effect=TimeoutError):
                with self.assertRaises(TimeoutError):
                    await run(None)
            out = await run(SimpleNamespace(run=game))
            self.assertEqual(await run(None), out)
            train.assert_awaited_once()
        self.assertEqual(len(runs), 3)
        self.assertFalse(out[1]["promoted"])
        self.assertTrue(out[1]["attack"]["eligible"])
        self.assertEqual(out[1]["attack"]["wins"], 1)
        self.assertFalse(out[1]["defence"]["eligible"])
        self.assertEqual(out[1]["defence"]["unfinished"], 1)
        self.assertEqual(out[1]["defence"]["wins"], 1)
        with self.assertRaisesRegex(ValueError, "stale student"):
            await review.screen(
                self.store,
                None,
                parent,
                child,
                state,
                [self.card],
                self.actors[::-1],
                excluded=set(),
            )

    def test_strict_screen_rejects_regressions_and_no_change(self):
        for attacking in (False, True):
            same = dict(old=1, new=1)
            better = dict(old=1, new=2 if attacking else 0)
            worse = dict(old=1, new=0 if attacking else 2)
            self.assertFalse(review._result([same], attacking=attacking)["eligible"])
            self.assertTrue(review._result([same, better], attacking=attacking)["eligible"])
            self.assertFalse(
                review._result([better, better, worse], attacking=attacking)["eligible"]
            )

    async def test_auto_loop_uses_last_accepted_student_for_fresh_labels(self):
        state = await self.initial()
        new = dict(state, model=["new"])
        seen = []

        async def pretend(store, pool, prior, *args, **kwargs):
            seen.append((prior, kwargs["budget"]))
            status = ["no_improvement", "accepted", "rejected"][len(seen) - 1]
            return dict(state=new if status == "accepted" else prior, status=status)

        with patch.object(paired, "advance", side_effect=pretend):
            out = await paired.train(
                self.store,
                self.pool,
                state,
                [self.card],
                self.actors,
                excluded=set(),
                rounds=3,
                budgets=(2, 6),
            )
        self.assertEqual(seen, [(state, 2), (state, 6), (new, 2)])
        self.assertEqual(out["accepted"], 1)
        self.assertEqual(out["stop"], "rejected")
        self.assertEqual(out["state"], new)
