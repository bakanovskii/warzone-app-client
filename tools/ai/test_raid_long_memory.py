"""CPU-only contracts for refreshing old starts with current training weights."""

import json
import math
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow import continuity, guard_replay, learner, sampling
from tools.ai.raid_flow.decks import geometry
from tools.ai.raid_flow.engine import Flow
from tools.ai.raid_flow.native import LEAGUE
from tools.ai.raid_flow.store import Store, encode, fingerprint


def value(probabilities):
    head = dict(
        hidden=[dict(weights=[0] * 119, bias=0, output=[0] * 4)],
        output_bias=[math.log(p) for p in probabilities],
    )
    return dict(format="warzone-self-play-value-v5", pvp_head=head)


class LongMemory(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.store = Store(tmp.name)
        self.predictions = {}
        self.team = self.model("current", [0.25] * 4)
        self.peer = self.model("tested", [0.5] + [1 / 6] * 3)
        self.history = [dict(family=f"old{i:02}", split="train", position=i) for i in range(20)]
        self.fresh = [dict(family=f"new{i}", split="train", position=i) for i in range(10)]
        self.decks = SimpleNamespace(
            train={c["family"] for c in self.history + self.fresh},
            get=lambda split, step: self.fresh,
        )
        self.memory = [
            dict(
                family=c["family"],
                card=self.store.put_json(c),
                last=-100 + i,
                difficulty=i / 20,
                visits=0,
            )
            for i, c in enumerate(self.history)
        ]
        self.memory[12]["watch"] = True
        self.snapshot = dict(
            version=0,
            offset=40,
            team=self.team,
            memory=self.store.put_json(self.memory),
            safety=dict(defence=self.peer[2:], retry=[self.entry(i) for i in (4, 5, 6)]),
            win_review=[self.entry(4), self.entry(7)],
            scheduled_wins=[dict(age=38, entry=self.entry(8))],
        )
        self.calls = []

    def model(self, name, probabilities):
        key = self.store.put(encode(value(probabilities)))
        self.predictions[key] = probabilities
        return [name, name + "-leaf", name + "-policy", key, name + "-planner"]

    def entry(self, i):
        return self.store.put_json(dict(card=self.history[i], actor=[str(i), "old-leaf"]))

    async def run_game(self, task, team):
        self.calls.append((task, team))
        return dict(
            family=task["card"]["family"],
            split="train",
            attack=fingerprint(team[:2]),
            model=fingerprint([LEAGUE, *team[2:]]),
            digest=fingerprint([task, team]),
            stars=1,
            stop="terminal",
            plies=2,
            payout=dict(stars=1),
            roots=[dict(inputs=[[0] * 116, [1] * 116], visits=[1, 31], inclusion=1)],
            frames=[
                dict(
                    reply=1,
                    stock=0,
                    played=0,
                    inputs=[0] * 135,
                    attack_inputs=[0] * 129 + [1] + [0] * 5,
                    attack_prediction=self.predictions[team[3]],
                )
            ],
        )

    async def collect(self, *, step=1, long_memory=True):
        return await sampling.collect(
            self.store,
            SimpleNamespace(run=self.run_game),
            self.decks,
            step,
            self.snapshot,
            self.team,
            [self.team, self.team],
            [self.peer[:2]],
            long_memory=long_memory,
        )

    def test_league_counts_distinct_weights_and_checks_ancestry(self):
        third = self.model("alternative", [0.25] * 4)
        prev = self.store.record("students/0", dict(version=0, team=self.team))
        fresh = self.model("recent", [0.25] * 4)
        snap = dict(self.snapshot, version=1, parent=fingerprint(prev), team=fresh)
        controls = [third, self.peer]
        draw = sampling.defence_schedule(self.store, snap, self.peer, controls, 30)
        self.assertEqual(draw, sampling.defence_schedule(self.store, snap, self.peer, controls, 30))
        self.assertEqual(draw.count(("latest", fresh[2:])), 12)
        self.assertEqual(draw.count(("approved", self.peer[2:])), 9)
        self.assertEqual(draw.count(("history", self.team[2:])), 6)
        self.assertEqual(draw.count(("control", third[2:])), 3)
        snap["parent"] = "wrong"
        with self.assertRaisesRegex(ValueError, "Broken league history"):
            sampling.defence_schedule(self.store, snap, self.peer, controls, 30)

    async def test_league_respects_recovery_attackers_and_rejects_changed_resume(self):
        third = self.model("alternative", [0.25] * 4)
        args = (
            self.store,
            SimpleNamespace(run=self.run_game),
            self.decks,
            1,
            self.snapshot,
            self.peer,
            [self.peer, third],
            [self.peer[:2]],
        )
        records = await sampling.collect(*args, long_memory=True, training_league=True)
        self.assertEqual({r["defence_source"] for r in records}, {"latest", "approved", "control"})
        self.assertTrue(any(r["joint"] for r in records))
        for r in records:
            row = self.store.json(r["row"])
            defence = {"latest": self.team, "approved": self.peer, "control": third}[
                r["defence_source"]
            ]
            self.assertEqual(row["attack_value"], defence[3])
            self.assertEqual(row["attack"]["model"], fingerprint([LEAGUE, *defence[2:]]))
            if r["origin"] == "lost":
                self.assertEqual(
                    row["defence"]["attack"], fingerprint([str(int(r["family"][3:])), "old-leaf"])
                )
        self.calls.clear()
        self.assertEqual(
            await sampling.collect(*args, long_memory=True, training_league=True), records
        )
        self.assertFalse(self.calls)
        with self.assertRaisesRegex(ValueError, "Changed training league"):
            await sampling.collect(*args, long_memory=True)
        with self.assertRaisesRegex(ValueError, "Changed training league"):
            await sampling.collect(*args[:-1], [third[:2]], long_memory=True, training_league=True)

    async def test_fixed_attacker_current_student_and_tested_defence_are_separate(self):
        records = await self.collect()
        self.assertEqual(len(records), 18)
        repeated = {r["family"]: r["origin"] for r in records if r["refresh"]}
        self.assertEqual([k for k, v in repeated.items() if v == "lost"], ["old04", "old05"])
        self.assertEqual(repeated["old07"], "review")
        self.assertEqual(repeated["old08"], "scheduled")
        self.assertEqual(repeated["old12"], "prior_win")
        self.assertEqual(repeated["old19"], "hard")
        self.assertEqual(repeated["old00"], "oldest")
        self.assertTrue(all(t["seed"] == 191267 for t, _ in self.calls))
        tasks = {t["mode"]: w for t, w in self.calls if t["card"] == self.history[4]}
        self.assertEqual(tasks["defence"], ["4", "old-leaf"] + self.team[2:])
        self.assertEqual(tasks["attack"], self.team[:2] + self.peer[2:])
        shard = self.store.json(next(r["row"] for r in records if r["family"] == "old04"))
        self.assertEqual(shard["defence_value"], self.team[3])
        self.assertEqual(shard["attack_value"], self.peer[3])
        # The same predictor parity check performed by the GPU learner before fitting.
        learner.validate_games(
            [(shard["attack"], json.loads(self.store.get(self.peer[3])))], "attack"
        )
        with self.assertRaisesRegex(ValueError, "did not produce"):
            learner.validate_games(
                [(shard["attack"], json.loads(self.store.get(self.team[3])))], "attack"
            )

    async def test_no_old_targets_or_wrong_actor_after_restart(self):
        self.snapshot["version"] = 7
        with self.assertRaisesRegex(ValueError, "Stale actor"):
            await self.collect(step=10)
        self.store.record("samples/7", dict(records=[dict(stale=True)]))
        records = await self.collect(step=8)
        args = (self.store, records, 8, self.decks.train)
        batches = sampling.slices(*args, long_memory=True)
        starts = [{row["attack"]["family"] for row in b} for b in batches]
        self.assertEqual(starts[0], {r["family"] for r in records})
        self.assertEqual(len(set(map(frozenset, starts))), 4)
        replay = {r["family"] for r in records if r["refresh"]}
        for batch, names in zip(batches, starts, strict=True):
            self.assertEqual(len(names), len(batch))
            self.assertGreaterEqual(len(names & replay) / len(names), len(replay) / len(records))
        self.assertTrue(all(sum(f in b for b in starts) >= 3 for f in starts[0]))
        self.calls.clear()
        self.store = Store(self.store.path)
        self.assertEqual(await self.collect(step=8), records)
        self.assertEqual(sampling.slices(self.store, *args[1:], long_memory=True), batches)
        self.assertFalse(self.calls)
        rows = sampling.memory_after(self.memory, records, 8)
        updated = {r["family"]: r for r in rows}
        self.assertTrue(updated["old04"]["watch"])
        self.assertTrue(updated["old12"]["watch"])
        self.assertEqual(updated["old04"]["last"], 8)
        # The next attempt rotates to the unrefreshed loss without forgetting the first.
        repeat = sampling.long_refresh(self.store, rows, self.snapshot, 9, 8)
        self.assertEqual(repeat[0][0]["family"], "old06")
        records[0]["actor_version"] -= 1
        with self.assertRaisesRegex(ValueError, "Stale reanalysis"):
            sampling.slices(*args, long_memory=True)

    async def test_rotation_keeps_sparse_targets_for_both_sides(self):
        records = await self.collect()
        for i, record in enumerate(records):
            shard = self.store.json(record["row"])
            if i != 0:
                shard["attack"]["roots"] = []
            if i != 1:
                shard["attack"].update(payout=None, stars=None, stop="turn_limit")
            if i == 10:
                shard["defence"]["frames"][0]["search_target"] = dict(visits=[1, 2])
            else:
                shard["defence"]["frames"][0]["search_target"] = None
            if i != 11:
                shard["defence"].update(payout=None, stars=None, stop="turn_limit")
            record["row"] = self.store.put_json(shard)
        batches = sampling.slices(self.store, records, 1, self.decks.train, long_memory=True)
        for batch in batches:
            names = {r["attack"]["family"] for r in batch}
            self.assertTrue({records[i]["family"] for i in (0, 1, 10, 11)} <= names)

    async def test_first_batch_is_complete_even_before_any_refresh(self):
        self.snapshot = dict(version=0, memory=self.store.put_json([]), team=self.team)
        records = await self.collect()
        for n in (1, 2, 6):
            batches = sampling.slices(
                self.store, records[:n], 1, self.decks.train, long_memory=True
            )
            self.assertEqual([len(b) for b in batches], [n] * 4 if n < 3 else [6, 4, 4, 4])
            self.assertEqual(
                [r["attack"]["family"] for r in batches[0]], [r["family"] for r in records[:n]]
            )

    async def test_never_mix_legacy_and_current_collection(self):
        self.snapshot = dict(version=0, memory=self.store.put_json([]), team=self.team)
        records = await self.collect(long_memory=False)
        self.assertEqual(len(records), 10)
        self.assertNotIn("long_memory", self.store.find("samples/1"))
        self.assertNotIn("origin", records[0])
        self.assertEqual(await self.collect(long_memory=False), records)
        with self.assertRaisesRegex(ValueError, "Changed sampling mode"):
            await self.collect()

    async def test_reject_replaced_card_before_launch(self):
        changed = dict(self.history[4], position=999)
        self.snapshot["safety"]["retry"] = [
            self.store.put_json(dict(card=changed, actor=self.team[:2]))
        ]
        with self.assertRaisesRegex(ValueError, "Unbound reanalysis"):
            await self.collect()
        self.assertFalse(self.calls)

    async def test_no_deferred_loss_in_generic_replay_even_when_difficult(self):
        self.memory[6]["difficulty"] = 1.25
        self.memory[9]["difficulty"] = 1.5
        self.snapshot["safety"]["deferred"] = [self.entry(9)]
        self.snapshot["memory"] = self.store.put_json(self.memory)
        rows = await self.collect()
        self.assertNotIn("old06", {r["family"] for r in rows})
        self.assertNotIn("old09", {r["family"] for r in rows})
        self.assertEqual(len([r for r in rows if r["origin"] == "lost"]), 2)

    def test_saturated_reviews_still_rotate_wins_within_six_slots(self):
        from collections import Counter

        self.snapshot["win_review"] = [self.entry(i) for i in [4, 7, 9, 10, 11]]
        self.snapshot["safety"]["deferred"] = [self.entry(3)]
        counts = Counter()
        for version in range(1, 5):
            rows = sampling.long_refresh(self.store, self.memory, self.snapshot, version, 6)
            self.assertEqual(len({r["family"] for r, _, _ in rows}), 6)
            self.assertEqual(
                [r["family"] for r, _, _ in rows[:4]], ["old04", "old05", "old07", "old08"]
            )
            self.assertEqual(rows[3][1:], (["8", "old-leaf"], "scheduled"))
            self.assertFalse(
                {"old03", "old06", "old09", "old10", "old11"} & {r["family"] for r, _, _ in rows}
            )
            counts.update(why for _, _, why in rows)
            self.assertEqual(
                rows,
                sampling.long_refresh(
                    Store(self.store.path), self.memory, self.snapshot, version, 6
                ),
            )
        self.assertEqual(counts, dict(lost=8, review=4, scheduled=4, prior_win=2, hard=3, oldest=3))
        # One free slot after urgent losses rotates, empty queues release their place.
        self.assertEqual(
            [
                sampling.long_refresh(self.store, self.memory, self.snapshot, i, 3)[-1][2]
                for i in (1, 2)
            ],
            ["review", "scheduled"],
        )
        self.snapshot["scheduled_wins"] = [dict(age=38, entry=self.entry(4))]
        rows = sampling.long_refresh(self.store, self.memory, self.snapshot, 2, 6)
        self.assertEqual([why for _, _, why in rows[:4]], ["lost", "lost", "review", "review"])
        self.assertEqual(rows[0][1], ["4", "old-leaf"])
        for budget in range(9):
            chosen = sampling.long_refresh(self.store, self.memory, self.snapshot, 3, budget)
            self.assertEqual(len({r["family"] for r, _, _ in chosen}), budget)

    def test_recent_hold_keeps_its_attacker_and_cannot_replay_an_unresolved_game(self):
        panel = [self.store.json(self.entry(i)) for i in [0, 1, 2, 3, 4, 8]]
        guard = dict(incumbent=self.peer[2:], core=self.team[2:], panel=self.store.put_json(panel))
        guard["baseline"] = dict(
            identity=fingerprint([panel, guard["incumbent"], guard["core"]]),
            after={"old00": None, "old01": 1, "old02": 0, "old03": 0, "old04": 0, "old08": 0},
        )
        self.memory[2]["last"] = 2
        self.snapshot.update(
            version=2, offset=41, guard_replay=True, guard_check=self.store.put_json(guard)
        )
        self.snapshot["win_review"].append(self.entry(9))

        def pick(source, i):
            rows = sampling.long_refresh(self.store, self.memory, source, i, 6)
            [item] = [(r["family"], actor) for r, actor, role in rows if role == "prior_win"]
            return item

        self.assertEqual(pick(self.snapshot, 3), ("old03", ["3", "old-leaf"]))
        self.store.record("students/2", self.snapshot)
        next_step = dict(
            version=3,
            guard_replay=True,
            parent=fingerprint(self.snapshot),
            offset=40,
            safety=self.snapshot["safety"],
            scheduled_wins=self.snapshot["scheduled_wins"],
            win_review=self.snapshot["win_review"],
        )
        self.assertEqual(pick(next_step, 4), ("old03", ["3", "old-leaf"]))
        with self.assertRaisesRegex(ValueError, "Unbound previous guard"):
            pick(dict(next_step, parent="other"), 4)
        guard["core"] = self.peer[2:]
        with self.assertRaisesRegex(ValueError, "Unbound guard holds"):
            pick(dict(self.snapshot, guard_check=self.store.put_json(guard)), 3)

    def odd_boundary(self, *, change_actor=False):
        source = self.store
        hq = dict(id=1000, kind="building", own=False, x=1, y=2, w=2, h=2)
        actor = [source.put(b"held opponent"), source.put(b"held value")]
        memory, panel, exclusions = [], [], {}
        for i, family in enumerate(("held", "lost", "open")):
            units = [hq, dict(hq, id=1200, x=4 + i)]
            pos = dict(units=units, pvp=dict(messages=[]), result=None, unit_balance_v4=True)
            card = dict(
                family=family,
                split="train",
                bot=True,
                placement="empirical",
                position=pos,
                mission=dict(opponent=dict(name="")),
            )
            exclusions[family] = [geometry(pos), "train"]
            memory.append(
                dict(family=family, card=source.put_json(card), last=-12, difficulty=1, visits=1)
            )
            panel.append(dict(card=card, actor=actor))
        core = self.team[2:]
        baseline = dict(
            identity=fingerprint([panel, core, core]), after=dict(held=0, lost=2, open=None)
        )
        if change_actor:
            panel[0]["actor"] = [source.put(b"replacement"), actor[1]]
        guard = dict(core=core, incumbent=core, baseline=baseline, panel=source.put_json(panel))
        parent = source.record("students/0", dict(version=0))
        for version in (1, 2):
            step = dict(
                version=version,
                team=self.team,
                parent=fingerprint(parent),
                feedback=fingerprint(None),
                guard_replay=True,
            )
            if version == 2:
                step["guard_check"] = source.put_json(guard)
            parent = source.record(f"students/{version}", step)
        last = dict(
            version=3,
            parent=fingerprint(parent),
            memory=source.put_json(memory),
            offset=40,
            team=self.peer,
            feedback=fingerprint(None),
            guard_replay=True,
        )
        self.decks.identities = {}
        return last, exclusions, actor

    async def test_odd_boundary_and_second_short_series_keep_just_the_held_pair(self):
        last, exclusions, actor = self.odd_boundary()
        source = self.store
        for i in (1, 2):
            target = Store(self.store.path / f"series{i}")
            seed = continuity.inherit(target, self.decks, source, exclusions, last)
            self.assertNotIn("guard_check", seed)
            self.assertNotIn("next_pairs", seed)
            memory = target.json(seed["memory"])
            self.assertEqual(
                target.json(seed["recent_holds"]),
                dict(held=dict(actor=actor, card=memory[0]["card"])),
            )
            for key in actor:
                self.assertEqual(target.get(key), source.get(key))
            team = [target.put(bytes([n])) for n in range(5)]
            flow = Flow(
                target,
                None,
                self.decks,
                team,
                [],
                [],
                [],
                None,
                seed=dict(seed, team=team, offset=last["offset"] + last["version"]),
                guard_replay=True,
                guard_defence=True,
                long_memory=True,
            )
            zero = flow.zero
            last = dict(
                version=1,
                parent=fingerprint(zero),
                guard_replay=True,
                offset=zero["offset"],
                memory=zero["memory"],
                feedback=fingerprint(None),
            )
            self.assertEqual(
                await guard_replay.after_update(target, None, zero, last, self.decks.train), []
            )
            for snapshot in (zero, last):
                choices = sampling.long_refresh(
                    target, memory, snapshot, snapshot["version"] + 1, 8
                )
                self.assertEqual(
                    [(r["family"], a) for r, a, why in choices if why == "prior_win"],
                    [("held", actor)],
                )
            source = target

    def test_odd_boundary_rejects_broken_parent_or_damaged_attacker(self):
        last, exclusions, actor = self.odd_boundary()
        target = Store(self.store.path / "next")
        with self.assertRaisesRegex(ValueError, "Broken replay ancestry"):
            continuity.inherit(
                target, self.decks, self.store, exclusions, dict(last, parent="wrong")
            )
        self.store.object_path(actor[0]).write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "Changed checkpoint object"):
            continuity.inherit(target, self.decks, self.store, exclusions, last)

    def test_odd_boundary_rejects_guard_with_a_different_attacker(self):
        last, exclusions, _ = self.odd_boundary(change_actor=True)
        with self.assertRaisesRegex(ValueError, "Unbound guard holds"):
            continuity.inherit(
                Store(self.store.path / "next"), self.decks, self.store, exclusions, last
            )

    async def test_old_watch_survives_series_boundary_without_importing_old_labels(self):
        hq = dict(id=1000, kind="building", own=False, x=1, y=2, w=2, h=2)
        pos = dict(units=[hq], pvp=dict(messages=[]), result=None, unit_balance_v4=True)
        card = dict(
            family="old",
            split="train",
            bot=True,
            placement="empirical",
            position=pos,
            mission=dict(opponent=dict(name="")),
        )
        previous = Store(self.store.path / "previous")
        key = previous.put_json(card)
        memory = [dict(card=key, family="old", last=-40, difficulty=0.1, visits=3, watch=True)]
        past = dict(memory=previous.put_json(memory), version=0)
        self.decks.identities = {}
        self.snapshot = dict(
            team=self.team,
            version=0,
            offset=80,
            **continuity.inherit(
                self.store, self.decks, previous, {"old": [geometry(pos), "train"]}, past
            ),
        )
        records = await self.collect()
        (replay,) = [r for r in records if r["refresh"]]
        self.assertEqual((replay["origin"], replay["card"]), ("prior_win", key))
        self.assertEqual(self.store.json(replay["row"])["defence"]["stars"], 1)

    async def test_legacy_replay_and_new_long_memory_select_different_actors(self):
        self.assertEqual(sampling.lookahead(), 3)
        self.assertEqual(sampling.lookahead(True), 1)
        with self.assertRaisesRegex(ValueError, "sampling mode"):
            sampling.lookahead(1)
        self.snapshot["version"] = 1
        self.snapshot.pop("safety")
        records = await self.collect(step=2)
        self.assertTrue(any(t["mode"] == "joint" for t, _ in self.calls))
        self.assertTrue(all(r["actor_version"] == 1 for r in records))
