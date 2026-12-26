"""The learner reads only train data. The tournament reads only immutable snapshots."""

import asyncio
import shutil
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import nullcontext
from functools import partial

from . import defence_guard, panels, plans, recovery, retention, sampling, update_review
from .store import fingerprint, require


def planner_parent(step, long_memory):
    """The legacy planner starts at phase opening. Reanalysis uses the commit parent."""
    return step - 1 if long_memory else 2 * ((step - 1) // 2)


def check_lineage(store, zero, steps, *, guarded=False):
    """Do not fill a hole on restart or select an older prefix for VALID."""
    student = zero
    for i in range(1, steps + 1):
        row = store.find(f"students/{i}")
        if row is None:
            continue
        require(
            student["version"] == i - 1
            and row["version"] == i
            and row["parent"] == fingerprint(student),
            "Broken student chain",
        )
        if guarded:
            require("safety" in row, "Missing defence review")
        student = row
    closed = store.find("closed")
    if closed is not None:
        require(
            closed == dict(version=student["version"], checkpoint=fingerprint(student)),
            "Changed closed checkpoint",
        )
    return student


async def train_group(flows, *, through):
    """Share one GPU thread and actor pool across independent learner journals."""
    require(1 <= len(flows) <= 3, "Expected one to three training streams")
    require(len({f.store.path for f in flows}) == len(flows), "Repeated learner journal")
    require(all(f.pool is flows[0].pool for f in flows), "Expected one shared actor pool")
    # Keep CUDA work and the process-wide PyTorch seed exclusive. Simulations
    # can advance independently until the common selection boundary.
    with ThreadPoolExecutor(max_workers=1, thread_name_prefix="raid-learner") as executor:
        async with asyncio.TaskGroup() as group:
            for flow in flows:
                group.create_task(flow.train(through=through, executor=executor))


class Flow:
    def __init__(
        self,
        store,
        pool,
        decks,
        initial,
        controls,
        actors,
        history,
        learner,
        *,
        seed=None,
        nomination="screened",
        planner_passes=(5,),
        audit_defence=False,
        review_defence=False,
        recovery_budget=0,
        preserve_wins=False,
        guard_defence=False,
        long_memory=False,
        training_league=False,
        surprise_defence=False,
        refit_planner=False,
        verify_defence=False,
        protect_update=False,
        defence_menus="off",
        stock_trace=False,
        guard_replay=False,
        audit_guard_capture=False,
        audit_guard_execution=False,
        skip_diagnostic_validation=False,
    ):
        self.store, self.pool, self.decks = store, pool, decks
        self.initial, self.controls, self.actors = initial, controls, actors
        self.history, self.learner = history, learner
        seed = seed or dict(team=initial, adam=None, offset=0)
        require(nomination in ("screened", "latest"), "Unknown nomination rule")
        self.nomination = nomination
        require(
            type(skip_diagnostic_validation) is bool
            and (not skip_diagnostic_validation or nomination == "screened"),
            "Skipping diagnostic validation requires screened nomination",
        )
        self.skip_diagnostic_validation = skip_diagnostic_validation
        require(not audit_defence or nomination == "latest", "TUNE reserved for selection")
        self.audit_defence = audit_defence
        require(type(review_defence) is bool, "Invalid defence review option")
        self.review_defence = review_defence
        recovery.check_budget(recovery_budget)
        self.recovery_budget = recovery_budget
        require(
            type(preserve_wins) is bool and (not preserve_wins or recovery_budget),
            "Preservation requires recovery",
        )
        self.preserve_wins = preserve_wins
        require(type(guard_defence) is bool and type(long_memory) is bool, "Invalid training mode")
        self.guard_defence = guard_defence
        self.long_memory = long_memory
        require(
            type(training_league) is bool
            and (not training_league or (long_memory and guard_defence)),
            "Training league requires long memory and a guarded defence",
        )
        self.training_league = training_league
        require(type(surprise_defence) is bool, "Invalid defence search mode")
        require(
            type(refit_planner) is bool
            and (not refit_planner or (preserve_wins and guard_defence and long_memory)),
            "Planner refit requires guarded recovery and long memory",
        )
        self.surprise_defence = surprise_defence
        self.refit_planner = refit_planner
        require(
            type(guard_replay) is bool and (not guard_replay or (guard_defence and long_memory)),
            "Guard replay requires long memory and a guarded defence",
        )
        self.guard_replay = guard_replay
        require(
            type(audit_guard_capture) is bool
            and (not audit_guard_capture or (guard_replay and recovery_budget > 0)),
            "Guard capture audit requires replay and a positive recovery budget",
        )
        self.audit_guard_capture = audit_guard_capture
        require(
            type(audit_guard_execution) is bool
            and (not audit_guard_execution or (guard_replay and recovery_budget > 0)),
            "Guard execution audit requires replay and a positive recovery budget",
        )
        self.audit_guard_execution = audit_guard_execution
        self.checks = dict(verify_defence=verify_defence, protect_update=protect_update)
        self.defence_menus = defence_menus
        self.menus = sampling.menu_enabled(defence_menus, verify_defence)
        require(
            type(stock_trace) is bool and (not stock_trace or self.menus),
            "Stock trace needs menus",
        )
        self.stock_trace = stock_trace
        self.measure_outcomes = self.menus or verify_defence
        checking = self.measure_outcomes or protect_update
        require(
            all(type(v) is bool for v in self.checks.values())
            and (not checking or (long_memory and guard_defence))
            and not (checking and audit_defence),
            "Defence checks require current actors and a guarded learner without comparison Adam",
        )
        require(
            isinstance(planner_passes, (list, tuple))
            and planner_passes
            and all(type(n) is int and 1 <= n <= 5 for n in planner_passes),
            "Invalid planner schedule",
        )
        self.planner_passes = tuple(planner_passes)
        self.zero = dict(version=0, memory=store.put_json([])) | seed
        require(
            not self.zero.get("execution_queue") or audit_guard_execution,
            "Cannot drop pending execution audits",
        )
        if self.guard_replay and (self.zero.get("guard_check") or self.zero.get("recent_holds")):
            self.zero["guard_replay"] = True
        # Pin the decision before TUNE. Leave old checkpoint hashes unchanged.
        if self.skip_diagnostic_validation:
            self.zero["skip_diagnostic_validation"] = True
        else:
            require("skip_diagnostic_validation" not in seed, "Unexpected validation override")
        if guard_defence:
            self.zero.setdefault("safety", defence_guard.state(initial[2:]))
            defence_guard.validate(store, self.zero["safety"], store.json(self.zero["memory"]))
        else:
            require("safety" not in seed, "Cannot silently drop the previous playing defence")
        store.record("students/0", self.zero)

    def commit(self, i, parent, records, feedback, *, defence_scale=1.0):
        # Runs in the sole learner thread. Only the event loop can publish a student.
        require(parent["version"] == i - 1, "Nonsequential student")
        memory = sampling.memory_after(self.store.json(parent["memory"]), records, i)
        batches = sampling.slices(
            self.store, records, i, self.decks.train, long_memory=self.long_memory
        )
        if feedback:
            allowed = set(feedback["allowed"])
            require(
                allowed <= self.decks.train
                and feedback["version"] == planner_parent(i, self.long_memory),
                "Expired evidence",
            )
            if self.long_memory:
                require(
                    feedback["parent"] == fingerprint(parent),
                    "Wrong feedback checkpoint",
                )
                fresh = [x for x in records if not x["refresh"]]
                panel = self.store.json(feedback["panel"])[: len(fresh)]
                block = self.store.find(f"samples/{i}")
                require(
                    block
                    and block.get("pairings") == fingerprint(panel)
                    and [e["card"]["family"] for e in panel] == feedback["fresh"]
                    and set(feedback["fresh"]) == {r["family"] for r in fresh},
                    "Wrong discovery panel",
                )
            require(feedback["feedback_plan"] == parent["team"][4], "Wrong feedback planner")
            source = self.store.find(f"students/{feedback['version']}")
            require(
                source and feedback["parent"] == fingerprint(source), "Wrong feedback checkpoint"
            )
            signals = self.store.json(feedback["pairs"])
        else:
            allowed = set()
            signals = []
        pending = parent.get("next_pairs")
        if pending:
            require(pending["defence"] == parent["team"][2:], "Wrong rescue checkpoint")
            extra = self.store.json(pending["pairs"])
            require(
                extra
                and all(
                    r["verified"]
                    and r["split"] == "train"
                    and r["family"] in self.decks.train
                    and r["better_stars"] == 0 < r["worse_stars"] <= 3
                    for r in extra
                ),
                "Unverified rescue target",
            )
            # A final odd phase can already include the same comparison.
            known = {fingerprint(r) for r in signals}
            signals.extend(r for r in extra if fingerprint(r) not in known)
            allowed.update(r["family"] for r in extra)
        verified = self.checks["verify_defence"]
        if verified:
            evidence = update_review.verified_inputs(
                self.store, parent, records, self.decks.train, batches, signals, allowed
            )
        if self.menus:
            evidence = update_review.menu_inputs(
                self.store, parent, records, self.decks.train, batches, self.defence_menus
            )
        options = dict(defence_scale=defence_scale) if defence_scale != 1.0 else {}
        team, adam, stats = self.learner(parent, batches, signals, allowed, **options)
        if self.measure_outcomes:
            stats["outcomes"] = evidence
        if self.menus:
            expected = evidence.get("verified", 0) if self.defence_menus == "train" else 0
            require(
                stats["defence"].get("menus", {}).get("count", 0) == expected,
                "Incomplete defence menu fit",
            )
        require(team[4] == parent["team"][4] and adam, "Wrong planner or missing optimizer")
        return dict(
            version=i,
            offset=parent["offset"],
            parent=fingerprint(parent),
            team=team,
            adam=adam,
            memory=self.store.put_json(memory),
            samples=fingerprint(records),
            feedback=fingerprint(feedback),
            **({"guard_replay": True} if self.guard_replay else {}),
            **({"audit_guard_capture": True} if self.audit_guard_capture else {}),
            comparisons=self.store.put_json(signals)
            if pending or verified
            else (feedback["pairs"] if feedback else None),
            win_review=parent.get("win_review", []),
            scheduled_wins=parent.get("scheduled_wins", []),
            updates=stats,
            **({"safety": parent["safety"]} if self.guard_defence else {}),
        )

    async def train(self, *, through=None, executor=None):
        """Stop between complete planner phases without shortening the registered horizon."""
        end = self.decks.steps if through is None else through
        require(
            type(end) is int
            and 1 <= end <= self.decks.steps
            and (end == self.decks.steps or end % 2 == 0),
            "Stop only after a complete planner phase",
        )
        store = self.store
        student = self.zero
        champ = self.initial
        queue = {}
        comparison = None
        audit = None
        planning = None
        lookahead = sampling.lookahead(self.long_memory)
        loop = asyncio.get_running_loop()
        owner = (
            ThreadPoolExecutor(max_workers=1, thread_name_prefix="raid-learner")
            if executor is None
            else nullcontext(executor)
        )
        with owner as executor:
            try:
                for i in range(1, end + 1):
                    cached = store.find(f"students/{i}")
                    if cached:
                        require(
                            cached["version"] == i and cached["parent"] == fingerprint(student),
                            "Broken student chain",
                        )
                        require(
                            cached.get("guard_replay", False) is self.guard_replay,
                            "Changed guard replay mode",
                        )
                        require(
                            cached.get("audit_guard_capture", False) is self.audit_guard_capture,
                            "Changed guard capture audit",
                        )
                        require(
                            ("guard_execution" in cached) is self.audit_guard_execution,
                            "Changed guard execution audit",
                        )
                        if self.guard_defence:
                            require("safety" in cached, "Missing defence review")
                            panels.playing_team(cached)
                        else:
                            require("safety" not in cached, "Cannot drop the playing defence")
                        block = store.find(f"samples/{i}")
                        require(
                            (block or {}).get("stock_trace", False) is self.stock_trace,
                            "Changed stock trace mode",
                        )
                        for key, enabled in self.checks.items():
                            require(
                                (block or {}).get(key, False) is enabled,
                                "Changed defence checks",
                            )
                        require(
                            (block or {}).get("defence_menus", "off") == self.defence_menus,
                            "Changed defence menu mode",
                        )
                        require(
                            ("update_review" in cached) is self.checks["protect_update"]
                            and ("outcome_transfer" in cached) is self.measure_outcomes
                            and ("outcomes" in cached.get("updates", {})) is self.measure_outcomes,
                            "Missing defence review evidence",
                        )
                        if self.menus or any(self.checks.values()):
                            require(
                                block["snapshot"] == cached["parent"]
                                and fingerprint(block["records"]) == cached["samples"],
                                "Changed defence training samples",
                            )
                        require(
                            (block or {}).get("surprise_defence", False) is self.surprise_defence,
                            "Changed defence search mode",
                        )
                        if cached.get("feedback") != fingerprint(None):
                            require(
                                ("planner_refit" in cached) is self.refit_planner,
                                "Changed planner refit mode",
                            )
                        if self.training_league or (block and "training_league" in block):
                            require(
                                self.training_league
                                and block
                                and block.get("training_league")
                                == fingerprint([self.initial, self.controls, self.actors])
                                and fingerprint(block["records"]) == cached["samples"],
                                "Changed training league",
                            )
                        student = cached
                    else:
                        if shutil.disk_usage(store.path).free < (10 << 30):
                            raise RuntimeError("Insufficient reserve for a checkpoint")
                        phase = (i + 1) // 2
                        phase_end = i % 2 == 0 or i == self.decks.steps
                        round_at_depth = plans.depth_round(self.planner_passes, phase)
                        panel = None
                        if self.long_memory and phase_end:
                            panel = plans.fresh_panel(
                                self.decks,
                                phase,
                                student["team"],
                                self.actors,
                                round_at_depth,
                                current_only=i % 2 == 0,
                            )
                        for n in range(i, min(i + lookahead, end + 1)):
                            if n not in queue:
                                source = store.find(f"students/{max(0, n - lookahead)}")
                                queue[n] = asyncio.create_task(
                                    sampling.collect(
                                        store,
                                        self.pool,
                                        self.decks,
                                        n,
                                        source,
                                        self.initial,
                                        self.controls,
                                        self.actors,
                                        long_memory=self.long_memory,
                                        panel=panel,
                                        training_league=self.training_league,
                                        surprise_defence=self.surprise_defence,
                                        defence_menus=self.defence_menus,
                                        stock_trace=self.stock_trace,
                                        **self.checks,
                                    )
                                )
                        if planning is None and (phase_end or not self.long_memory):
                            source = store.find(f"students/{planner_parent(i, self.long_memory)}")
                            planning = asyncio.create_task(
                                plans.train_plan(
                                    store,
                                    self.pool,
                                    self.decks,
                                    phase,
                                    source,
                                    self.history,
                                    self.actors,
                                    passes=self.planner_passes[
                                        (phase - 1) % len(self.planner_passes)
                                    ],
                                    round_at_depth=round_at_depth,
                                    review=self.review_defence,
                                    recovery_budget=self.recovery_budget,
                                    preserve_wins=self.preserve_wins,
                                    guard_replay=self.guard_replay,
                                )
                            )
                        records = await queue.pop(i)
                        feedback = None
                        if phase_end:
                            feedback = await planning
                            planning = None
                        began = time.monotonic()
                        new = await loop.run_in_executor(
                            executor, self.commit, i, student, records, feedback
                        )
                        learner_time = time.monotonic() - began
                        if self.checks["protect_update"]:
                            fit_parent = partial(self.commit, i, student, records, feedback)

                            async def retry(scale, fit_parent=fit_parent):
                                nonlocal learner_time
                                start = time.monotonic()
                                fit = partial(fit_parent, defence_scale=scale)
                                proposal = await loop.run_in_executor(executor, fit)
                                learner_time += time.monotonic() - start
                                return proposal

                            new = await update_review.choose(
                                store, self.pool, student, records, self.decks.train, new, retry
                            )
                        if feedback:
                            transfer = partial(
                                plans.transfer,
                                store,
                                self.pool,
                                new,
                                feedback,
                                self.decks,
                                self.controls,
                                **({"refit_planner": True} if self.refit_planner else {}),
                            )
                            if self.guard_defence:
                                await defence_guard.advance(
                                    store,
                                    self.pool,
                                    self.decks,
                                    new,
                                    feedback,
                                    self.recovery_budget,
                                    transfer=transfer,
                                )
                            else:
                                await transfer()
                        if student.get("scheduled_wins"):
                            await plans.observe_wins(store, self.pool, new, self.decks)
                        await self.review_update(student, new)
                        student = store.record(f"students/{i}", new)
                        print(
                            "student",
                            i,
                            "parent",
                            i - 1,
                            "learner_seconds",
                            round(learner_time, 3),
                            "simulations",
                            dict(self.pool.counts),
                            flush=True,
                        )
                    if self.nomination == "screened" and (i % 8 == 0 or i == self.decks.steps):
                        if comparison is not None:
                            champ = await comparison
                        comparison = asyncio.create_task(
                            panels.screen(
                                store,
                                self.pool,
                                self.decks,
                                (i + 7) // 8,
                                champ,
                                panels.playing_team(student),
                                self.controls,
                            )
                        )
                    if self.audit_defence and i % 8 == 0:
                        if audit is not None and audit.done():
                            await audit
                            audit = None
                        if audit is None:
                            audit = asyncio.create_task(self.audit_block(i, i // 8))
                if comparison is not None:
                    await comparison
            finally:
                active = [
                    t for t in [*queue.values(), comparison, planning, audit] if t is not None
                ]
                for task in active:
                    task.cancel()
                await asyncio.gather(*active, return_exceptions=True)

    async def review_update(self, parent, proposal):
        """Check the frozen proposal against both archives before committing it."""
        if not (self.measure_outcomes or self.audit_guard_execution):
            return
        from .guard_replay import after_update, follow_up
        from .outcome_transfer import after_fit

        train = self.decks.train
        async with asyncio.TaskGroup() as group:
            if self.measure_outcomes:
                transfer = group.create_task(
                    after_fit(self.store, self.pool, proposal.copy(), train)
                )
            if self.audit_guard_execution:
                proposal["guard_execution"] = await after_update(
                    self.store, self.pool, parent, proposal, train
                )
                await follow_up(self.store, self.pool, parent, proposal, train)
        if self.measure_outcomes:
            proposal["outcome_transfer"] = transfer.result()

    async def audit_block(self, version, block):
        try:
            await panels.defence_audit(
                self.store,
                self.pool,
                self.decks,
                self.store.find(f"students/{version}"),
                self.controls,
                block,
            )
        except (ConnectionError, TimeoutError, ValueError, RuntimeError) as exc:
            # Only the optional TUNE comparison may be deferred. Propagate
            # cancellation, and never write an incomplete or invalid score.
            print("deferred control audit", version, block, repr(exc), flush=True)

    async def finish_audit(self, deadline):
        """Only spend remaining time after VALID on further paired comparisons."""
        require(self.audit_defence and self.store.find("final"), "Missing confirmed result")
        version = self.store.find("closed")["version"]
        end = 2 * ((self.decks.steps + 7) // 8) + 2
        self.pool.start()
        try:
            async with asyncio.timeout(max(0, deadline - time.time())):
                for block in range(1, end + 1):
                    if time.time() >= deadline:
                        break
                    await self.audit_block(min(8 * block, version), block)
        except TimeoutError:
            print("control audit deadline", flush=True)
        finally:
            await self.pool.close()

    def seal(self):
        # Write the stop point before spending any of the reserve on selection.
        student = check_lineage(self.store, self.zero, self.decks.steps, guarded=self.guard_defence)
        version = student["version"]
        require(version > 0, "No learner checkpoint")
        if self.guard_defence:
            defence_guard.validate(
                self.store, student["safety"], self.store.json(student["memory"])
            )
        for key in {
            student["memory"],
            student["adam"],
            *student["team"],
            *panels.playing_team(student),
        }:
            self.store.get(key)
        return self.store.record("closed", dict(version=version, checkpoint=fingerprint(student)))

    async def freeze(self):
        old = self.store.find("frozen")
        if old:
            require(old.get("nomination", "screened") == self.nomination, "Changed nomination")
            require(
                old.get("skip_diagnostic_validation", False) is self.skip_diagnostic_validation,
                "Changed validation mode",
            )
            require(old["initial"] == self.initial, "Changed tournament baseline")
            return old
        closed = self.seal()
        version = closed["version"]
        student = self.store.find(f"students/{version}")
        champ = self.initial
        through = 0
        rounds = (version + 7) // 8 if self.nomination == "screened" else 0
        for index in range(1, rounds + 1):
            through = min(index * 8, version)
            contender = panels.playing_team(self.store.find(f"students/{through}"))
            await panels.screen(
                self.store,
                self.pool,
                self.decks,
                index,
                champ,
                contender,
                self.controls,
            )
            selected = self.store.find(f"screen/{index}/decision")
            scheduled = self.store.find(f"screen/{index}/schedule")
            require(
                through <= version
                and scheduled["champion"] == champ
                and scheduled["student"] == contender,
                "Invalid tournament history",
            )
            champ = selected["winner"]
        # A preregistered last checkpoint makes one fixed comparison, with no
        # TUNE selection, retries or fallback after seeing any VALID outcomes.
        latest = panels.playing_team(student)
        if self.nomination == "latest":
            champ = latest
            through = version
        diagnostic_sides = dict(
            attack=champ[:2] == self.initial[:2], defence=champ[2:] == self.initial[2:]
        )
        trial = (latest if diagnostic_sides["attack"] else champ)[:2] + (
            latest if diagnostic_sides["defence"] else champ
        )[2:]
        frozen = dict(
            version=version,
            through=through,
            checkpoint=closed["checkpoint"],
            exclusions=fingerprint(self.store.find("exclusions")),
            initial=self.initial,
            nomination=self.nomination,
            screened=champ if self.nomination == "screened" else None,
            trial=trial,
            diagnostic_only=all(diagnostic_sides.values()),
            diagnostic_sides=diagnostic_sides,
            blocks=self.decks.blocks,
            roster=panels.roster(self.initial, trial, self.controls),
        )
        if self.skip_diagnostic_validation:
            frozen["skip_diagnostic_validation"] = True
        report = await asyncio.to_thread(
            retention.review, self.store, version, student["team"], trial, self.decks.train
        )
        self.store.record("retention", report)
        self.store.export(student["team"], "latest")
        self.store.export(latest, "playing")
        self.store.export(trial, "nominee")
        return self.store.record("frozen", frozen)

    async def run(self, training_until):
        check_lineage(self.store, self.zero, self.decks.steps, guarded=self.guard_defence)
        if self.store.find("final"):
            return panels.verify_final(self.store, self.decks, self.initial, self.controls)
        if not self.store.find("closed") and training_until > time.time():
            budget = asyncio.timeout(max(0, training_until - time.time()))
            self.pool.start()
            try:
                async with budget:
                    await self.train()
            except TimeoutError:
                if not budget.expired():
                    raise
            finally:
                await self.pool.close()
        self.pool.start()
        try:
            frozen = await self.freeze()
            return await panels.confirm(self.store, self.pool, self.decks, frozen, self.controls)
        finally:
            await self.pool.close()
