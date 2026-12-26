"""Transfer a sealed or interrupted student independently of tournament promotion."""

import fcntl
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow import defence_guard, vehicle_transfer
from tools.ai.raid_flow.__main__ import prepare_seed, resume_series, training_options
from tools.ai.raid_flow.decks import MANEUVER_AFTER_SHOT, VEHICLES, current_start, geometry
from tools.ai.raid_flow.store import Store, digest, encode, fingerprint
from tools.ai.test_raid_vehicle import card_for


class ContinuationTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        previous = Store(self.root / "previous")
        self.current = Store(self.root / "current")
        self.decks = SimpleNamespace(identities={}, train=set(), archive={})
        self.student = [previous.put(bytes([i])) for i in range(5)]
        self.champion = [previous.put(bytes([i])) for i in range(5, 10)]
        self.adam = previous.put(b"optimizer-with-ema")
        hq = dict(own=False, id=1000, x=1, y=2, w=3, h=4, kind="building")
        pos = dict(pvp=dict(messages=[]), result=None, unit_balance_v4=True, units=[hq])
        card = dict(
            family="old",
            split="train",
            bot=True,
            placement="empirical",
            mission=dict(opponent=dict(name="")),
            position=pos,
        )
        self.memory = dict(
            family="old", card=previous.put_json(card), last=1, visits=3, difficulty=1.5
        )
        previous.record("exclusions", {"old": [geometry(pos), "train"]})
        self.challenge = previous.put_json(dict(card=card, actor=self.student[:2]))
        self.control = [previous.put(b"ctrl-p"), previous.put(b"ctrl-v")]
        phase = previous.record(
            "plans/1",
            dict(direct=previous.put_json([]), challenges=[self.challenge], recent=[], pending=[]),
        )
        zero = previous.record("students/0", dict(version=0))
        first = previous.record(
            "students/1", dict(version=1, parent=fingerprint(zero), feedback=fingerprint(None))
        )
        last = previous.record(
            "students/2",
            dict(
                team=self.student,
                adam=self.adam,
                version=2,
                offset=153,
                memory=previous.put_json([self.memory]),
                win_review=[self.challenge],
                scheduled_wins=[dict(age=151, entry=self.challenge)],
                next_pairs=dict(
                    defence=self.student[2:], pairs=previous.put_json([dict(family="old")])
                ),
                updates=dict(defence=dict(control=dict(steps=155 * 16, weights=self.control))),
                parent=fingerprint(first),
                feedback=fingerprint(phase),
            ),
        )
        self.config = self.seal(previous, last)

    def seal(self, store, row):
        closed = store.record("closed", dict(version=row["version"], checkpoint=fingerprint(row)))
        frozen = store.record(
            "frozen", dict(closed, exclusions=fingerprint(store.find("exclusions")))
        )
        store.record("confirmed/weights", self.champion)
        report = store.record("final", dict(frozen=fingerprint(frozen), confirmed=self.champion))
        return dict(continue_from=dict(path=store.path.name, final=fingerprint(report)))

    def test_execution_audit_retains_its_label_original_opponent_and_due_age(self):
        from tools.ai.raid_flow import continuity, guard_replay

        old = Store(self.root / "previous")
        entry = dict(old.json(self.challenge), actor=[old.put(b"p-archive"), old.put(b"v-archive")])
        item = dict(
            born=149,
            pair=guard_replay.identity(entry),
            entry=old.put_json(entry),
            label=old.put_json(
                dict(
                    family="old",
                    split="train",
                    verified=True,
                    reply=1,
                    prefer_forced=True,
                    better_stars=0,
                    review=dict(ordinary=1, alternative=2),
                )
            ),
            queued=True,
            included=True,
        )
        last = dict(old.find("students/2"), execution_queue=[item])
        result = continuity.inherit(self.current, self.decks, old, old.find("exclusions"), last)
        self.assertEqual(result["execution_queue"], [item])
        for key in [item["entry"], item["label"], *entry["actor"]]:
            self.assertEqual(old.get(key), self.current.get(key))
        seed = dict(result, offset=155, version=0)
        self.assertEqual(
            len(list(guard_replay.pending_audits(self.current, seed, self.decks.train))), 1
        )
        with self.assertRaisesRegex(ValueError, "Unbound delayed"):
            list(guard_replay.pending_audits(self.current, dict(seed, version=2), self.decks.train))

    def test_default_preserves_student_across_two_rejected_series(self):
        seed = resume_series(self.config, self.root, self.current, self.decks)
        self.assertEqual(seed["team"], self.student)
        self.assertEqual(seed["confirmed"], self.champion)
        self.assertEqual(seed["offset"], 155)
        self.assertEqual(self.current.get(seed["adam"]), b"optimizer-with-ema")
        self.assertEqual(self.current.json(seed["memory"]), [dict(self.memory, last=-1)])
        self.assertEqual(self.decks.train, {"old"})
        self.assertEqual(seed["rehearsal"][0]["challenges"], [self.challenge])
        self.assertEqual(self.current.json(self.challenge)["actor"], self.student[:2])
        self.assertEqual(seed["win_review"], [self.challenge])
        self.assertEqual(seed["scheduled_wins"], [dict(age=151, entry=self.challenge)])
        self.assertEqual(self.current.json(seed["next_pairs"]["pairs"]), [dict(family="old")])
        self.assertEqual(seed["control"]["weights"], self.control)
        self.assertEqual(self.current.get(self.control[1]), b"ctrl-v")
        self.assertEqual(resume_series(self.config, self.root, self.current, self.decks), seed)

        seed.pop("confirmed")
        zero = self.current.record("students/0", dict(seed, version=0))
        team = self.student[:4] + [self.current.put(b"next planner")]
        row = self.current.record(
            "students/1",
            dict(
                version=1,
                offset=seed["offset"],
                team=team,
                adam=self.current.put(b"next optimizer"),
                memory=seed["memory"],
                win_review=seed["win_review"],
                scheduled_wins=seed["scheduled_wins"],
                parent=fingerprint(zero),
                feedback=fingerprint(None),
            ),
        )
        future = Store(self.root / "future")
        successor = resume_series(self.seal(self.current, row), self.root, future, self.decks)
        self.assertEqual(successor["offset"], 156)
        self.assertEqual(successor["team"], team)
        self.assertEqual(successor["confirmed"], self.champion)
        self.assertEqual(future.get(successor["adam"]), b"next optimizer")
        self.assertEqual(future.json(successor["memory"]), [dict(self.memory, last=-2)])
        self.assertEqual(successor["rehearsal"], seed["rehearsal"])
        self.assertEqual(successor["win_review"], seed["win_review"])
        self.assertEqual(successor["scheduled_wins"], seed["scheduled_wins"])

    def test_protected_win_and_playing_defence_survive_another_series(self):
        self.check_guard_transfer(False)

    def test_partial_loss_and_its_attacker_survive_another_series(self):
        self.check_guard_transfer(True)

    def check_guard_transfer(self, partial):
        seed = resume_series(self.config, self.root, self.current, self.decks)
        seed.pop("confirmed")
        zero = self.current.record("students/0", dict(seed, version=0))
        actor = [self.current.put(b"rare policy"), self.current.put(b"rare value")]
        win = self.current.put_json(dict(card=self.current.json(self.memory["card"]), actor=actor))
        safety = dict(
            defence=[self.current.put(blob) for blob in (b"shield", b"value", b"plan")],
            residual=self.current.put(b"residual"),
            wins=[win],
            retry=[win],
        )
        if partial:
            win = self.current.put_json(dict(self.current.json(win), limit=2))
            safety.update(wins=[], retry=[], limits=[win])
        row = self.current.record(
            "students/1",
            dict(
                version=1,
                offset=seed["offset"],
                team=seed["team"],
                adam=seed["adam"],
                memory=seed["memory"],
                safety=safety,
                parent=fingerprint(zero),
                feedback=fingerprint(None),
            ),
        )
        future = Store(self.root / "future")
        successor = resume_series(self.seal(self.current, row), self.root, future, self.decks)
        self.assertEqual(successor["safety"], safety)
        self.assertEqual(successor["team"], self.student)
        self.assertEqual(successor["confirmed"], self.champion)
        for key in [win, *actor, *safety["defence"], safety["residual"]]:
            self.assertEqual(future.get(key), self.current.get(key))

    def test_legacy_uses_confirmed_planner_and_optional_rehearsal(self):
        legacy = dict(self.config, continuation_mode="legacy")
        seed = resume_series(legacy, self.root, self.current, self.decks)
        self.assertEqual(seed["team"], self.student[:4] + [self.champion[4]])
        self.assertEqual(seed["adam"], self.adam)
        self.assertNotIn("memory", seed)
        self.assertFalse(self.decks.train)
        replay = resume_series(
            dict(legacy, inherit_train=True), self.root, self.current, self.decks
        )
        self.assertEqual(replay["team"], seed["team"])
        self.assertIn("memory", replay)
        self.assertNotIn("next_pairs", replay)

    def test_invalid_prior_and_disabled_memory_cannot_silently_restart(self):
        for config in (
            dict(continuation_mode="student"),
            dict(inherit_train=True),
            dict(continue_from={}),
            dict(continue_from=dict(path="previous", final="changed")),
            dict(self.config, continuation_mode="typo"),
            dict(self.config, inherit_train=1),
            dict(self.config, inherit_train=False),
        ):
            with self.subTest(config=config), self.assertRaises(ValueError):
                resume_series(config, self.root, self.current, self.decks)
        self.assertIsNone(self.current.find("exclusions"))
        self.assertIsNone(resume_series({}, self.root, self.current, self.decks))
        self.assertEqual(self.current.find("exclusions"), {})


class InterruptedMigrationTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.current = Store(self.root / "current")
        self.source = src = Store(self.root / "unfinished")
        self.decks = SimpleNamespace(
            identities={"fresh": [fingerprint("fresh"), "train"]},
            train={"fresh"},
            archive={},
            balance=MANEUVER_AFTER_SHOT,
        )
        self.student, self.champion, self.player = [
            [src.put(bytes([base + i])) for i in range(5)] for base in (0, 5, 10)
        ]
        (src.path / "lock").touch()
        protocol = src.record("protocol", dict(initial=self.champion))
        card = current_start(card_for(0), balance=VEHICLES)
        self.registry = src.record(
            "exclusions",
            {
                card["family"]: [geometry(card["position"]), "train"],
                "t": [fingerprint("t"), "tune"],
                "v": [fingerprint("v"), "valid"],
            },
        )
        memory = dict(
            family=card["family"], card=src.put_json(card), last=0, visits=2, difficulty=1
        )
        safety = defence_guard.state(self.player[2:])
        safety["wins"].append(src.put_json(dict(card=card, actor=self.player[:2])))
        zero = src.record("students/0", dict(version=0, offset=451))
        self.last = src.record(
            "students/1",
            dict(
                team=self.student,
                adam=src.put(b"optimizer"),
                version=1,
                offset=451,
                memory=src.put_json([memory]),
                safety=safety,
                updates=dict(defence={}),
                parent=fingerprint(zero),
                guard_check="expired",
                next_pairs="expired",
            ),
        )
        self.spec = dict(
            path=src.path.name,
            version=1,
            checkpoint=fingerprint(self.last),
            exclusions=fingerprint(self.registry),
            protocol=fingerprint(protocol),
        )
        entries = vehicle_transfer.prepare(
            Store(self.root / "replay"), src, self.last, balance=self.decks.balance
        )
        games = [dict(stop="terminal", stars=0, digest=fingerprint("commands"))]
        worker = fingerprint("worker")
        proof = encode(vehicle_transfer.evidence(worker, self.last, entries, games))
        (self.root / "vehicle-recheck.json").write_bytes(proof)
        self.config = dict(
            bootstrap_student=self.spec, vehicle_recheck=digest(proof), worker=worker
        )
        self.adam = dict(
            weights=self.student[:4],
            attack=dict(steps=7232, value_steps=7232),
            defence=dict(steps=7232, value_steps=7232),
        )
        torch = SimpleNamespace(load=lambda *args, **kwargs: self.adam)
        self.enterContext(patch.dict(sys.modules, {"torch": torch}))

    def resume(self, **overrides):
        return resume_series(self.config | overrides, self.root, self.current, self.decks)

    def test_interrupted_student_can_restart_without_promoting_either_defence(self):
        seed = self.resume()
        self.assertEqual(self.resume(), seed)
        self.assertEqual(seed["team"], self.student)
        self.assertEqual(seed["confirmed"], self.champion)
        self.assertEqual(seed["safety"]["defence"], self.player[2:])
        self.assertEqual(seed["origin"], self.spec["checkpoint"])
        self.assertEqual(seed["offset"], 452)
        self.assertEqual(seed["adam"], self.last["adam"])
        self.assertNotIn("guard_check", seed)
        self.assertNotIn("next_pairs", seed)
        self.assertEqual(self.current.find("exclusions"), self.registry | self.decks.identities)
        self.assertEqual(self.decks.train, {"0", "fresh"})
        [memory] = self.current.json(seed["memory"])
        self.assertEqual(memory["last"], -1)
        self.assertTrue(self.current.json(memory["card"])["position"]["maneuver_after_shot"])
        for key in self.champion + self.student + self.player + [self.last["adam"]]:
            self.assertEqual(self.source.get(key), self.current.get(key))
        for store in [self.source, self.current]:
            self.assertIsNone(store.find("final"))
            self.assertIsNone(store.find("confirmed/weights"))

    def test_all_pins_required_and_guard_checks_cannot_be_disabled(self):
        for obj in [self.spec, self.config]:
            for name in list(obj):
                if name == "bootstrap_student":
                    continue
                with self.subTest(name=name):
                    with patch.dict(obj, {name: "changed"}), self.assertRaises(ValueError):
                        self.resume()
                    with patch.dict(obj), self.assertRaises(ValueError):
                        del obj[name]
                        self.resume()
        for extra in (
            dict(continue_from=self.spec),
            dict(inherit_train=False),
            dict(continuation_mode="legacy"),
            dict(guard_defence=False),
            dict(long_memory=False),
            dict(compare_defence="a"),
        ):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                self.resume(**extra)
        self.decks.balance = VEHICLES
        with self.assertRaises(ValueError):
            self.resume()
        self.assertIsNone(self.current.find("exclusions"))

    def test_rejects_live_sealed_or_rolled_back_source(self):
        with (self.source.path / "lock").open("rb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                self.resume()
        for name in ["closed.json", "frozen.json", "final.json", "confirmed", "control"]:
            marker = self.source.path / name
            marker.touch()
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.resume()
            marker.unlink()
        self.source.record("students/3", dict(version=3))
        with self.assertRaisesRegex(ValueError, "student history"):
            self.resume()
        self.assertIsNone(self.current.find("exclusions"))

    def test_rejects_reused_layout_wrong_adam_and_champion_substitution(self):
        for k in ("t", "v"):
            for family, layout in [(k, "unseen"), ("fresh", self.registry[k][0])]:
                self.decks.identities = {family: [layout, "train"]}
                with self.assertRaisesRegex(ValueError, "reused"):
                    self.resume()
        self.decks.identities = {}
        self.adam["attack"]["steps"] -= 1
        with self.assertRaisesRegex(ValueError, "optimizer"):
            self.resume()
        with self.assertRaisesRegex(ValueError, "champion"):
            prepare_seed(self.config, self.root, self.current, self.decks, self.student, [], [])
        self.assertIsNone(self.current.find("exclusions"))

    def test_rejects_rewritten_parent_even_with_valid_record_checksum(self):
        zero = self.source.path / "students/0.json"
        zero.unlink()
        self.source.record("students/0", dict(version=0, offset=450))
        with self.assertRaisesRegex(ValueError, "Broken student chain"):
            self.resume()
        self.assertIsNone(self.current.find("exclusions"))


class MixedResearchBootstrapTests(unittest.TestCase):
    """Same rules, a pinned research tip and an extended list of ineligible maps."""

    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.current = Store(self.root / "current")
        self.source = src = Store(self.root / "research")
        self.decks = SimpleNamespace(
            identities={"fresh": [fingerprint("fresh"), "train"]},
            train={"fresh"},
            balance=MANEUVER_AFTER_SHOT,
        )
        team, champion, playing = [
            [src.put(bytes([base + i])) for i in range(5)] for base in (0, 5, 10)
        ]
        self.champion = champion
        self.controls = [team, playing]
        self.actors = [team[:2], playing[:2]]
        protocol = src.record(
            "protocol",
            dict(
                initial=champion,
                controls=self.controls,
                actors=self.actors,
                options=training_options({}),
                audit_defence=False,
            ),
        )
        card = current_start(card_for(0), balance=MANEUVER_AFTER_SHOT)
        self.original = src.record(
            "exclusions",
            {
                card["family"]: [geometry(card["position"]), "train"],
                "t": [fingerprint("t"), "tune"],
                "v": [fingerprint("v"), "valid"],
            },
        )
        entry = src.put_json(dict(card=card, actor=playing[:2]))
        memory = dict(
            family=card["family"], card=src.put_json(card), last=1, visits=3, difficulty=1
        )
        safety = dict(defence_guard.state(playing[2:]), wins=[entry], retry=[entry])
        zero = src.record("students/0", dict(version=0, offset=467))
        self.last = src.record(
            "students/1",
            dict(
                team=team,
                adam=src.put(b"optimizer"),
                version=1,
                offset=467,
                memory=src.put_json([memory]),
                safety=safety,
                updates=dict(defence={}),
                parent=fingerprint(zero),
                feedback=fingerprint(None),
                scheduled_wins=[dict(age=462, entry=entry)],
                win_review=[entry],
            ),
        )
        self.spec = dict(
            path=src.path.name,
            version=1,
            checkpoint=fingerprint(self.last),
            exclusions=fingerprint(self.original),
            protocol=fingerprint(protocol),
        )
        self.registry = self.original | {"extra": [fingerprint("extra"), "train"]}
        self.bind_registry(self.registry)
        self.adam = dict(
            weights=team[:4],
            attack=dict(steps=7488, value_steps=7488),
            defence=dict(steps=7488, value_steps=7488),
        )
        torch = SimpleNamespace(load=lambda *args, **kwargs: self.adam)
        self.enterContext(patch.dict(sys.modules, {"torch": torch}))

    def bind_registry(self, registry):
        (self.root / "research-exclusions.json").write_bytes(encode(registry))
        self.spec["research_exclusions"] = fingerprint(registry)

    def resume(self, **options):
        return resume_series(
            dict(bootstrap_student=self.spec, **options),
            self.root,
            self.current,
            self.decks,
            initial=self.champion,
            controls=self.controls,
            opponents=self.actors,
        )

    def test_restart_copies_both_roles_without_admitting_skip_list_to_training(self):
        seed = self.resume()
        self.assertEqual(self.resume(), seed)
        self.assertEqual(seed["offset"], 468)
        self.assertEqual(seed["confirmed"], self.champion)
        self.assertEqual(seed["origin"], self.spec["checkpoint"])
        for key in ("team", "adam", "safety", "scheduled_wins", "win_review"):
            self.assertEqual(seed[key], self.last[key])
        self.assertEqual(self.current.find("exclusions"), self.registry | self.decks.identities)
        self.assertEqual(self.source.find("exclusions"), self.original)
        self.assertEqual(self.decks.train, {"0", "fresh"})
        [memory] = self.current.json(seed["memory"])
        self.assertEqual(memory["last"], 0)
        defence_guard.validate(self.current, seed["safety"], [memory])
        for key in self.champion + seed["team"] + [seed["adam"]]:
            self.assertEqual(self.current.get(key), self.source.get(key))
        self.assertIsNone(self.current.find("confirmed/weights"))
        self.assertIsNone(self.source.find("final"))

    def test_implicit_mode_wrong_rules_and_wrong_pins_are_rejected(self):
        for key in ("protocol", "research_exclusions", "checkpoint", "exclusions"):
            with self.subTest(key=key):
                with patch.dict(self.spec, {key: "changed"}), self.assertRaises(ValueError):
                    self.resume()
                with patch.dict(self.spec), self.assertRaises(ValueError):
                    del self.spec[key]
                    self.resume()
        with patch.dict(self.spec), self.assertRaisesRegex(ValueError, "TRAIN registry"):
            del self.spec["protocol"], self.spec["research_exclusions"]
            self.resume()
        self.decks.balance = VEHICLES
        with self.assertRaises(ValueError):
            self.resume()
        self.assertIsNone(self.current.find("exclusions"))

    def test_rejects_changed_or_missing_assignments_and_extra_evaluation_maps(self):
        for invalid in (
            {k: v for k, v in self.registry.items() if k != "v"},
            self.registry | {"t": [fingerprint("t"), "train"]},
            self.registry | {"0": [fingerprint("different"), "train"]},
            self.registry | {"extra": [fingerprint("v"), "train"]},
            self.registry | {"extra": [fingerprint("extra"), "tune"]},
            self.registry | {"extra": []},
        ):
            with self.subTest(invalid=invalid):
                self.bind_registry(invalid)
                with self.assertRaisesRegex(ValueError, "research exclusions"):
                    self.resume()
        self.assertIsNone(self.current.find("exclusions"))

    def test_rejects_changed_controls_replay_options_and_locked_source(self):
        for field in ("actors", "controls"):
            with self.subTest(field=field), patch.object(self, field, []):
                with self.assertRaisesRegex(ValueError, "opponents"):
                    self.resume()
        with self.assertRaisesRegex(ValueError, "training options"):
            self.resume(recovery_budget=1)
        with (self.source.path / "lock").open("wb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                self.resume()
        self.assertIsNone(self.current.find("exclusions"))

    def test_checks_actual_source_rules_when_the_old_protocol_omits_balance(self):
        src = self.source
        [row] = src.json(self.last["memory"])
        row["card"] = src.put_json(current_start(card_for(0), balance=VEHICLES))
        self.last["memory"] = src.put_json([row])
        (src.path / "students/1.json").unlink()
        src.record("students/1", self.last)
        self.spec["checkpoint"] = fingerprint(self.last)
        with self.assertRaisesRegex(ValueError, "Unexpected combat balance"):
            self.resume()
        self.assertIsNone(self.current.find("exclusions"))

    def test_rejects_additional_map_by_family_or_geometry_in_any_partition(self):
        for split in ("train", "tune", "valid"):
            for f, g in (("extra", "fresh"), ("fresh", "extra")):
                self.decks.identities = {f: [fingerprint(g), split]}
                with self.subTest(split=split, f=f), self.assertRaisesRegex(ValueError, "reused"):
                    self.resume()
        self.assertIsNone(self.current.find("exclusions"))

    def test_rejects_swapped_champion_stale_adam_and_uncommitted_prefix(self):
        with (
            patch.object(self, "champion", self.last["team"]),
            self.assertRaisesRegex(ValueError, "champion"),
        ):
            self.resume()
        for side in ("attack", "defence"):
            with (
                patch.dict(self.adam[side], value_steps=7487),
                self.assertRaisesRegex(ValueError, "optimizer"),
            ):
                self.resume()
        self.source.record("students/3", dict(version=3))
        with self.assertRaisesRegex(ValueError, "student history"):
            self.resume()
        self.assertIsNone(self.current.find("exclusions"))
