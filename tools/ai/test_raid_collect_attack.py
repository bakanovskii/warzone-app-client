import unittest
from collections import Counter

from collect_raid_attack import (
    _alternative,
    _diverse,
    _phase_plies,
    _search_target,
    probe_metrics,
    run,
)
from train_raid_attack_mix import examples
from train_raid_league_attack import branch_examples


class AttackCollectionTests(unittest.TestCase):
    def setUp(self):
        self.job = dict(family="map", defender="frozen", continuation="fixed", split="train")
        self.before = ["one", "two"]
        self.after = ["one", "two"]
        self.payout = 1
        self.exit = False

    def arena(self, turns, requests):
        (req,) = requests
        self.assertEqual(req["archived_budget"], 32)
        if "attack_trajectory_reference" in req:
            self.assertEqual(turns, 4)
            self.assertTrue(req["full_attack_trajectory"])
            step = dict(
                ply=2,
                chosen=1,
                actions=["finish", "left", "right"],
                visits=[1, 23, 8],
                inputs=[[float(i)] * 116 for i in range(3)],
                state_digest="a" * 64,
            )
            return [dict(raid=1, attack_trajectories=dict(archived_attack=[step]))]
        cfg = req["audit"]
        self.assertEqual(cfg["candidate"], cfg["reference"])
        alternative = "finish" if self.exit else "right"
        self.assertEqual(cfg["attack_probes"], [dict(ply=3, action=alternative)])

        def trace(prefix, last):
            return [
                dict(side="attack" if i % 2 else "defence", ply=i, action=m)
                for i, m in enumerate(prefix + [last], 1)
            ]

        def settlement(stars):
            return dict(termination="terminal", payout=dict(stars=stars, honor=1), plies=3)

        fork = dict(
            probe=cfg["attack_probes"][0],
            moves=trace(self.after, alternative),
            settlement=settlement(self.payout),
        )
        return [
            dict(
                raid=1,
                audit=dict(
                    moves=dict(candidate=trace(self.before, "left")),
                    candidate=settlement(0),
                    reference=settlement(0),
                    attacker_replacements=[fork],
                ),
            )
        ]

    def test_strict_branch_is_consumed_and_ties_are_skipped(self):
        self.job.update(
            attack="parent", attack_sha256="a" * 64, defence_sha256="b" * 64, layout_digest="c" * 64
        )
        row = run(self.job, self.arena, plies=[3])
        for name in ("attack", "attack_sha256", "defence_sha256", "layout_digest"):
            self.assertEqual(row[name], self.job[name])
        (pair,) = branch_examples(row, Counter(), {}, controlled=True)
        self.assertEqual(pair[0][pair[1], 0], 2)
        self.payout = 0
        row = run(self.job, self.arena, plies=[3])
        self.assertEqual(branch_examples(row, Counter(), {}, controlled=True), [])

    def test_diverse_prefers_another_visited_role_and_is_order_independent(self):
        names = [
            {"shot": {"actor": 1, "target": 7}},
            {"charge": {"actor": 3, "target": 7, "cell": [2, 1]}},
            {"shot": {"actor": 1, "target": 8}},
            {"shot": {"actor": 1, "target": 9}},
            {"move": {"actor": 3, "cell": [8, 8]}},
            "hold",
            "finish",
        ]
        inputs = [[float(i)] + [0.0] * 115 for i in range(len(names))]
        inputs[3][111] = 1  # eligible structure
        visits = [11, 8, 5, 1, 0, 3, 4]

        def select(order):
            step = dict(
                actions=[names[i] for i in order],
                inputs=[inputs[i] for i in order],
                visits=[visits[i] for i in order],
                chosen=order.index(0),
                state_digest="a" * 64,
            )
            return order[_alternative(step)], order[_diverse(step)]

        for order in (list(range(7)), list(reversed(range(7)))):
            self.assertEqual(select(order), (1, 3))
        visits[3] = 0
        self.assertEqual(select(list(range(7))), (1, 2))  # change target within role
        inputs[2] = inputs[0][:]
        self.assertEqual(select(list(range(7))), (1, 1))  # identical features
        visits[1] = 0
        self.assertIn(select(list(range(7)))[1], (3, 4))  # unvisited fallback

    def test_diverse_keeps_a_separate_exit_and_the_same_continuation(self):
        def arena(turns, requests):
            if "audit" in requests[0]:
                self.exit = requests[0]["audit"]["attack_probes"][0]["action"] == "finish"
                if len(requests[0]["audit"]["attack_probes"]) == 2:
                    return self._long_audit(requests[0]["audit"]["attack_probes"], 3)
                return self.arena(turns, requests)
            response = self.arena(turns, requests)
            response[0]["attack_trajectories"]["archived_attack"][0]["visits"] = [8, 23, 1]
            return response

        options = dict(plies=[3], extra_finish=True, search_targets=True)
        default = run(self.job, arena, **options)
        diverse = run(self.job, arena, probe_policy="diverse", **options)
        self.assertEqual(diverse["changed_plies"], [2])
        self.assertEqual(len(diverse["finish_pairs"]), 1)
        self.assertEqual(default["search_targets"], diverse["search_targets"])
        key = "ply3-action1"
        self.assertEqual(default["attack_trajectories"][key], diverse["attack_trajectories"][key])
        self.assertEqual(len(examples([diverse])[0]["wins"]), 2)
        with self.assertRaisesRegex(ValueError, "probe policy"):
            run(self.job, arena, probe_policy="unknown", **options)

    def test_probe_metrics_count_families_once_and_exclude_missing_or_identical(self):
        def collect():
            return run(self.job, self.arena, plies=[3], search_targets=True)

        win, repeated, unknown, identical, stars = (collect() for _ in range(5))
        unknown["opponents"]["ply3-action1"]["frozen"].update(termination="turn_limit", payout=None)
        identical["attack_trajectories"]["ply3-action2"][0]["inputs"][2] = [1.0] * 116
        stars["opponents"]["ply3-action1"]["frozen"]["payout"]["stars"] = 2
        self.payout = 0
        result = probe_metrics([win, repeated, unknown, identical, stars, collect()], seconds=1800)
        self.assertEqual(result["pairs"], 6)
        self.assertEqual(result["win_flips"], 2)
        self.assertEqual(result["win_families"], 1)
        self.assertEqual(result["per_hour"], 2)
        self.assertAlmostEqual(result["per_1000_root_visits"], 1000 / (6 * 32))
        for k in ("unresolved", "identical_features", "star_flips", "ties"):
            self.assertEqual(result[k], 1)
        with self.assertRaises(ValueError):
            probe_metrics([], seconds=0)
        self.assertIsNone(probe_metrics([])["per_1000_pairs"])

    def test_search_support_survives_forced_pair(self):
        self.exit = True
        row = run(self.job, self.arena, plies=[3], compare_finish=[3], search_targets=True)
        (root,) = row["search_targets"]
        self.assertEqual(root["visits"], [1, 23, 8])
        self.assertEqual(root["ply"], 2)
        self.assertEqual(row["endings"]["ply3-action0"], "finish")
        # The worker may compress each native root to the two played actions.
        for i, (t,) in enumerate(row["attack_trajectories"].values()):
            for name in ("actions", "visits", "inputs"):
                t[name] = [t[name][1], t[name][0]]
            t["chosen"] = i
        train, _, _ = examples([row])
        self.assertEqual(len(train["wins"]), 1)
        self.assertEqual(len(train["search"]), 1)
        with self.assertRaises(ValueError):
            run(self.job, self.arena, plies=[3], compare_finish=[5])

    def test_action_sample_and_ties_are_stable_across_permutations(self):
        names = [str(i) for i in range(20)]

        def choices(keys, seed):
            step = dict(
                ply=0,
                state_digest=seed,
                actions=keys,
                chosen=keys.index("0"),
                visits=[32 if n == "0" else 0 for n in keys],
                inputs=[[float(n)] * 116 for n in keys],
            )
            i = _alternative(step)
            root = _search_target(step, i, 32)
            self.assertEqual(len(root["actions"]), 5)
            self.assertEqual(root["legal"], 20)
            self.assertIn(keys[i], root["actions"])
            self.assertEqual(sum(root["visits"]), 32)
            return keys[i], set(root["actions"])

        picks = set()
        for i in range(12):
            expected = choices(names, str(i))
            self.assertEqual(expected, choices(names[::-1], str(i)))
            picks.add(expected[0])
        self.assertGreater(len(picks), 1)

    def test_repetition_protocol_is_fixed_across_forks_and_hashed(self):
        calls = []

        def arena(turns, requests):
            calls.append(requests[0].get("repetition_visits"))
            return self.arena(turns, requests)

        def digest(n):
            row = run(self.job, arena, plies=[3], repetition_visits=n)
            return row["attack_trajectories"]["ply3-action1"][0]["continuation_digest"]

        self.assertNotEqual(digest(3), digest(8))
        self.assertEqual(calls, [None, None, 8, 8])
        for n in (False, 2, 13):
            with self.assertRaises(ValueError):
                digest(n)

    def test_budget_and_requested_start_are_verified(self):
        self.job["raid"] = 2
        with self.assertRaisesRegex(ValueError, "attack start"):
            run(self.job, self.arena, plies=[3])

        def bad(turns, requests):
            data = self.arena(turns, requests)
            data[0]["attack_trajectories"]["archived_attack"][0]["visits"][0] += 1
            return data

        with self.assertRaisesRegex(ValueError, "budget"):
            run(self.job, bad, plies=[3])

    def test_force_finish_if_available(self):
        self.exit = True
        row = run(self.job, self.arena, plies=[3], compare_finish=True)
        self.assertIn("ply3-action0", row["attack_trajectories"])

    def test_optional_exit_does_not_duplicate_a_search_alternative(self):
        def arena(turns, requests):
            if "audit" in requests[0]:
                self.exit = True
                return self.arena(turns, requests)
            response = self.arena(turns, requests)
            response[0]["attack_trajectories"]["archived_attack"][0]["visits"] = [8, 23, 1]
            return response

        result = run(self.job, arena, plies=[3], extra_finish=True)
        self.assertNotIn("finish_pairs", result)
        with self.assertRaisesRegex(ValueError, "either"):
            run(self.job, arena, plies=[3], extra_finish=True, compare_finish=True)

    def test_stratified_plies_span_the_actual_game_without_replacement(self):
        for length in (0, 1, 2, 9, 12, 31, 183, 959, 960):
            for samples in (1, 2, 6):
                plies = _phase_plies(length, samples, "map", 17)
                self.assertEqual(plies, _phase_plies(length, samples, "map", 17))
                self.assertEqual(plies, sorted(set(plies)))
                self.assertEqual(len(plies), min(samples, (length + 1) // 2))
                self.assertTrue(all(1 <= p <= length and p % 2 for p in plies))
                if len(plies) > 2:
                    self.assertLessEqual(plies[0], 15)
                    self.assertGreaterEqual(plies[-1], length - 15)
        self.assertNotEqual(_phase_plies(960, 6, "map", 1), _phase_plies(960, 6, "map", 2))
        covered = {p for seed in range(2500) for p in _phase_plies(960, 6, "map", seed)}
        self.assertEqual(covered, set(range(1, 960, 2)))

    def test_training_opening_focus_keeps_middle_and_final_strata(self):
        for length in range(961):
            old = _phase_plies(length, 6, "map", 17)
            plies = _phase_plies(length, 6, "map", 17, opening_turns=40)
            self.assertEqual(len(plies), len(old))
            self.assertEqual(plies, sorted(set(plies)))
            self.assertTrue(all(1 <= p <= length and p % 2 for p in plies))
            if length <= 80:
                self.assertEqual(plies, old)
            if length >= 160:
                self.assertLess(plies[3], 80)
                self.assertGreater(plies[4], 80)
                self.assertEqual(plies[-1], old[-1])
        with self.assertRaises(ValueError):
            _phase_plies(960, 4, "map", 0, opening_turns=40)
        with self.assertRaises(ValueError):
            run(self.job, self.arena, plies=[1], opening_turns=40)

    def test_phase_prescan_excludes_payout_and_validates_replay(self):
        requests = []
        job = self.job | dict(raid=1, phase_seed=3)

        def replay(shift=False, missing=False, length=960, payout=0, extra=False):
            def arena(turns, batch):
                self.assertEqual(turns, 960)
                (request,) = batch
                requests.append(request)
                self.assertEqual(request["repetition_visits"], 6)
                if "audit" in request:
                    return self._long_audit(request["audit"]["attack_probes"], length)
                sparse = request.get("attack_trajectory_plies")
                digest = "b" if sparse and shift else "a"
                base = dict(raid=1, command_digests={"archived_attack": {"frozen": digest * 64}})
                if sparse is None:
                    self.assertNotIn("full_attack_trajectory", request)
                    return [
                        base
                        | dict(
                            opponents={
                                "archived_attack": {
                                    "frozen": dict(plies=length, payout=dict(stars=payout))
                                }
                            }
                        )
                    ]
                roots = [
                    dict(
                        ply=p - 1,
                        chosen=1,
                        actions=["finish", "left", "right"],
                        visits=[1, 23, 8],
                        inputs=[[float(i)] * 116 for i in range(3)],
                        state_digest=f"{p:064x}",
                    )
                    for p in sparse
                ]
                if missing:
                    roots.pop()
                return [base | dict(attack_trajectories=dict(archived_attack=roots))]

            return run(
                job,
                arena,
                turns=960,
                phase_samples=6,
                repetition_visits=6,
                search_targets=True,
                extra_finish=extra,
            )

        result = replay()
        self.assertEqual(len(requests), 3)
        probes = requests[-1]["audit"]["attack_probes"]
        self.assertEqual(len(probes), 6)
        self.assertGreater(probes[-1]["ply"], 940)
        self.assertTrue(all(p["action"] == "right" for p in probes))
        self.assertEqual(len(result["opponents"]), 12)
        self.assertEqual(len(result["search_targets"]), 6)
        self.assertEqual(len(examples([result])[0]["wins"]), 6)
        augmented = replay(extra=True)
        for key in ("search_targets", "attack_trajectories", "opponents", "endings"):
            self.assertEqual(result[key], augmented[key])
        self.assertEqual(len(augmented["finish_pairs"]), 6)
        batches, _, counts = examples([augmented])
        self.assertEqual(counts["train"]["extra_exit_labels"], 6)
        self.assertEqual(counts["train"]["labelled_states"], 6)
        self.assertEqual(len(batches["wins"]), 12)
        self.assertEqual(len(batches["search"]), 6)
        # Reproduce the worker's two-action compression while retaining the third outcome.
        for (t,) in augmented["attack_trajectories"].values():
            for field in ("inputs", "actions", "visits"):
                t[field] = t[field][1:]
            t["chosen"] -= 1
        self.assertEqual(examples([augmented])[2], counts)
        first = augmented["finish_pairs"][0]
        first["outcome"]["payout"]["stars"] = 0
        self.assertEqual(examples([augmented])[2]["train"]["extra_exit_labels"], 5)
        first["outcome"]["plies"] += 2
        with self.assertRaisesRegex(ValueError, "settle immediately"):
            examples([augmented])
        first["outcome"]["plies"] -= 2
        first["state_digest"] = "b" * 64
        with self.assertRaisesRegex(ValueError, "controlled fork"):
            examples([augmented])
        replay(payout=3)
        self.assertEqual(requests[-1]["audit"]["attack_probes"], probes)
        self.assertIsNone(replay(length=0))
        with self.assertRaisesRegex(ValueError, "trajectory"):
            replay(shift=True)
        with self.assertRaisesRegex(ValueError, "missing sparse"):
            replay(missing=True)
        with self.assertRaisesRegex(ValueError, "pilot length"):
            replay(length=961)

    def _long_audit(self, probes, length):
        trace = [
            dict(side="attack" if p % 2 else "defence", ply=p, action="left")
            for p in range(1, length + 1)
        ]
        base = dict(termination="terminal", payout=dict(stars=0, honor=1), plies=length)
        forks = [
            dict(
                probe=p,
                moves=trace[: p["ply"] - 1] + [dict(p, side="attack")],
                settlement=dict(base, payout=dict(stars=2, honor=2), plies=p["ply"]),
            )
            for p in probes
        ]
        return [
            dict(
                raid=1,
                audit=dict(
                    moves=dict(candidate=trace),
                    candidate=base,
                    reference=base,
                    attacker_replacements=forks,
                ),
            )
        ]

    def test_phase_sampling_rejects_mixed_and_oversized_requests(self):
        for n in (False, 0, 7, 42):
            with self.assertRaisesRegex(ValueError, "phase samples"):
                run(self.job, self.arena, phase_samples=n)
        for other in ({"plies": [3]}, {"compare_finish": True}):
            with self.assertRaisesRegex(ValueError, "phase samples"):
                run(self.job, self.arena, phase_samples=6, **other)

    def test_different_prefix_and_closed_test_rejected(self):
        self.after = ["one", "changed"]
        with self.assertRaisesRegex(ValueError, "prefix"):
            run(self.job, self.arena, plies=[3])
        with self.assertRaisesRegex(ValueError, "Closed"):
            run(self.job | dict(split="test"), self.arena, plies=[3])
        with self.assertRaises(ValueError):
            run(self.job, self.arena, plies=[2])
