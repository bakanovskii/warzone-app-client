"""Arena contract tests. Replace all native invocations with in-memory records."""

import asyncio
import json
import os
import subprocess
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow import forks, native, reanalysis
from tools.ai.raid_flow.store import FILES, encode
from tools.ai.test_raid_continuations import game

LOADER = ["/cluster/ld-linux-x86-64.so.2", "--library-path", "/cluster/runtime", "/cluster/arena"]


def result(stars=2, frames=(), commands="a" * 64):
    battle = dict(
        termination="turn_limit" if stars is None else "terminal",
        payout=None if stars is None else dict(stars=stars),
        plies=2 * len(frames),
    )
    return dict(
        raid=91,
        opponents=dict(archived_attack=dict(base=battle)),
        defence_line=frames,
        command_digests=dict(archived_attack=dict(base=commands)),
    )


def annotate(frames):
    for frame in frames:
        frame["line_course"] = ["tactical", "garrison", dict(intercept=7)][frame["played"]]
        if frame["played"] != frame["stock"]:
            frame["line_offered"] = True
        for j, o in enumerate(frame["plan"]["offers"]):
            o["inputs"][-7:-3] = [int(i == j) for i in range(4)]


def duel(cmd, **options):
    req = json.loads(options["input"])
    steps = req["defence_line"]
    assert req["line_follow_course"] is True
    steps = [dict(replay=x["offer"]) if isinstance(x, dict) and "offer" in x else x for x in steps]
    # The real arena keeps playing after the last requested observation.
    outcome, frames = game(length=5)(steps + ["stock"] * max(0, 5 - len(steps)))
    frames = frames[: len(steps)]
    annotate(frames)
    return subprocess.CompletedProcess(
        cmd,
        0,
        encode(dict(result(outcome["stars"], frames, outcome["digest"]), line_follow_course=True)),
    )


class NativeTests(unittest.TestCase):
    def test_attack_contest_checks_actual_replies_and_separates_forced_visits(self):
        for mode, extra in (("attack", {}), ("match", {"pair": True})):
            with self.assertRaisesRegex(ValueError, "isolated TRAIN"):
                self.simulate(mode, attack_contest="opening", **extra)
        self.card["split"] = "valid"
        with self.assertRaisesRegex(ValueError, "isolated TRAIN"):
            self.simulate("match", attack_contest="whole")
        self.arena.assert_not_called()
        self.card["split"] = "train"
        raw = result(frames=[{}])
        menu = [
            dict(
                id=i,
                terminal=False,
                visits=v,
                reply_visits=v - 1,
                inputs=[0.0] * 116,
                average=0.0,
                prior=0.1,
            )
            for i, v in enumerate([12, 12, 4, 4])
        ]
        raw["opponents"]["archived_attack"]["base"]["attack_contest"] = dict(
            decisions=1, overrides=0, opening=menu
        )
        self.reply(raw)
        out = self.simulate("match", attack_contest="opening")
        self.assertNotIn("roots", out)
        self.assertEqual(out["opening"], menu)
        menu[-1]["reply_visits"] = 0
        self.reply(raw)
        with self.assertRaisesRegex(ValueError, "missing reply"):
            self.simulate("match", attack_contest="opening")
        menu[-1]["terminal"] = True
        self.reply(raw)
        self.assertEqual(self.simulate("match", attack_contest="third")["opening"], menu)

    def test_planner_comparison_uses_no_teacher_or_external_actions(self):
        frame = dict(
            reply=1,
            stock="second",
            played="second",
            line_course="tactical",
            plan=dict(offers=[dict(action="second", logit=0.1), dict(action="first", logit=0.2)]),
            simulations=32,
            review=dict(planner="first", runner_up="second", values=[0.1, 0.3], extra=[4, 4]),
        )

        def trial():
            return self.simulate("match", planner_trial="plan_pair")

        def response(cmd, **kwargs):
            req = json.loads(kwargs["input"])
            self.assertEqual(req["defence_line"], ["plan_pair"] * 480)
            self.assertNotIn("line_teacher", req)
            return subprocess.CompletedProcess(
                cmd, 0, encode(dict(result(frames=[frame]), line_follow_course=True))
            )

        self.arena.side_effect = response
        self.assertEqual(trial()["switches"], 1)
        frame["simulations"] = 31
        with self.assertRaisesRegex(ValueError, "budget"):
            trial()
        frame["simulations"] = 32
        frame["review"]["extra"] = [5, 3]
        with self.assertRaisesRegex(ValueError, "pair review"):
            trial()
        frame["review"]["extra"] = [4, 4]
        frame["review"]["values"] = [0.1, 0.12]
        with self.assertRaisesRegex(ValueError, "pair review"):
            trial()
        frame["stock"] = frame["played"] = "first"
        self.assertEqual(trial()["switches"], 0)
        frame["search_target"] = {}
        with self.assertRaisesRegex(ValueError, "assisted"):
            trial()

    def test_planner_trial_cannot_use_held_out_cards_or_other_probes(self):
        for extra in (dict(pair=True), dict(teacher=2), dict(hyena_trial={})):
            with self.assertRaisesRegex(ValueError, "single TRAIN"):
                self.simulate("match", planner_trial="plan_pair", **extra)
        with self.assertRaisesRegex(ValueError, "Unexpected planner"):
            self.simulate("match", planner_trial="teacher")
        for self.card["split"] in ("valid", "tune"):
            with self.assertRaisesRegex(ValueError, "single TRAIN"):
                self.simulate("match", planner_trial="plan_pair")
        self.arena.assert_not_called()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)
        for f in FILES:
            (self.folder / f).write_text(f)
        self.card = dict(
            raid=91,
            position=dict(pvp=dict(messages=[])),
            mission=dict(opponent=dict(name="")),
            family="a",
            split="train",
        )
        self.ctx = patch.object(native.subprocess, "run")
        self.arena = self.ctx.start()
        self.addCleanup(self.ctx.stop)

    def simulate(self, mode, timeout=600, **kw):
        return native.run(
            dict(mode=mode, card=self.card, **kw),
            self.folder,
            LOADER,
            Path("/pack"),
            Path("/models"),
            timeout=timeout,
        )

    def reply(self, *results):
        self.arena.side_effect = [
            subprocess.CompletedProcess([], 0, encode(row)) for row in results
        ]

    def test_hyena_trial_keeps_interventions_and_examples_out_of_validation(self):
        with self.assertRaisesRegex(ValueError, "TRAIN"):
            self.simulate("match", hyena_trial={})
        self.card["position"]["maneuver_after_shot"] = True
        self.card["split"] = "valid"
        for opts in (
            dict(collect=True),
            dict(branches=True),
            dict(force={}),
            dict(force=dict(step=0)),
        ):
            with self.assertRaisesRegex(ValueError, "TRAIN"):
                self.simulate("match", hyena_trial=opts)
        self.arena.assert_not_called()
        self.reply(dict(result(), maneuvers=[]))
        game = self.simulate("match", hyena_trial={})
        self.assertEqual((game["stars"], game["maneuvers"]), (2, []))

    def test_stock_trace_is_opt_in_and_train_only(self):
        for mode, flag in (("match", True), ("attack", True), ("defence", 1)):
            with self.assertRaisesRegex(ValueError, "Stock trace"):
                self.simulate(mode, stock_trace=flag)
        self.card["split"] = "valid"
        with self.assertRaisesRegex(ValueError, "held-out"):
            self.simulate("defence", stock_trace=True)
        self.arena.assert_not_called()

    def test_stock_trace_preserves_teacher_prefix_and_free_maneuvers(self):
        _, path = game()(["stock"] * 3)
        annotate(path)
        for f in path:
            f.update(simulations=24, stars=2)
        path[1]["search_target"] = dict(negative_limit=32)
        normal = [
            {k: v for k, v in f.items() if k not in ("plan", "line_course", "simulations")}
            for f in path
        ]
        costs = [[0, 0, 2], [1, 2, 2], [0, 0, 2], [1, 1, 2]]

        def record(rows):
            raw = result(frames=rows)
            raw["opponents"]["archived_attack"]["base"].update(plies=7, command_costs=costs)
            return raw

        combined = dict(record(path), line_follow_course=True)
        self.reply(record(normal), combined)
        expected = self.simulate("defence")
        sample, (outcome, trace) = self.simulate("defence", stock_trace=True)
        first, second = [json.loads(c.kwargs["input"]) for c in self.arena.call_args_list]
        self.assertEqual(first["defence_line"], ["stock"] * 480)
        self.assertEqual(second["defence_line"], ["plan_trace"] * 480)
        self.assertEqual(second["line_teacher"], first["line_teacher"])
        self.assertTrue(second["line_follow_course"])
        self.assertEqual(sample, expected)
        self.assertEqual(sample["command_costs"], costs)
        self.assertEqual(outcome["digest"], expected["digest"])
        self.assertEqual(trace[1]["plan"], path[1]["plan"])
        self.assertNotIn("plan", trace[0])
        self.assertTrue(all("search_target" not in f and "line_course" in f for f in trace))
        del path[-1]["line_course"]
        self.reply(combined)
        with self.assertRaisesRegex(ValueError, "Incomplete ordinary"):
            self.simulate("defence", stock_trace=True)

    def test_menu_probe_truncates_observation_only(self):
        frame = dict(
            reply=1,
            attack=0,
            stock=1,
            played=1,
            legal=2,
            after="same",
            line_course="garrison",
            search_target=dict(budget=128, visits=[126, 2], menu_seeds=dict(minimum=2)),
        )
        forced = dict(frame, played=2, line_offered=True, after="changed")
        self.reply(
            dict(result(None, [frame]), line_follow_course=True),
            dict(result(0, [forced]), line_follow_course=True),
        )
        observed = self.simulate("menu", replies=[1], menu_visits=2)
        played = self.simulate("menu", replies=[1], menu_visits=2, play=True)
        self.assertEqual(observed["decisions"][0]["context"], played["decisions"][0]["context"])
        self.assertNotEqual(observed["trajectory"], played["trajectory"])
        self.assertEqual(played["outcome"]["stars"], 0)
        for call, step, cap in zip(
            self.arena.call_args_list, ["plan_trace", "teacher"], ["2", "960"], strict=True
        ):
            req = json.loads(call.kwargs["input"])
            self.assertEqual(req["line_teacher"], dict(budget=128, replies=[1], menu_visits=2))
            self.assertTrue(req["line_follow_course"])
            self.assertEqual(req["defence_line"], [step])
            self.assertEqual(call.args[0][7], cap)

    def test_menu_probe_refuses_multiple_interventions_and_held_out_starts(self):
        for invalid in [
            dict(menu_visits=5),
            dict(menu_probe="unknown"),
            dict(intervention="stock", play=True),
            dict(intervention="stock", menu_probe="trace", play=False),
            dict(intervention={"offer": dict(stock=1, action=1)}, menu_probe="trace", play=True),
            dict(play=True, replies=[1, 2]),
            dict(prefix=["teacher"]),
            dict(replies=[2, 2]),
        ]:
            with self.assertRaises(ValueError):
                self.simulate("menu", **(dict(replies=[1], menu_visits=1) | invalid))
        self.card["split"] = "valid"
        with self.assertRaisesRegex(ValueError, "held-out"):
            self.simulate("menu", replies=[1], menu_visits=2)
        self.arena.assert_not_called()

    def test_menu_trace_checks_real_counts_and_captures_the_next_reply(self):
        trial = dict(offer=dict(stock=1, action=2))
        target = dict(
            budget=128,
            source_indices=[0, 1],
            visits=[1, 127],
            menu_seeds=dict(minimum=0, source_indices=[0]),
            inspection=dict(
                probe="trace",
                simulations=[[0, -0.7]] + [[1, 0.5]] * 127,
                edges=[dict(index=0), dict(index=1)],
                contenders=[],
            ),
        )
        frame = dict(
            reply=1,
            stock=1,
            played=2,
            attack=5,
            legal=2,
            after="next",
            line_course="tactical",
            line_offered=True,
            search_target=target,
        )
        following = dict(reply=2, stock=1, played=1, attack=4, after="end", line_course="tactical")
        raw = dict(result(0, [frame, following]), line_follow_course=True)
        bad = deepcopy(raw)
        bad["defence_line"][0]["search_target"]["inspection"]["simulations"][1] = [0, 0]
        self.reply(raw, bad)
        args = dict(menu_visits=0, menu_probe="trace", intervention=trial, play=True, replies=[1])
        res = self.simulate("menu", **args)
        self.assertEqual(res["decisions"][0]["next_attack"], 4)
        self.assertEqual(
            json.loads(self.arena.call_args.kwargs["input"])["defence_line"], [trial, "stock"]
        )
        with self.assertRaisesRegex(ValueError, "simulation trace"):
            self.simulate("menu", **args)

    def test_menu_probe_rejects_missing_visits(self):
        frame = dict(
            reply=1,
            stock=1,
            played=1,
            line_course=None,
            search_target=dict(budget=128, visits=[124, 2], menu_seeds=dict(minimum=2)),
        )
        self.reply(dict(result(None, [frame]), line_follow_course=True))
        with self.assertRaisesRegex(ValueError, "budget"):
            self.simulate("menu", replies=[1], menu_visits=2)

    def test_isolated_match(self):
        self.card["split"] = "valid"
        self.reply(result(None))
        with patch.dict(os.environ, LAB_UNRELATED="test", LAB_RAID_ATTACK_STARS="1"):
            self.assertEqual(
                self.simulate("match"), dict(stars=None, stop="turn_limit", digest="a" * 64)
            )
        cmd = self.arena.call_args.args[0]
        self.assertEqual(cmd[:8], [*LOADER, "--raid-defence-stress", "/pack", "64", "960"])
        options = self.arena.call_args.kwargs
        self.assertEqual(options["cwd"], self.folder)
        self.assertNotIn("LAB_UNRELATED", options["env"])
        self.assertEqual(options["env"]["LAB_RAID_ATTACK_STARS"], "0")
        req = json.loads(options["input"])
        self.assertNotIn("defence_line", req)
        self.assertEqual(req["archived_budget"], 32)
        self.assertEqual(req["defenders"], ["base"])
        self.assertEqual(json.loads((self.folder / "league.json").read_bytes()), [native.LEAGUE])

    def test_grouped_native_match(self):
        raw = result(1)
        raw["opponents"]["archived_attack"]["other"] = result(3)["opponents"]["archived_attack"][
            "base"
        ]
        raw["command_digests"]["archived_attack"]["other"] = "b" * 64
        self.reply(raw)
        pair = self.simulate("match", pair=True)
        self.assertEqual([x["stars"] for x in pair], [1, 3])
        self.assertEqual([x["digest"] for x in pair], ["a" * 64, "b" * 64])
        self.assertEqual(
            json.loads(self.arena.call_args.kwargs["input"])["defenders"], ["base", "other"]
        )
        second = json.loads((self.folder / "league.json").read_bytes())[1]
        self.assertEqual(second["policy"], "other.policy.json")
        with self.assertRaisesRegex(ValueError, "Pairing"):
            self.simulate("attack", pair=True)

    def test_invalid_inputs(self):
        for split in ("valid", "tune"):
            self.card["split"] = split
            for mode in ("probe", "fork", "branch", "attack", "defence", "joint"):
                with self.assertRaisesRegex(ValueError, "held-out"):
                    self.simulate(mode)
        self.card["mission"]["opponent"]["name"] = "name"
        with self.assertRaisesRegex(ValueError, "anonymous"):
            self.simulate("match")
        self.arena.assert_not_called()

    def test_invalid_result(self):
        bad = result()
        bad["opponents"]["archived_attack"]["base"]["settled_at_stop"] = True
        self.reply(dict(result(), raid=90), result(5), bad)
        for _ in range(3):
            with self.assertRaises(ValueError):
                self.simulate("match")

    def test_attack_deep_preserves_scored_outcome_and_command(self):
        frames = game(length=1)(["stock"])[1]
        root = dict(
            ply=0,
            state_digest="b" * 64,
            chosen=0,
            actions=[[], ["else"]],
            inputs=[[0.0] * 116, [1.0] * 116],
            visits=[21, 11],
        )
        original = dict(result(2, frames), attack_trajectories=dict(archived_attack=[root]))
        shadow = deepcopy(original)
        shadow["opponents"]["archived_attack"]["base"]["payout"]["stars"] = 0
        alt = shadow["attack_trajectories"]["archived_attack"][0]
        alt["visits"] = [30, 226]
        self.reply(original, shadow)
        data = self.simulate("attack", deep=True, seed=97)
        self.assertEqual(data["stars"], 2)
        self.assertEqual(data["attack_teacher"]["mode_changed"], 1)
        self.assertEqual(data["roots"][0]["visits"], [30, 226])
        self.assertEqual(data["roots"][0]["control_visits"], 32)
        first, last = self.arena.call_args_list
        self.assertEqual(first.args[0][7], "960")
        self.assertEqual(last.args[0][7], "2")
        self.assertEqual(last.args[0][:4], LOADER)
        before, after = [json.loads(c.kwargs["input"]) for c in (first, last)]
        self.assertNotIn("replay_targets_only", before)
        self.assertIs(after["replay_targets_only"], True)
        self.assertEqual(len(before["attack_trajectory_plies"]), 6)
        self.assertEqual(after["attack_trajectory_plies"], [1])
        self.assertEqual(after["archived_budget"], 256)
        self.assertEqual(after["line_attack_prefix"], [frames[0]["attack"]])
        self.assertEqual(after["defence_line"][0]["replay"]["after"], frames[0]["after"])
        self.reply(original, shadow)
        joint = self.simulate("joint", deep=True, seed=97)
        self.assertEqual(joint["roots"], data["roots"])
        before, after = [json.loads(c.kwargs["input"]) for c in self.arena.call_args_list[-2:]]
        self.assertIn("line_teacher", before)
        self.assertNotIn("line_teacher", after)
        self.assertNotIn("replay_targets_only", before)
        self.assertIs(after["replay_targets_only"], True)
        for key, bad in (("chosen", 1), ("state_digest", "other"), ("visits", [1, 2])):
            broken = deepcopy(shadow)
            broken["attack_trajectories"]["archived_attack"][0][key] = bad
            self.reply(original, broken)
            with self.assertRaises(ValueError):
                self.simulate("attack", deep=True)

    def test_reanalysis_no_prefix_and_sparse_root(self):
        self.reply(dict(result(0), attack_trajectories=dict(archived_attack=[])))
        data = self.simulate("attack", deep=True)
        self.assertIn("reason", data["attack_teacher"])
        self.arena.assert_called_once()
        root = dict(
            ply=2,
            state_digest="d",
            actions=list(range(65)),
            chosen=64,
            inputs=[[0.0] * 116] * 65,
            visits=[0] * 64 + [32],
        )
        sample = reanalysis.sparse(root, 32, "seed")
        self.assertEqual(len(sample["ids"]), 49)
        self.assertEqual(sample["ids"][-1], 64)
        self.assertEqual(sample["inclusion"], 0.75)
        with self.assertRaisesRegex(ValueError, "visits"):
            reanalysis.sparse(root, 256, "seed")

    def test_defence_targets_and_weights(self):
        frames = game(length=2)(["stock"] * 2)[1]
        for frame in frames:
            frame.update(
                attack_prediction=[0.5, 0.5, 0, 0],
                search_target={"visits": [8, 120], "negative_limit": 32},
            )
        self.reply(result(0, frames))
        data = self.simulate("defence", seed=44)
        req = json.loads(self.arena.call_args.kwargs["input"])
        self.assertEqual(req["line_teacher"]["budget"], 128)
        self.assertEqual(req["line_teacher"]["negative_limit"], 32)
        self.assertEqual(len(req["line_teacher"]["replies"]), 6)
        self.assertEqual(data["sampled_replies"], [1, 2])
        self.assertEqual(data["frames"][0]["criticality"], [0, 0])
        self.assertEqual(data["frames"][1]["criticality"], [1, 0])
        mass, _ = reanalysis.focus_weights([data], [("a",), ("a",)], "defence")
        self.assertAlmostEqual(mass[1], 2 / 3)

    def test_deep_fork_and_probe(self):
        self.arena.side_effect = duel
        with patch.object(forks, "fork_priority", side_effect=lambda frames, i, seed: -i):
            search = self.simulate("fork")
        self.assertEqual(self.arena.call_count, 9)
        self.assertEqual(len(search["search"]), 9)
        self.assertEqual(len(search["pairs"]), 5)
        self.assertEqual(sum(r["via_followup"] for r in search["pairs"]), 4)
        self.assertEqual([x["reply"] for x in search["labels"]], [5])
        self.assertEqual(search["line"]["pivots"], list(range(5)))
        probe = self.simulate("probe", line=search["line"])
        self.assertEqual(probe["status"], "verified")
        self.assertEqual(probe["free"]["stars"], 2)
        self.assertEqual(probe["frontier"]["reply"], 5)
        self.assertEqual(probe["free_matched"], 0)
        self.assertIsNone(search["route"])
        self.assertEqual(probe["frontier"]["prefix"], [0, 1, 2, 3])
        self.assertEqual(self.simulate("probe")["status"], "ordinary")

    def test_sibling_rollouts_overlap_without_changing_tree_or_commands(self):
        self.arena.side_effect = duel
        active = peak = 0

        async def run(steps, teacher):
            nonlocal active, peak
            active += 1
            peak = max(peak, active)
            await asyncio.sleep(0)
            active -= 1
            return self.simulate("branch", steps=steps, teacher=teacher)

        with patch.object(forks, "fork_priority", side_effect=lambda frames, i, seed: -i):
            reference = self.simulate("fork")
            observed = asyncio.run(forks.parallel_fork(self.card["family"], run))
        self.assertEqual(peak, 4)
        self.assertEqual(reference, observed)
        self.assertEqual(len(observed["search"]), 9)
        for call in self.arena.call_args_list:
            line = json.loads(call.kwargs["input"])["defence_line"]
            self.assertLessEqual(len(line), forks.raid_continuations.MAX_REPLY)
            if line[0] == "plan_trace":
                self.assertEqual(len(line), 192)
        with self.assertRaisesRegex(ValueError, "Invalid branch"):
            self.simulate("branch", steps=["teacher"], teacher=None)

    def test_slow_root_leaves_do_not_block_the_counter_or_its_descendants(self):
        self.arena.side_effect = duel

        async def check():
            reference = self.simulate("fork")
            requests = [
                json.loads(call.kwargs["input"])["defence_line"]
                for call in self.arena.call_args_list
            ]
            self.assertEqual(len(requests), 9)
            started = asyncio.Event()
            release = asyncio.Event()
            calls = []

            async def run(steps, teacher):
                index = requests.index(steps)
                calls.append(index)
                if index == 1:
                    await started.wait()
                elif index in (2, 4, 5):
                    if {2, 4, 5}.issubset(calls):
                        started.set()
                    await release.wait()
                elif index == 8:
                    release.set()
                return self.simulate("branch", steps=steps, teacher=teacher)

            async with asyncio.timeout(3):
                observed = await forks.parallel_fork(self.card["family"], run)
            self.assertEqual(observed, reference)
            self.assertCountEqual(calls, range(9))

        with patch.object(forks, "fork_priority", side_effect=lambda frames, i, seed: -i):
            asyncio.run(check())

    def test_last_move_has_three_wide_probes_and_no_counter(self):
        self.arena.side_effect = duel

        async def run(steps, teacher):
            return self.simulate("branch", steps=steps, teacher=teacher)

        with patch.object(forks, "fork_priority", side_effect=lambda frames, i, seed: i):
            reference = self.simulate("fork")
            self.arena.reset_mock()
            observed = asyncio.run(forks.parallel_fork(self.card["family"], run))
        self.assertEqual(self.arena.call_count, 6)
        self.assertEqual([r["arm"] for r in observed["search"]][2:], ["teacher"] + ["wide"] * 3)
        self.assertEqual(observed, reference)

    def test_leaf_failure_or_cancellation_drains_all_overlapping_jobs(self):
        self.arena.side_effect = duel

        async def check(cancel):
            started = asyncio.Event()
            active = set()

            async def run(steps, teacher):
                if steps[0] == "plan_trace":
                    return self.simulate("branch", steps=steps, teacher=teacher)
                task = asyncio.current_task()
                active.add(task)
                try:
                    if len(active) == 4:
                        started.set()
                    if teacher and not cancel:
                        await started.wait()
                        raise ValueError("teacher failed")
                    await asyncio.Event().wait()
                finally:
                    active.remove(task)

            async with asyncio.timeout(3):
                search = asyncio.create_task(forks.parallel_fork(self.card["family"], run))
                if cancel:
                    await started.wait()
                    search.cancel()
                    with self.assertRaises(asyncio.CancelledError):
                        await search
                else:
                    with self.assertRaisesRegex(ValueError, "teacher failed"):
                        await search
                self.assertFalse(active)

        for cancel in (False, True):
            asyncio.run(check(cancel))

    def test_extend_only_the_free_suffix_of_a_single_planner_intervention(self):
        steps = ["plan_trace"] * 192
        steps[0] = dict(offer=dict(stock=0, action=1))
        frames = [dict(reply=i + 1, stock=0, played=0, line_course="tactical") for i in range(253)]
        frames[0].update(played=1, line_offered=True)
        self.reply(dict(result(1, frames), line_follow_course=True))
        _, recorded = self.simulate("branch", steps=steps, full_trace=True)
        self.assertEqual(len(recorded), 253)
        line = json.loads(self.arena.call_args.kwargs["input"])["defence_line"]
        self.assertEqual(len(line), 480)
        self.assertEqual(line[:192], steps)
        self.assertEqual(set(line[192:]), {"plan_trace"})
        for bad in (steps[:-1], [steps[0], *steps[:-1]], ["teacher", *steps[1:]], line):
            with self.assertRaises(ValueError):
                self.simulate("branch", steps=bad, full_trace=True)
        self.assertEqual(self.arena.call_count, 1)

    def test_full_trace_replays_only_declared_train_offers_with_native_provenance(self):
        steps = ["plan_trace"] * 192
        frames = [dict(reply=i + 1, stock=0, played=0, line_course="tactical") for i in range(5)]
        for i in (0, 2):
            frames[i].update(played=1, line_offered=True)
            steps[i] = dict(offer=dict(stock=0, action=1))
        task = dict(steps=steps, full_trace=True, trace_pivots=[0, 2])
        self.reply(dict(result(0, frames), line_follow_course=True))
        self.assertEqual(self.simulate("branch", **task)[1], frames)
        for wrong in ([0], [0, 1], [False, 2], [0, 2, 2], [2, 0]):
            with self.assertRaises(ValueError):
                self.simulate("branch", **dict(task, trace_pivots=wrong))
        for bad in (
            dict(full_trace=False),
            dict(steps=[*steps[:1], "teacher_offer", *steps[2:]], teacher=2),
            dict(steps=[dict(offer=dict(stock=1, action=1)), *steps[1:]]),
        ):
            with self.assertRaises(ValueError):
                self.simulate("branch", **dict(task, **bad))
        with patch.dict(self.card, split="valid"), self.assertRaises(ValueError):
            self.simulate("branch", **task)
        self.assertEqual(self.arena.call_count, 1)
        for bad in (dict(line_offered=False), dict(played=2), dict(stock=2), dict(played=0)):
            self.reply(
                dict(result(0, [dict(frames[0], **bad), *frames[1:]]), line_follow_course=True)
            )
            with self.assertRaisesRegex(ValueError, "requested sequence"):
                self.simulate("branch", **task)

    def test_full_planner_trace_must_reach_the_reported_horizon(self):
        steps = ["plan_trace"] * 192
        frames = [dict(reply=i + 1, stock=0, played=0, line_course="tactical") for i in range(253)]
        raw = dict(result(1, frames), line_follow_course=True)
        for line in (frames[:192], [*frames[:-1], frames[-2]]):
            self.reply(dict(raw, defence_line=line))
            with self.assertRaisesRegex(ValueError, "Incomplete full planner trace"):
                self.simulate("branch", steps=steps, full_trace=True)

    def test_root_alternatives_do_not_depend_on_the_winner(self):
        schedules = []
        for stock in (0, 2):

            def rollout(steps, teacher=None, stock=stock):
                full = steps + ["stock"] * (6 - len(steps))
                full = [dict(replay=x["offer"]) if isinstance(x, dict) else x for x in full]
                result, path = game(length=6, payout=lambda h: 3 if any(h) else stock)(full)
                annotate(path)
                return result, path[: len(steps)]

            with patch.object(forks, "fork_priority", side_effect=lambda frames, i, seed: -i):
                report = forks.deep_fork("f", rollout)
            roots = [n for n in report["search"] if n["depth"] == 1]
            self.assertEqual([n["arm"] for n in roots], ["puct", "teacher", "wide", "wide"])
            self.assertLessEqual(len(report["search"]), 9)
            schedules.append([n["steps"] for n in roots])
            self.assertEqual(len([r for r in report["labels"] if r["parent"] == 0]), 3)
            for row in report["labels"]:
                self.assertEqual((row["better_stars"], row["worse_stars"]), (stock, 3))
                self.assertFalse(row["prefer_forced"])
        self.assertEqual(*schedules)

    def test_reaching_an_earlier_choice_is_required(self):
        from tools.ai import raid_plan_update as plan

        def rollout(steps, teacher=None):
            steps = [dict(replay=x["offer"]) if isinstance(x, dict) else x for x in steps]
            score, frames = game(length=2, payout=lambda path: 0 if path == [0, 1] else 2)(steps)
            annotate(frames)
            return score, frames

        with patch.object(forks, "fork_priority", side_effect=lambda frames, i, seed: i):
            result = forks.deep_fork("f", rollout)
        route = result["route"]
        self.assertEqual(len(route["prefix"]), 1)
        self.assertEqual(route["reply"], 2)
        final = plan.examples(result["labels"])
        self.assertEqual(len(final), 1)
        other = dict(route, family="g")
        rows = final + [dict(final[0], family="g")]
        check = plan.route_check([route, other], rows)
        # Column one is the command index. Always choosing 1 fails both prefixes.
        self.assertEqual(check(lambda x: x[:, :, 1].neg().add(1).abs().neg()), (0, 2))

        def one_correct(x):
            z = -(x[:, :, 1] - 1).abs()
            z[2, 0] = 2
            return z

        self.assertEqual(check(one_correct), (1, 2))
        self.assertEqual(check(lambda x: -(x[:, :, 1] - x[:, :, 0]).abs()), (2, 2))
        for bad in (
            dict(final[0], rehearsal=True),
            dict(final[0], verified=False),
            dict(final[0], split="valid"),
        ):
            with self.assertRaisesRegex(ValueError, "Unverified"):
                plan.route_check([route], [bad])
        with self.assertRaisesRegex(ValueError, "Unverified"):
            plan.route_check([route, route], rows)
        root = rollout(["stock"] * 2)[1]
        del root[0]["plan"]
        self.assertIsNone(forks.verified_route("f", root, result))

    def test_require_course_tracking_and_exact_prefix(self):
        self.reply(result())
        with self.assertRaisesRegex(ValueError, "course tracking"):
            self.simulate("probe")
        frames = game(length=2)(["stock", "stock"])[1]
        annotate(frames)
        bad = deepcopy(frames)
        bad[0]["line_course"] = "garrison"
        with self.assertRaisesRegex(ValueError, "prefix diverged"):
            forks._decision(frames, bad, 1)
        bad[0].update(played=1, line_course="tactical", line_offered=True)
        with self.assertRaisesRegex(ValueError, "does not match"):
            forks.raid_continuations.check_course(frames[0], bad[0])

    def test_middle_and_last_windows_supply_real_routes(self):
        from tools.ai import raid_plan_update as plan

        for reply, window in [(80, 1), (192, 2)]:
            family = next(
                str(j)
                for j in range(100)
                if int(forks.fingerprint(["defence-window", str(j)]), 16) % 3 == window
            )

            def rollout(steps, teacher=None, reply=reply):
                full = steps + ["stock"] * (192 - len(steps))
                full = [dict(replay=x["offer"]) if isinstance(x, dict) else x for x in full]
                score, frames = game(length=192, payout=lambda h: 0 if h[reply - 1] == 1 else 2)(
                    full
                )
                annotate(frames)
                return score, frames[: len(steps)]

            with patch.object(forks, "fork_priority", side_effect=lambda frames, i, seed: i):
                out = forks.deep_fork(family, rollout)
            self.assertLessEqual(len(out["search"]), 9)
            self.assertEqual(out["search"][1]["steps"], ["stock"] * (reply - 1) + ["puct"])
            self.assertEqual(out["search"][2]["steps"], ["stock"] * (reply - 1) + ["teacher_offer"])
            self.assertEqual(out["route"]["reply"], reply)
            (label,) = plan.examples(out["labels"])
            self.assertEqual(label["audit"]["root_size"], 192)
            self.assertEqual(label["reply"], reply)
            self.assertEqual(len(plan.head_targets([], [label], {family})), 1)
            with self.assertRaises(ValueError):
                plan.examples([dict(label, reply=193)])

    def test_teacher_offer_reaches_heads_but_cannot_claim_a_compact_route(self):
        from tools.ai import raid_plan_update as plan

        def duel_with_extra(steps, teacher=None):
            step = steps[0]
            alt = step == "teacher_offer"
            action = 2 if alt else int(step == "puct")
            score, path = game(length=1, payout=lambda h: 0 if h[0] == 2 else 1)(
                [dict(replay=dict(stock=0, action=action))]
            )
            annotate(path)
            frame = path[0]
            offers = frame["plan"]["offers"]
            for i, offer in enumerate(offers):
                offer["source_index"] = i
            if alt:
                self.assertEqual(teacher, 1)
                frame.update(teacher_index=2, line_course="tactical")
                offers[-1]["inputs"][-7:-3] = [1, 0, 0, 0]
                offers[-1]["logit"] = 4
            else:
                offers.pop()
            return score, path

        result = forks.deep_fork("f", duel_with_extra)
        (label,) = result["labels"]
        self.assertTrue(label["heads_only"])
        self.assertEqual(label["review"]["ordinary"], 0)
        self.assertEqual(label["review"]["alternative"], 2)
        self.assertEqual(label["review"]["prefix"], forks.fingerprint([]))
        self.assertEqual(label["audit"], dict(root_size=192, step="teacher_offer", tail_size=0))
        self.assertIsNone(result["route"])
        self.assertEqual(plan._batch([], [label], {"f"}, {}), [])
        self.assertEqual(len(plan.head_targets([], [label], {"f"})), 1)
        self.assertEqual(plan.propose({}, [label])[1]["pairs"], 0)
        base = duel_with_extra(["stock"])[1][0]
        changed = duel_with_extra(["teacher_offer"], 1)[1][0]
        for bad in [dict(changed, teacher_index=1), dict(changed, line_course="garrison")]:
            with self.assertRaises(ValueError):
                forks.raid_continuations.comparison_frame(base, bad)
        changed["plan"]["offers"][0]["inputs"][0] += 1
        with self.assertRaisesRegex(ValueError, "compact menu"):
            forks.raid_continuations.comparison_frame(base, changed)

    def test_deep_search_requires_the_requested_budget(self):
        frame = game(length=1)(["puct"])[1][0]
        annotate([frame])
        frame["search_target"] = dict(
            budget=128, visits=[128], source_indices=[2], selected_index=0
        )
        self.reply(dict(result(0, [frame]), line_follow_course=True))
        _, rows = self.simulate("branch", steps=["teacher_offer"], teacher=1)
        self.assertEqual(rows[0]["teacher_index"], 2)
        self.assertNotIn("search_target", rows[0])
        frame["search_target"]["visits"] = [24]
        self.reply(dict(result(0, [frame]), line_follow_course=True))
        with self.assertRaisesRegex(ValueError, "Unverified deep-search"):
            self.simulate("branch", steps=["teacher_offer"], teacher=1)
        with self.assertRaisesRegex(ValueError, "Invalid branch"):
            self.simulate("branch", steps=["teacher_offer"], teacher=None)

    def test_full_trace_can_follow_one_verified_teacher_offer(self):
        frames = game(length=3)(["stock", "puct", "stock"])[1]
        annotate(frames)
        frames[1]["search_target"] = dict(
            budget=128, visits=[128], source_indices=[2], selected_index=0
        )
        self.reply(dict(result(0, frames), line_follow_course=True))
        steps = ["plan_trace", "teacher_offer"] + ["plan_trace"] * 190
        _, rows = self.simulate("branch", steps=steps, teacher=2, full_trace=True)
        self.assertEqual(len(rows), 3)
        self.assertEqual(rows[1]["teacher_index"], 2)
        request = json.loads(self.arena.call_args.kwargs["input"])
        self.assertEqual(request["line_teacher"], dict(budget=128, replies=[2]))
        self.assertEqual(request["defence_line"][2:], ["plan_trace"] * 478)
        for teacher, prefix in (
            (None, steps[:2]),
            (1, steps[:2]),
            (2, ["plan_trace", "teacher"]),
            (2, [dict(offer=dict(stock=0, action=1)), "teacher_offer"]),
            (2, ["teacher_offer", "teacher_offer"]),
        ):
            with self.assertRaises(ValueError):
                self.simulate("branch", steps=prefix + steps[2:], teacher=teacher, full_trace=True)
        with self.assertRaisesRegex(ValueError, "Invalid branch"):
            self.simulate("branch", steps=steps, teacher=2)
        self.assertEqual(self.arena.call_count, 1)

    def test_explore_menu_on_agreement_and_reject_missing_choice(self):
        def rollout(steps, teacher=None):
            steps = [dict(replay=x["offer"]) if isinstance(x, dict) else x for x in steps]
            score, frames = game(length=1)(steps)
            annotate(frames)
            frames[0]["plan"]["baseline"] = 0
            return score, frames

        report = forks.deep_fork("f", rollout)
        self.assertEqual(report["search"][1]["steps"], [dict(offer=dict(stock=0, action=1))])
        self.assertEqual(report["line"]["frames"][0]["line_course"], "garrison")
        score, path = rollout(["stock"])
        path[0]["plan"]["offers"].pop(1)
        play = unittest.mock.Mock(return_value=(score, path))
        probe = forks.raid_continuations.probe("f", report["line"], play)
        self.assertEqual(probe["status"], "outside_menu")
        play.assert_called_once()

    def test_combined_deadline_and_fork_divergence(self):
        self.arena.side_effect = duel
        with patch.object(native.time, "monotonic", side_effect=[0, 1, 3]):
            with self.assertRaisesRegex(TimeoutError, "deadline"):
                self.simulate("fork", timeout=2)
        self.arena.assert_called_once()
        frames = game(length=2)(["stock"] * 2)[1]
        annotate(frames)
        bad = deepcopy(frames)
        bad[0]["attack"] = [99]
        self.reply(
            dict(result(2, frames), line_follow_course=True),
            dict(result(0, bad), line_follow_course=True),
        )
        with self.assertRaisesRegex(ValueError, "diverged|Different"):
            self.simulate("fork")


if __name__ == "__main__":
    unittest.main()
