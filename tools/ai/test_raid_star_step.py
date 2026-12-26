"""Distinguish fewer conceded stars from a hold and verify admission on free games."""

import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_star_search as search
from tools.ai import raid_star_step as stars
from tools.ai.raid_flow.decks import current_start, geometry
from tools.ai.raid_flow.store import Store, encode
from tools.ai.test_raid_win_bank import example
from tools.ai.test_raid_win_replay import deployment


class StarTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.store = Store(tmp.name)
        parent, self.team, _, self.hold, self.frame = example()
        self.store.put(encode(parent))
        self.card = current_start(deployment("save", 3))
        self.lesson = dict(card=self.store.put_json(self.card), team=self.team, reply=1, action=1)
        seed = self.store.put_json(current_start(deployment("prior", 4)))
        self.state = dict(model=self.team[2:], bank=[dict(card=seed, actor=self.team[:2])])
        self.base = dict(
            deepcopy(self.frame), attack=7, stars=0, line_course="tactical", after="before"
        )
        for j, o in enumerate(self.base["plan"]["offers"]):
            o["inputs"][:2] = [0, j]
            o["inputs"][-7] = 1
        self.forced = dict(self.base, played=1, after="better", line_offered=True)
        del self.forced["plan"]
        self.old, self.improved, self.played, self.protected = 3, 2, 2, 0
        self.calls = 0

    async def run_game(self, task, team):
        self.calls += 1
        self.assertIsNone(task["teacher"])
        new = team != self.team
        if task["card"]["family"] == "prior":
            return dict(self.hold, stars=self.protected if new else 0), [self.frame]
        if task["steps"][0] != "plan_trace":
            self.assertFalse(new)
            self.assertEqual(task["steps"][0], dict(offer=dict(stock=0, action=1)))
            return dict(self.hold, stars=self.improved), [self.forced]
        if new:
            f = dict(deepcopy(self.base), played=1, stock=1, after="better")
            f["plan"]["offers"][1]["logit"] = 3
            if self.played is None:
                return dict(stars=None, stop="repetition"), [f]
            return dict(self.hold, stars=self.played), [f]
        return dict(self.hold, stars=self.old), [self.base]

    async def propose(self, **kwargs):
        return await stars.advance(
            self.store,
            SimpleNamespace(run=self.run_game),
            self.state,
            [self.lesson],
            excluded=set(),
            steps=32,
            **kwargs,
        )

    async def test_partial_save_stays_out_of_the_win_bank(self):
        original = deepcopy(self.state)
        out = await self.propose()
        self.assertTrue(out["accepted"])
        self.assertTrue(out["stats"]["changed"])
        self.assertEqual(out["stats"]["corrections"], 1)
        self.assertEqual(out["state"]["bank"], original["bank"])
        self.assertEqual(
            out["state"]["saves"], [dict(card=self.lesson["card"], actor=self.team[:2], limit=2)]
        )
        self.assertEqual(original, self.state)

    async def test_protect_prior_near_losses_without_claiming_wins(self):
        pool = SimpleNamespace(run=self.run_game)
        fresh = [dict(card=self.lesson["card"], actor=self.team[:2])]
        for self.old in (0, 1, 2, 3):
            report = await stars.protect(self.store, pool, self.state, fresh, excluded=set())
            state = report["state"]
            self.assertEqual(state["model"], self.state["model"])
            self.assertEqual(len(state["bank"]), 1 + int(self.old == 0))
            self.assertEqual(
                [x["limit"] for x in state["saves"]], [self.old] if self.old in (1, 2) else []
            )
        self.assertNotIn("saves", self.state)
        with self.assertRaises(ValueError):
            await stars.protect(self.store, pool, self.state, fresh, excluded={"save"})
        with self.assertRaises(ValueError):
            await stars.protect(self.store, pool, self.state, fresh * 2, excluded=set())
        self.assertEqual(self.calls, 4)

    async def test_opponents_have_independent_limits_on_the_same_deployment(self):
        other = ["another", self.team[1]]
        first = dict(card=self.lesson["card"], actor=other)
        second = dict(first, actor=self.team[:2])

        async def game(task, team):
            self.assertEqual(task["card"], self.card)
            self.assertEqual(team[2:], self.team[2:])
            return dict(self.hold, stars=0 if team[:2] == other else 2), [self.base]

        report = await stars.protect(
            self.store, SimpleNamespace(run=game), self.state, [first, second], excluded=set()
        )
        state = report["state"]
        self.assertEqual(state["bank"][-1], first)
        self.assertEqual(state["saves"], [dict(second, limit=2)])
        starts = stars._starts(self.store, state, [self.lesson], set())
        self.assertIsNone(starts[-2]["lesson"])
        self.assertEqual(starts[-1]["lesson"], self.lesson)
        with self.assertRaises(ValueError):
            stars._starts(self.store, state, [dict(self.lesson, team=other + self.team[2:])], set())
        for change in (dict(family="alias"), dict(bot=not self.card["bot"])):
            card = self.store.put_json(dict(self.card, **change))
            fresh = [dict(card=card, actor=["third", self.team[1]])]
            with self.assertRaises(ValueError):
                stars._starts(self.store, state, [], set(), fresh=fresh)

    async def test_previous_save_can_tighten_or_graduate_on_a_real_win(self):
        self.state["saves"] = [dict(card=self.lesson["card"], actor=self.team[:2], limit=2)]
        self.old, self.improved = 2, 1
        for self.played in [1, 0]:
            out = await self.propose()
            self.assertTrue(out["accepted"])
            self.assertEqual(len(out["trials"]), 2)
            if self.played:
                self.assertEqual(out["state"]["saves"][0]["limit"], 1)
            else:
                self.assertFalse(out["state"]["saves"])
                self.assertEqual(len(out["state"]["bank"]), 2)

    async def test_regression_gap_or_missed_goal_roll_back_the_entire_step(self):
        for self.protected, self.played in [(1, 2), (0, None), (0, 3)]:
            out = await self.propose(suffix=False)
            self.assertTrue(out["stats"]["changed"])
            self.assertFalse(out["accepted"])
            self.assertEqual(out["state"], self.state)

    async def test_no_candidate_keeps_previous_bank(self):
        with patch.object(stars, "_fit", return_value=(None, dict(changed=False))):
            out = await self.propose()
        self.assertFalse(out["accepted"])
        self.assertEqual(out["state"], self.state)
        self.assertEqual(self.calls, 3)

    async def test_another_legal_alternative_cannot_replace_the_request(self):
        extra = deepcopy(self.base["plan"]["offers"][1])
        extra["action"] = 2
        self.base["plan"]["offers"].append(extra)
        self.forced["played"] = 2
        with patch.object(stars, "_fit") as fit:
            with self.assertRaises(ExceptionGroup) as error:
                await self.propose()
            self.assertRegex(str(error.exception.exceptions[0]), "requested action")
            fit.assert_not_called()

    def test_search_uses_probability_of_the_star_being_defended(self):
        frames = [
            dict(self.base, stars=stars, attack_prediction=dist)
            for stars, dist in [
                (0, [0.8, 0.1, 0.1, 0.0]),
                (0, [0.1, 0.8, 0.1, 0.0]),
                (1, [0.0, 0.1, 0.8, 0.1]),
                (2, [0.0, 0.0, 0.1, 0.9]),
                (3, [0.0, 0.0, 0.0, 1.0]),
            ]
        ]
        self.assertEqual(search.alternatives(frames, 2, 4)[:2], [(0, 1), (2, 1)])
        self.assertEqual(search.alternatives(frames, 3, 4)[:2], [(0, 1), (3, 1)])
        self.assertEqual(search.alternatives(frames, 1, 6), [(0, 1), (1, 1), (2, 1)])

    async def test_automatic_reanalysis_uses_current_card_and_tightens_limit(self):
        self.state["saves"] = [dict(card=self.lesson["card"], actor=self.team[:2], limit=2)]
        self.old, self.improved, self.played = 2, 1, 1
        out = await search.refine(
            self.store,
            SimpleNamespace(run=self.run_game),
            self.state,
            excluded=set(),
            budget=1,
            steps=32,
        )
        self.assertEqual(out["status"], "accepted")
        self.assertEqual(out["records"][0]["lesson"], self.lesson)
        self.assertEqual(out["state"]["saves"][0]["limit"], 1)
        self.assertEqual(len(out["state"]["bank"]), 1)

    async def test_automatic_search_stops_without_a_new_improvement(self):
        pool = SimpleNamespace(run=self.run_game)
        out = await search.refine(self.store, pool, self.state, excluded=set())
        self.assertEqual(out["status"], "complete")
        self.assertEqual(self.calls, 0)
        self.state["saves"] = [dict(card=self.lesson["card"], actor=self.team[:2], limit=2)]
        self.old = self.improved = 2
        out = await search.refine(self.store, pool, self.state, excluded=set())
        self.assertEqual(out["status"], "no_improvement")
        self.assertEqual(out["state"], self.state)
        self.assertIsNone(out["update"])

    async def test_stale_repeated_and_held_out_starts_never_run(self):
        for k in ("tune", "valid"):
            key = self.store.put_json(dict(self.card, split=k))
            with self.assertRaises(ValueError):
                stars._starts(self.store, self.state, [dict(self.lesson, card=key)], set())
        for excluded in ({"save"}, {geometry(self.card["position"])}, {"prior"}):
            with self.assertRaises(ValueError):
                stars._starts(self.store, self.state, [self.lesson], excluded)
        with self.assertRaises(ValueError):
            stars._starts(self.store, self.state, [self.lesson, self.lesson], set())
        self.lesson["team"] = self.team[:4] + ["other"]
        with self.assertRaises(ValueError):
            await self.propose()
        self.assertEqual(self.calls, 0)

    def test_partial_comparison_needs_a_single_verified_intervention(self):
        free = (dict(self.hold, stars=3), [self.base])
        finish = dict(self.hold, stars=2)
        suffix = dict(self.base, reply=2)
        for all_moves, n in [(False, 1), (True, 2)]:
            path = stars.demonstration(free, (finish, [self.forced, suffix]), 0, suffix=all_moves)
            self.assertEqual(len(path), n)
            self.assertEqual(path[0][1:], (0, 1))
        for goal, first, last in [
            (dict(finish, stars=3), self.forced, suffix),
            (dict(stop="turn_limit", stars=None), self.forced, suffix),
            (finish, dict(self.forced, line_offered=False), suffix),
            (finish, dict(self.forced, attack=99), suffix),
            (finish, self.forced, dict(suffix, played=1)),
        ]:
            with self.assertRaises(ValueError):
                stars.demonstration(free, (goal, [first, last]), 0, suffix=False)
