"""Synthetic series through the ordinary runner, continuation, freeze and promotion code."""

import asyncio
import fcntl
import gzip
import io
import json
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import AsyncMock, patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai.raid_flow import __main__ as native
from tools.ai.raid_flow import defence_guard, panels, sampling, series
from tools.ai.raid_flow.decks import geometry
from tools.ai.raid_flow.store import Store, digest, encode, fingerprint


def models(tag):
    value = dict(
        format="warzone-self-play-value-v5",
        unit_encoder=[1],
        pvp_objective_head=dict(standalone=True),
    )
    return [
        encode(dict(model, tag=tag, side=i))
        for i, model in enumerate(
            (
                dict(format="warzone-self-play-policy-v9"),
                value,
                dict(format="warzone-self-play-policy-v10"),
                value,
                dict(format="warzone-raid-plan-policy-v1"),
            )
        )
    ]


class SeriesTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(redirect_stdout(io.StringIO()))
        self.journal = Store(self.root / "chain")
        self.schedule = self.root / "schedule.json"
        self.cards = {}
        self.calls, self.trained, self.scored = [], [], []
        self.fault = self.diagnostic = None
        self.enterContext(patch.object(native, "dependencies", return_value={"source": "v1"}))
        self.enterContext(
            patch.object(native, "pack_paths", lambda root: {"arena": root / "arena"})
        )
        self.enterContext(patch.object(native.Decks, "blocks", 1))
        self.entries = [self.manifest(i) for i in (1, 2, 3)]
        self.schedule.write_bytes(encode(dict(series=self.entries)))

        def pilot(deck, split, index):
            self.assertEqual((split, index), ("train", 1))
            return [self.cards[deck.root.parent.name]]

        self.enterContext(patch.object(native.Decks, "get", pilot))
        self.enterContext(patch.object(native.Learner, "prepare", return_value=None))
        self.enterContext(patch.object(native, "actors", return_value=[("desktop", AsyncMock())]))
        self.enterContext(patch.object(native.Flow, "train", lambda flow: self.train(flow)))
        self.enterContext(patch.object(panels, "_blocks", self.blocks))
        self.enterContext(patch.object(panels, "sensitivity", return_value={}))
        # These synthetic outcomes exercise the supervisor without loading the
        # optional NumPy scorer in the project's dependency-free script checks.
        self.enterContext(
            patch.dict(
                sys.modules,
                {"tools.ai.raid_pair_selection": SimpleNamespace(confirm_fixed=self.verdict)},
            )
        )
        self.native_command = series._run
        self.enterContext(patch.object(series, "_run", self.launch))

    def manifest(self, i):
        root = self.root / f"deck{i}"
        (root / "cards").mkdir(parents=True)
        (root / "arena").write_bytes(b"fixture")
        history = gzip.compress(b"")
        (root / "history.gz").write_bytes(history)
        teams = []
        for tag in ("initial", "control1", "control2"):
            paths = [f"{tag}-{j}" for j in range(5)]
            for name, raw in zip(paths, models(tag), strict=True):
                (root / name).write_bytes(raw)
            teams.append(paths)
        hq = dict(own=False, id=1000, x=1, y=2, w=3, h=4, kind="building")
        pos = dict(
            pvp=dict(messages=[]),
            result=None,
            unit_balance_v4=True,
            units=[hq, dict(hq, id=1200, x=i + 2)],
        )
        self.cards[root.name] = dict(
            family=f"{i}-train1-0",
            split="train",
            bot=True,
            placement="empirical",
            mission=dict(opponent=dict(name="")),
            position=pos,
        )
        registry = {}
        for split, blocks, size in (("train", 1, 22), ("tune", 4, 29), ("valid", 1, 58)):
            for block in range(1, blocks + 1):
                key = f"{split}{block}"
                families = [f"{i}-{key}-{j}" for j in range(size)]
                layouts = [fingerprint(f) for f in families]
                if key == "train1":
                    layouts[0] = geometry(pos)
                raw = encode(dict(split=split, families=families, geometry=layouts))
                (root / "cards" / (key + ".json")).write_bytes(raw)
                registry[key] = digest(raw)
        keys = [[digest((root / p).read_bytes()) for p in paths] for paths in teams]
        config = dict(
            initial=teams[0],
            controls=teams[1:],
            actors=[t[:2] for t in teams[1:]],
            weights=fingerprint([keys[0], keys[1:], [t[:2] for t in keys[1:]]]),
            history=digest(history),
            balance=4,
            registry=registry,
            steps=1,
            hosts=dict(desktop=dict(slots=1)),
            lab=".",
            worker=fingerprint(dict(arena=digest(b"fixture"))),
            code=fingerprint(native.dependencies()),
            nomination="latest",
        )
        (root / "manifest.json").write_bytes(encode(config))
        return dict(manifest=f"{root.name}/manifest.json", seconds=1200, reserve=300)

    def launch(self, manifest, directory, until, reserve, closed):
        self.index = int(directory.name)
        self.calls.append((self.index, closed))
        asyncio.run(native.run(manifest, directory, until, reserve, confirm_only=closed))
        self.interrupt("final")

    def interrupt(self, phase):
        if self.fault == (self.index, phase):
            raise RuntimeError("interrupted " + phase)

    async def train(self, flow):
        store, zero = flow.store, flow.zero
        if store.find("students/1"):
            return
        self.trained.append(self.index)
        team = [store.put(raw) for raw in models("student" + str(self.index))]
        approved = [store.put(raw) for raw in models("approved" + str(self.index))]
        if self.diagnostic == self.index:
            team = approved = flow.initial
        card = self.cards[flow.decks.root.parent.name]
        memory = store.json(zero["memory"])
        memory.append(
            dict(family=card["family"], card=store.put_json(card), last=1, visits=0, difficulty=1)
        )
        student = dict(
            team=team,
            safety=defence_guard.state(approved[2:]),
            version=1,
            offset=zero["offset"],
            parent=fingerprint(zero),
            adam=store.put_json(["adam", self.index]),
            memory=store.put_json(memory),
            feedback=fingerprint(None),
            updates={},
        )
        store.record("students/1", student)
        self.interrupt("student")

    async def blocks(self, store, pool, decks, indices, split, prefix, start, trial, controls):
        self.assertEqual(split, "valid")
        self.assertEqual(store.find("frozen")["trial"], trial)
        self.interrupt("frozen")
        return []

    def verdict(self, parts, **kwargs):
        self.scored.append(self.index)
        self.assertEqual(kwargs["min_maps"], 1300)
        return dict(promote=self.index == 1), dict(promote=self.index == 3)

    def run_series(self, *, dry=False):
        until = None if dry else int(time.time()) + 5000
        return series.sequence(self.schedule, self.journal.path, until=until)

    def stage(self, i):
        return Store(self.journal.path / "runs" / str(i))

    def screened(self, *, skip):
        # Only the middle tournament rejects both challengers. Keep the full
        # native freeze, verification, export and continuation paths in use.
        for entry in self.entries:
            path = self.root / entry["manifest"]
            config = json.loads(path.read_bytes())
            config["nomination"] = "screened"
            if skip:
                config["skip_diagnostic_validation"] = True
            path.write_bytes(encode(config))

        def select(*args, **kwargs):
            return dict(index=int(self.index == 1)), dict(index=int(self.index == 3))

        async def blocks(store, pool, decks, indices, split, *args):
            if split == "tune":
                self.assertEqual(list(indices), [1, 2])
                return [([], {}), ([], {})]
            if skip:
                self.assertNotEqual(self.index, 2, "Opened VALID after both TUNE rejections")
            return await self.blocks(store, pool, decks, indices, split, *args)

        scorer = sys.modules["tools.ai.raid_pair_selection"]
        self.enterContext(patch.object(scorer, "select_cross", select, create=True))
        self.enterContext(patch.object(panels, "_blocks", blocks))

    def test_skip_only_after_both_rejections_and_continue_after_crash(self):
        self.screened(skip=True)
        self.fault = (2, "final")
        with self.assertRaisesRegex(RuntimeError, "interrupted final"):
            self.run_series()
        second = self.stage(2)
        final = second.find("final")
        self.assertEqual(final["status"], "skipped")
        self.assertEqual(final["reason"], "diagnostic_only")
        self.assertFalse(final["deployment"])
        self.assertEqual(final["confirmed"], self.stage(1).find("final")["confirmed"])
        self.assertNotEqual(final["confirmed"], second.find("nominee/weights"))
        self.assertFalse((second.path / "control").exists())
        self.assertTrue((self.root / "deck2/allocation.json").is_file())
        self.assertIsNone(self.journal.find("transitions/2"))
        self.fault = None
        result = self.run_series()
        self.assertEqual(self.run_series(), result)
        self.assertEqual(self.scored, [1, 3])
        self.assertEqual(self.trained, [1, 2, 3])
        self.assertEqual(self.calls, [(1, False), (2, False), (3, False)])
        self.assertTrue(self.journal.find("transitions/1")["promoted"]["attack"])
        self.assertFalse(any(self.journal.find("transitions/2")["promoted"].values()))
        self.assertTrue(self.journal.find("transitions/3")["promoted"]["defence"])
        third = self.stage(3)
        self.assertEqual(third.find("protocol")["initial"], final["confirmed"])
        for key in ("team", "adam", "safety"):
            self.assertEqual(third.find("students/0")[key], second.find("students/1")[key])
        self.assertEqual(third.find("exclusions")["2-valid1-0"][1], "valid")
        self.assertEqual(self.journal.find("started/3")["previous"]["final"], fingerprint(final))

    def test_diagnostic_screen_still_uses_validation_by_default(self):
        self.screened(skip=False)
        self.run_series()
        self.assertEqual(self.scored, [1, 2, 3])
        second = self.stage(2)
        self.assertNotIn("skip_diagnostic_validation", second.find("students/0"))
        self.assertNotIn("skip_diagnostic_validation", second.find("frozen"))
        self.assertNotIn("status", second.find("final"))
        self.assertTrue(second.find("final")["diagnostic_only"])

    def test_skip_requires_explicit_boolean_and_screening(self):
        path = self.root / self.entries[0]["manifest"]
        config = json.loads(path.read_bytes())
        for mode, option in (("latest", True), ("screened", 1), ("screened", "false")):
            path.write_bytes(
                encode(dict(config, nomination=mode, skip_diagnostic_validation=option))
            )
            with self.assertRaisesRegex(ValueError, "requires screened"):
                self.run_series(dry=True)
        self.assertFalse(self.calls)

    def test_skipped_validation_cannot_be_forged_or_follow_a_partial_panel(self):
        self.screened(skip=True)
        self.run_series()
        for i in (1, 2):
            store = self.stage(i)
            protocol = store.find("protocol")
            final = store.find("final")
            changed = dict(final, status="skipped", reason="diagnostic_only")
            if i == 2:
                changed["attack"] = dict(final["attack"], index=1)
            path = store.path / "final.json"
            original = path.read_bytes()
            path.write_bytes(encode(dict(value=changed, checksum=fingerprint(changed))))
            with self.assertRaisesRegex(ValueError, "Invalid skipped validation"):
                series._verified(store, protocol["initial"], protocol["controls"])
            path.write_bytes(original)
        self.stage(2).record("control/1", dict(unexpected=True))
        with self.assertRaisesRegex(ValueError, "started validation"):
            self.run_series()
        self.assertEqual(self.scored, [1, 3])

    def test_partial_promotion_then_rejection_and_two_student_transfers(self):
        result = self.run_series()
        self.assertEqual(result["completed"], 3)
        first, second, third = (self.stage(i) for i in (1, 2, 3))
        initial = first.find("protocol")["initial"]
        champ = first.find("students/1")["team"][:2] + initial[2:]
        for i, old, new in ((1, first, second), (2, second, third)):
            prev, zero = old.find("students/1"), new.find("students/0")
            self.assertEqual(new.find("protocol")["initial"], champ)
            self.assertEqual(old.find("final")["confirmed"], champ)
            self.assertEqual(zero["offset"], i)
            for key in ("team", "adam", "safety"):
                self.assertEqual(zero[key], prev[key])
            self.assertEqual(len(new.json(zero["memory"])), i)
            self.assertEqual(
                self.journal.find(f"started/{i + 1}")["previous"]["final"],
                fingerprint(old.find("final")),
            )
        approved = third.find("students/1")["safety"]["defence"]
        self.assertEqual(third.find("final")["confirmed"], champ[:2] + approved)
        self.assertEqual(self.run_series(), result)
        self.assertEqual(self.scored, [1, 2, 3])
        self.assertEqual(self.calls, [(1, False), (2, False), (3, False)])

    def test_restart_after_native_final_during_confirmation_and_after_student(self):
        for stage, phase in ((1, "final"), (2, "frozen"), (3, "student")):
            self.fault = stage, phase
            with self.assertRaisesRegex(RuntimeError, phase):
                self.run_series()
            self.assertIsNone(self.journal.find(f"transitions/{stage}"))
            self.assertFalse(self.stage(stage + 1).path.exists())
        self.fault = None
        self.run_series()
        self.assertEqual(self.calls, [(1, False), (2, False), (2, True), (3, False), (3, False)])
        self.assertEqual(self.trained, [1, 2, 3])
        self.assertEqual(self.scored, [1, 2, 3])

    def test_diagnostic_cannot_promote_even_with_positive_raw_verdict(self):
        self.diagnostic = 1
        self.run_series()
        first = self.stage(1)
        self.assertTrue(first.find("final")["diagnostic_only"])
        self.assertEqual(
            first.find("protocol")["initial"], self.stage(2).find("protocol")["initial"]
        )
        self.assertFalse(any(self.journal.find("transitions/1")["promoted"].values()))

    def test_check_only_budget_pause_and_schedule_tampering(self):
        self.assertEqual(self.run_series(dry=True)["completed"], 0)
        self.assertFalse(self.journal.path.exists())
        self.assertIsNone(
            series.sequence(self.schedule, self.journal.path, until=int(time.time()) + 100)
        )
        self.assertFalse((self.root / "deck1" / "allocation.json").exists())
        self.entries[2]["seconds"] += 1
        self.schedule.write_bytes(encode(dict(series=self.entries)))
        with self.assertRaisesRegex(ValueError, "Changed series schedule"):
            self.run_series()
        self.assertFalse(self.calls)

    def test_bad_first_seed_does_not_pin_a_schedule(self):
        manifest = self.root / self.entries[0]["manifest"]
        cfg = json.loads(manifest.read_bytes())
        for extra in (dict(continuation_mode="student"), dict(inherit_train=True)):
            manifest.write_bytes(encode(cfg | extra))
            with self.assertRaisesRegex(ValueError, "requires continue_from"):
                self.run_series()
            self.assertFalse(self.journal.path.exists())

    def test_incompatible_future_stage_fails_preflight_before_binding(self):
        manifest = self.root / self.entries[2]["manifest"]
        cfg = json.loads(manifest.read_bytes())
        for extra, error in (
            (dict(balance=5), "balance"),
            (dict(guard_defence=False), "playing defence"),
        ):
            manifest.write_bytes(encode(cfg | extra))
            with self.assertRaisesRegex(ValueError, error):
                self.run_series(dry=True)
            self.assertFalse(self.journal.path.exists())
        manifest.write_bytes(encode(cfg))
        for team in [cfg["initial"], *cfg["controls"]]:
            for name in team[1:4:2]:
                path = manifest.parent / name
                path.write_bytes(encode(dict(json.loads(path.read_bytes()), unit_encoder=[2])))

        def hashes(team):
            return [digest((manifest.parent / name).read_bytes()) for name in team]

        cfg["weights"] = fingerprint(
            [
                hashes(cfg["initial"]),
                list(map(hashes, cfg["controls"])),
                list(map(hashes, cfg["actors"])),
            ]
        )
        manifest.write_bytes(encode(cfg))
        with self.assertRaisesRegex(ValueError, "encoder"):
            self.run_series()
        self.assertFalse(self.journal.path.exists())

    def test_missing_recovery_student_and_late_start_leave_deck_free(self):
        path = self.root / self.entries[0]["manifest"]
        for confirm, error in ((False, "No training window"), (True, "No student")):
            with self.assertRaisesRegex(ValueError, error):
                asyncio.run(
                    native.run(
                        path, self.stage(1).path, int(time.time()) + 479, 300, confirm_only=confirm
                    )
                )
            self.assertIsNone(Store(path.parent).find("allocation"))
            self.assertIsNone(self.stage(1).find("protocol"))
        self.entries[1]["seconds"] = self.entries[1]["reserve"] + 181
        self.schedule.write_bytes(encode(dict(series=self.entries)))
        with self.assertRaisesRegex(ValueError, "budget"):
            self.run_series(dry=True)

    def test_restart_reuses_deadline_and_only_confirms_when_training_window_over(self):
        self.fault = (1, "student")
        with self.assertRaisesRegex(RuntimeError, "student"):
            self.run_series()
        end = self.journal.find("windows/1/1")["until"]
        with patch.object(series, "time") as clock, patch.object(series, "_run") as child:
            clock.time.return_value = end - 500
            child.side_effect = subprocess.TimeoutExpired("test", 10)
            with self.assertRaises(subprocess.TimeoutExpired):
                series.sequence(self.schedule, self.journal.path, until=end)
            self.assertEqual(child.call_args.args[2:], (end, 300, False))
            clock.time.return_value = end + 100
            with self.assertRaises(subprocess.TimeoutExpired):
                series.sequence(self.schedule, self.journal.path, until=end + 400)
            self.assertEqual(child.call_args.args[2:], (end + 400, 300, True))
        self.assertEqual(self.trained, [1])
        self.assertFalse(self.scored)

    def test_only_reserve_needed_for_closed_checkpoint(self):
        self.fault = (1, "frozen")
        with self.assertRaisesRegex(RuntimeError, "frozen"):
            self.run_series()
        self.fault = None
        result = series.sequence(self.schedule, self.journal.path, until=int(time.time()) + 305)
        self.assertIsNone(result)
        self.assertEqual(self.calls, [(1, False), (1, True)])
        self.assertEqual(self.scored, [1])
        self.assertTrue(self.journal.find("transitions/1"))
        self.assertIsNone(self.journal.find("started/2"))

    def test_disconnect_resumes_frozen_stage_once_with_the_same_deadline(self):
        self.fault = (1, "frozen")

        def disconnected(*args):
            try:
                self.launch(*args)
            except RuntimeError as err:
                self.assertEqual(str(err), "interrupted frozen")
                self.fault = None
                raise subprocess.CalledProcessError(native.ACTOR_DISCONNECTED, "child") from err

        with (
            patch.object(series, "_run", side_effect=disconnected) as child,
            patch.object(sys, "stderr", io.StringIO()),
        ):
            self.assertEqual(self.run_series()["completed"], 3)
        self.assertEqual(self.calls, [(1, False), (1, True), (2, False), (3, False)])
        self.assertEqual(child.call_args_list[0].args[2], child.call_args_list[1].args[2])
        self.assertEqual(self.scored, [1, 2, 3])
        self.assertEqual(self.trained, [1, 2, 3])

    def test_network_retry_is_bounded_and_other_failures_stop(self):
        for code, count in [(native.ACTOR_DISCONNECTED, 2), (1, 1)]:
            with (
                patch.object(
                    series, "_run", side_effect=subprocess.CalledProcessError(code, "child")
                ) as child,
                patch.object(sys, "stderr", io.StringIO()),
            ):
                with self.assertRaises(subprocess.CalledProcessError):
                    self.run_series()
                self.assertEqual(child.call_count, count)
        self.assertIsNone(self.journal.find("transitions/1"))
        self.assertFalse(self.scored)

    def test_native_disconnect_code_never_hides_a_mixed_failure(self):
        args = [
            "raid_flow",
            "--train",
            "--manifest",
            str(self.schedule),
            "--output",
            str(self.root / "isolated"),
            "--until",
            str(int(time.time()) + 500),
            "--reserve",
            "200",
        ]
        connection = ConnectionResetError("actor")
        errors = [
            connection,
            ExceptionGroup("pool", [connection]),
            ExceptionGroup("other", [connection, ValueError("bug")]),
        ]
        with (
            patch.object(sys, "argv", args),
            patch.object(sys, "stderr", io.StringIO()),
            patch.object(native, "run", side_effect=errors),
            patch.object(native.os, "umask"),
            patch.dict(native.os.environ),
        ):
            for _ in range(2):
                with self.assertRaises(SystemExit) as exc:
                    native.main()
                self.assertEqual(exc.exception.code, native.ACTOR_DISCONNECTED)
            with self.assertRaises(ExceptionGroup):
                native.main()

    def test_post_final_child_failure_checks_final_without_repeating_validation(self):
        def late_exit(*args):
            self.launch(*args)
            if self.index == 2:
                raise subprocess.TimeoutExpired("test", 30)
            raise subprocess.CalledProcessError(1, "test")

        with patch.object(series, "_run", late_exit), patch.object(sys, "stderr", io.StringIO()):
            self.assertEqual(self.run_series()["completed"], 3)
        self.assertEqual(self.scored, [1, 2, 3])
        self.assertEqual(self.calls, [(1, False), (2, False), (3, False)])

    def test_changed_confirmed_weights_fail_before_continuing(self):
        self.fault = (1, "final")
        with self.assertRaisesRegex(RuntimeError, "final"):
            self.run_series()
        (self.stage(1).path / "confirmed" / "policy.json").write_bytes(b"substitution")
        with self.assertRaisesRegex(ValueError, "Changed weights"):
            self.run_series()
        self.assertEqual(self.calls, [(1, False)])

    def research_seed(self):
        source = Store(self.root / "train")
        self.research_deck = self.manifest(4)
        card = self.cards["deck4"]
        f = card["family"]
        team = [source.put(raw) for raw in models("research")]
        actor = [source.put(raw) for raw in models("recent")[:2]]
        panel = [dict(card=card, actor=actor)]
        guard = dict(
            core=team[2:],
            incumbent=team[2:],
            panel=source.put_json(panel),
            baseline=dict(identity=fingerprint([panel, team[2:], team[2:]]), after={f: 0}),
        )
        memory = [dict(family=f, card=source.put_json(card), last=-12, visits=2, difficulty=1)]
        zero = source.record("students/0", dict(version=0))
        last = source.record(
            "students/1",
            dict(
                parent=fingerprint(zero),
                team=team,
                version=1,
                offset=362,
                adam=source.put(b"optimizer"),
                memory=source.put_json(memory),
                feedback=fingerprint(None),
                updates=dict(defence={}),
                safety=defence_guard.state(team[2:]),
                guard_replay=True,
                guard_check=source.put_json(guard),
            ),
        )
        ex = source.record("exclusions", {f: [geometry(card["position"]), "train"]})
        spec = dict(
            path="../train", version=1, checkpoint=fingerprint(last), exclusions=fingerprint(ex)
        )
        state = dict(
            weights=team[:4],
            attack=dict(steps=5808, value_steps=5808),
            defence=dict(steps=5808, value_steps=5808),
        )

        def load(buf, *, map_location, weights_only):
            self.assertEqual((buf.read(), map_location, weights_only), (b"optimizer", "cpu", True))
            return state

        self.enterContext(patch.dict(sys.modules, {"torch": SimpleNamespace(load=load)}))
        path = self.root / self.entries[0]["manifest"]
        path.write_bytes(
            encode(dict(json.loads(path.read_bytes()), bootstrap_student=spec, guard_replay=True))
        )
        return source, spec, state, actor

    def test_research_student_keeps_optimizer_and_recent_attacker_without_promotion(self):
        source, spec, _, actor = self.research_seed()
        self.assertEqual(self.run_series(dry=True)["completed"], 0)
        self.assertFalse(self.journal.path.exists())
        self.assertEqual(self.run_series()["completed"], 3)
        store = self.stage(1)
        initial = store.find("protocol")["initial"]
        self.assertEqual(initial, [digest(raw) for raw in models("initial")])
        first = store.find("students/0")
        self.assertEqual(first["origin"], spec["checkpoint"])
        last = source.find("students/1")
        for key in ("team", "adam", "safety", "guard_check"):
            self.assertEqual(first[key], last[key])
        self.assertNotEqual(first["team"], initial)
        for key in actor:
            self.assertEqual(source.get(key), store.get(key))
        for i in (0, 1):
            snapshot = (
                first
                if i == 0
                else dict(version=1, parent=fingerprint(first), guard_replay=True, offset=363)
            )
            [(_, attacker, role)] = sampling.long_refresh(
                store, store.json(first["memory"]), snapshot, i + 1, 8
            )
            self.assertEqual((attacker, role), (actor, "prior_win"))
        for i in (1, 2, 3):
            zero = self.stage(i).find("students/0")
            self.assertEqual(zero["offset"], 362 + i)
            self.assertEqual(len(self.stage(i).json(zero["memory"])), i)
        self.assertIsNone(source.find("final"))

    def test_research_seed_rejects_stale_adam_changed_pin_and_ambiguous_parent(self):
        source, spec, state, _ = self.research_seed()
        path = self.root / self.entries[0]["manifest"]
        config = json.loads(path.read_bytes())
        for extra in (
            dict(continue_from={}),
            dict(inherit_train=False),
            dict(guard_defence=False),
            dict(compare_defence="a"),
            dict(bootstrap_student=dict(spec, checkpoint="changed")),
            dict(bootstrap_student=dict(spec, exclusions="changed")),
        ):
            path.write_bytes(encode(config | extra))
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                self.run_series()
        path.write_bytes(encode(config))
        state["defence"]["value_steps"] = 0
        with self.assertRaisesRegex(ValueError, "research optimizer"):
            self.run_series()
        state["defence"]["value_steps"] = 5808
        source.record("final", dict(promote=True))
        with self.assertRaisesRegex(ValueError, "continue_from"):
            self.run_series()
        self.assertFalse(self.journal.path.exists())
        self.assertFalse(self.calls)

    def test_research_seed_cannot_replace_second_parent_or_reuse_future_geometry(self):
        self.research_seed()
        first, second = self.entries[:2]
        self.schedule.write_bytes(encode(dict(series=[second, first])))
        with self.assertRaisesRegex(ValueError, "automatic student"):
            self.run_series()
        self.schedule.write_bytes(encode(dict(series=[first, self.research_deck])))
        with self.assertRaisesRegex(ValueError, "Reused series"):
            self.run_series()
        self.assertFalse(self.journal.path.exists())

    def test_expanded_research_registry_blocks_future_layout_during_schedule_check(self):
        source, spec, _, _ = self.research_seed()
        path = self.root / self.entries[0]["manifest"]
        config = json.loads(path.read_bytes())
        original = source.find("exclusions")
        # A newly exposed TRAIN layout has a different name in the third panel.
        registry = original | {"opened": [fingerprint("3-valid1-3"), "train"]}
        (path.parent / "research-exclusions.json").write_bytes(encode(registry))
        config["bootstrap_student"] = dict(
            spec, protocol=fingerprint({}), research_exclusions=fingerprint(registry)
        )
        path.write_bytes(encode(config))
        with self.assertRaisesRegex(ValueError, "Reused series"):
            self.run_series(dry=True)
        self.assertFalse(self.calls)
        self.assertFalse(self.journal.path.exists())

    def test_external_first_parent_is_pinned_and_subsequent_overrides_are_forbidden(self):
        self.run_series()
        source = self.stage(3)
        entry = self.manifest(4)
        path = self.root / entry["manifest"]
        cfg = json.loads(path.read_bytes())
        cfg["continue_from"] = dict(path=str(source.path), final="unbound")
        path.write_bytes(encode(cfg))
        self.schedule.write_bytes(encode(dict(series=[entry])))
        self.journal = Store(self.root / "next")
        with self.assertRaisesRegex(ValueError, "Changed predecessor"):
            self.run_series()
        cfg["continue_from"]["final"] = fingerprint(source.find("final"))
        path.write_bytes(encode(cfg))
        self.run_series()
        self.assertEqual(self.stage(1).find("students/0")["offset"], 3)
        self.assertEqual(
            self.stage(1).find("protocol")["initial"], source.find("final")["confirmed"]
        )
        self.schedule.write_bytes(encode(dict(series=[self.manifest(5), entry])))
        with self.assertRaisesRegex(ValueError, "automatic student"):
            self.run_series(dry=True)

    def test_missing_final_after_transition_cannot_trigger_another_valid(self):
        self.run_series()
        final = self.stage(3).path / "final.json"
        final.rename(final.with_suffix(".missing"))
        with self.assertRaisesRegex(ValueError, "Missing series final"):
            self.run_series()
        self.assertEqual(self.scored, [1, 2, 3])
        self.assertEqual(len(self.calls), 3)

    def test_interrupted_supervisor_cannot_overlap_workers_or_change_the_bound_manifest(self):
        self.fault = (1, "final")
        with self.assertRaisesRegex(RuntimeError, "final"):
            self.run_series()
        with (self.stage(1).path / "lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with self.assertRaises(BlockingIOError):
                self.run_series()
        (self.root / "deck1" / ".raid-flow-series.json").write_bytes(b"{}")
        with self.assertRaisesRegex(ValueError, "Changed bound manifest"):
            self.run_series()
        self.assertEqual(self.calls, [(1, False)])

    def test_child_command_uses_the_native_entry_point_and_a_hard_timeout(self):
        deadline = int(time.time()) + 600
        path = self.root / "deck1" / "manifest.json"
        with patch.object(series.subprocess, "run") as child:
            self.native_command(path, self.stage(1).path, deadline, 200, True)
        args, kwargs = child.call_args
        self.assertEqual(args[0][:5], [sys.executable, "-B", "-m", "tools.ai.raid_flow", "--train"])
        self.assertEqual(
            args[0][-5:], ["--until", str(deadline), "--reserve", "200", "--confirm-only"]
        )
        self.assertTrue(kwargs["check"])
        self.assertTrue(0 < kwargs["timeout"] <= 600)
        self.assertEqual(kwargs["cwd"], Path(__file__).resolve().parents[2])

    def test_bad_future_options_stop_before_the_first_run(self):
        path = self.root / self.entries[-1]["manifest"]
        cfg = json.loads(path.read_bytes())
        cfg.update(defence_menus="train", long_memory=False)
        path.write_bytes(encode(cfg))
        with self.assertRaisesRegex(ValueError, "Defence checks"):
            self.run_series(dry=True)
        self.assertFalse(self.calls)
        self.assertFalse(self.journal.path.exists())

    def test_later_training_cannot_reuse_first_validation_geometry(self):
        root = self.root / "deck3"
        path = root / "cards" / "train1.json"
        meta = json.loads(path.read_bytes())
        meta["geometry"][1] = fingerprint("1-valid1-3")
        path.write_bytes(encode(meta))
        manifest = root / "manifest.json"
        cfg = json.loads(manifest.read_bytes())
        cfg["registry"]["train1"] = digest(path.read_bytes())
        manifest.write_bytes(encode(cfg))
        with self.assertRaisesRegex(ValueError, "Reused series"):
            self.run_series()
        self.assertFalse(self.calls)


if __name__ == "__main__":
    unittest.main()
