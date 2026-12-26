"""Bounded research lineages. Only the elected learner can enter the normal final."""

import asyncio
import copy
import re
import threading

from .raid_flow import panels, sampling
from .raid_flow.engine import Flow, planner_parent, train_group
from .raid_flow.store import Store, fingerprint, require
from .raid_pair_selection import gate

# A rollout at fork+LOOKAHEAD is the first with the fork's own controller.
GRACE = 2 * ((sampling.LOOKAHEAD + 1) // 2)
INTERVAL = 8


class Branch(Store):
    """Private journals, shared content-addressed weights, cards and training examples."""

    def __init__(self, root, name):
        require(re.fullmatch(r"base|b[0-9a-f]{24}", name), "Invalid branch")
        super().__init__(root.path / "research" / name)
        self.root, self.name = root, name

    def object_path(self, key):
        return self.root.object_path(key)


def checkpoint(store, step):
    row = store.find(f"students/{step}")
    require(row and row["version"] == step, "Missing checkpoint")
    panels.playing_team(row)
    return row


def alternative(store, step):
    """Consider only a real local curriculum winner rejected during transfer."""
    row = checkpoint(store, step)
    attempt = row.get("transfer")
    if not attempt or attempt["accepted"]:
        return None
    require(step >= 2 and not step % 2, "Off-phase proposal")
    phase = store.find(f"plans/{step // 2}")
    block = store.find(f"samples/{step}")
    require(block, "Missing rollout batch")
    prior = checkpoint(store, planner_parent(step, block.get("long_memory", False)))
    require(
        phase
        and fingerprint(phase) == row["feedback"]
        and phase["parent"] == fingerprint(prior)
        and phase["version"] == prior["version"]
        and phase["feedback_plan"] == prior["team"][4] == row["team"][4]
        and phase["plan"] == attempt["proposed"] != row["team"][4]
        and type(phase["chosen"]) is int
        and 0 < phase["chosen"] <= len(phase["history"]),
        "Unbound planner proposal",
    )
    key = phase["feedback_plan"]
    for entry in phase["history"][: phase["chosen"]]:
        fit = entry["fit"]
        require(fit["changed"] and fit["source"] == key, "Broken planner ancestry")
        key = fit["output"]
    require(key == phase["plan"] and entry["results"]["eligible"], "Unverified local winner")
    store.get(key)
    return key


def _check_comparisons(store, parent, current, phase):
    """Include single-use rescues merged by Flow.commit, even across a restart."""
    pairs = phase["pairs"] if phase else None
    pending = parent.get("next_pairs")
    if not pending:
        require(current["comparisons"] == pairs, "Unbound comparisons")
        return
    extra = store.json(pending["pairs"])
    signals = store.json(pairs) if pairs else []
    seen = {fingerprint(item) for item in signals}
    signals.extend(item for item in extra if fingerprint(item) not in seen)
    require(
        pending["defence"] == parent["team"][2:]
        and extra
        and current["comparisons"]
        and store.json(current["comparisons"]) == signals,
        "Unbound rescue comparisons",
    )


def copy_prefix(source, target, step, *, origin=None):
    """Copy only committed ancestry. Never import speculative rollouts or panel results."""
    current = checkpoint(source, 0)
    target.record("students/0", current)
    long_memory = None
    for i in range(1, step + 1):
        parent = current
        current = checkpoint(source, i)
        block = source.find(f"samples/{i}")
        require(block, "Missing rollout batch")
        if long_memory is None:
            long_memory = block.get("long_memory", False)
        actor = checkpoint(source, max(0, i - sampling.lookahead(long_memory)))
        require(
            current["parent"] == fingerprint(parent)
            and block.get("long_memory", False) is long_memory
            and block["snapshot"] == fingerprint(actor)
            and all(r["actor_version"] == actor["version"] for r in block["records"])
            and current["samples"] == fingerprint(block["records"]),
            "Broken student or rollout ancestry",
        )
        target.record(f"samples/{i}", block)
        plan = None
        if i % 2 == 0 or current["feedback"] != fingerprint(None):
            phase = (i + 1) // 2
            plan = source.find(f"plans/{phase}")
            require(
                plan
                and fingerprint(plan) == current["feedback"]
                and plan["version"] == planner_parent(i, long_memory)
                and plan["parent"] == fingerprint(checkpoint(source, plan["version"])),
                "Unbound training phase",
            )
            target.record(f"plans/{phase}", plan)
            for tag in ("schedule", "decision"):
                name = f"planner-check/{i}/{tag}"
                evidence = source.find(name)
                if evidence is not None:
                    target.record(name, evidence)
        _check_comparisons(source, parent, current, plan)
        if i == step:
            keys = {
                current["memory"],
                current["adam"],
                *current["team"],
                *panels.playing_team(current),
            }
            for k in keys:
                source.get(k)
            if origin is not None:
                # The recorded transfer describes the parent's rejection. The new
                # training planner leaves Adam and any approved defence intact.
                current = dict(
                    current, team=current["team"][:4] + [origin["plan"]], research=origin
                )
                current.pop("next_pairs", None)
        target.record(f"students/{i}", current)
    return current


def fork(source, step):
    plan = alternative(source, step)
    require(plan, "No research proposal")
    origin = dict(
        parent=source.name, step=step, checkpoint=fingerprint(checkpoint(source, step)), plan=plan
    )
    child = Branch(source.root, "b" + fingerprint(origin)[:24])
    child.record("origin", origin)
    copy_prefix(source, child, step, origin=origin)
    return child


async def screen(
    store, pool, decks, controls, contestants, step, indices, *, training_league=False
):
    """Compare frozen learners on the same independent TUNE maps, once per family."""
    stage = f"research/tune/{step}"
    rows = [checkpoint(branch, step) for branch in contestants]
    approved = [panels.playing_team(r)[2:] for r in rows]
    # A shared incumbent gives an automatic tie even when the learners
    # diverge. Break that tie only for choosing a training lineage on TUNE.
    # Selection and VALID below still use the elected branch's playing_team.
    common = all(d == approved[0] for d in approved)
    compare_students = training_league and common
    defences = [r["team"][2:] for r in rows] if compare_students else approved
    attacks = [t[:2] for t in controls]
    require(
        len(attacks) == 2 and attacks[0] != attacks[1] and len(indices) >= 2,
        "Invalid TUNE schedule",
    )
    schedule = store.record(
        stage + "/schedule",
        dict(
            checkpoints=[fingerprint(r) for r in rows],
            names=[b.name for b in contestants],
            defences=defences,
            **(
                {"approved": approved, "compare_students": compare_students}
                if training_league
                else {}
            ),
            attacks=attacks,
            blocks=indices,
        ),
    )
    seen = set()
    table = []

    async def play(card, attack):
        results = await asyncio.gather(
            *(pool.run(dict(mode="match", card=card), attack + defence) for defence in defences)
        )
        return [panels.score(r) for r in results]

    for index in indices:
        cards = decks.get("tune", index)
        for c in cards:
            f = c["family"]
            require(
                c["split"] == "tune"
                and f not in seen
                and f not in decks.train
                and decks.identities[f] == [decks.geometry(c["position"]), "tune"],
                "Repeated or non-TUNE evaluation",
            )
            seen.add(f)
        key = f"{stage}/block/{index}"
        pin = fingerprint([schedule, index, cards])
        saved = store.find(key)
        if saved is None:
            results = await asyncio.gather(*(play(c, a) for c in cards for a in attacks))
            saved = store.record(
                key, dict(pin=pin, scores=[results[j : j + 2] for j in range(0, len(results), 2)])
            )
        require(saved["pin"] == pin and len(saved["scores"]) == len(cards), "Changed TUNE block")
        table.extend(saved["scores"])
    ranking = gate(table, attack=False)
    for m in ranking["metrics"][1:]:
        j = m["index"]
        complete = [c for c in table if all(r[0] >= 0 and r[j] >= 0 for r in c)]
        m["threes"] = [sum(r[k] == 3 for c in complete for r in c) for k in (0, j)]
    chosen = contestants[ranking["index"]]
    store.record(
        stage + "/decision",
        dict(
            schedule=fingerprint(schedule),
            scores=fingerprint(table),
            ranking=ranking,
            winner=chosen.name,
        ),
    )
    return chosen


class Research:
    """One GPU and actor pool. A cycle ends only at a common committed phase."""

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
        width=3,
        seed=None,
        **options,
    ):
        require(type(width) is int and 2 <= width <= 3, "Expected two or three active learners")
        # Leave two unseen TRAIN blocks for the last ordinary forward check.
        require(decks.steps >= GRACE + 4 and decks.steps % 2 == 0, "Invalid research horizon")
        require(not options.get("audit_defence"), "TUNE reserved for the league")
        self.store, self.pool, self.decks = store, pool, decks
        self.end, self.width = decks.steps - 2, width
        self.initial, self.controls, self.actors = initial, controls, actors
        self.history, self.learner, self.seed, self.options = history, learner, seed, options
        self.update_lock = threading.Lock()
        self.spec = store.record(
            "research/protocol",
            dict(
                steps=decks.steps,
                width=width,
                grace=GRACE,
                interval=INTERVAL,
                initial=initial,
                controls=controls,
                actors=actors,
                seed=fingerprint(seed),
                options=fingerprint(options),
                history=fingerprint(history),
                registry=fingerprint(decks.registry),
            ),
        )

    def flow(self, branch):
        # The optimizer state is loaded from the student's checkpoint on each
        # update. Forward probes must read this branch's sample journal.
        learner = copy.copy(self.learner)
        learner.store = branch

        def update(parent, batches, signals, allowed, **kwargs):
            # Flow calls this in its executor. Keep CUDA allocations and the
            # process-wide PyTorch seed exclusive without blocking the actors.
            with self.update_lock:
                return learner(parent, batches, signals, allowed, **kwargs)

        return Flow(
            branch,
            self.pool,
            self.decks,
            self.initial,
            self.controls,
            self.actors,
            self.history,
            update,
            seed=self.seed,
            nomination="latest",
            **self.options,
        )

    async def train(self):
        require(not self.store.find("research/selection"), "Research already sealed")
        active = [Branch(self.store, "base")]
        next_block = 1
        for step in range(2, self.end + 1, 2):
            # Overlap slow simulations across branches in one bounded pool.
            # A failed or interrupted round must drain before the pool closes.
            pending = [b for b in active if not b.find(f"students/{step}")]
            if pending:
                print("research", [b.name for b in pending], "through", step, flush=True)
                await train_group([self.flow(b) for b in pending], through=step)
            if step % INTERVAL == 0 or step == self.end:
                mature = [active[0]]
                young = []
                for b in active[1:]:
                    (mature if step - b.find("origin")["step"] >= GRACE else young).append(b)
                if len(mature) > 1:
                    last = (
                        2 * ((self.decks.steps + 7) // 8) + 2
                        if step == self.end
                        else 2 * (step // INTERVAL)
                    )
                    winner = await screen(
                        self.store,
                        self.pool,
                        self.decks,
                        self.controls,
                        mature,
                        step,
                        list(range(next_block, last + 1)),
                        training_league=self.options.get("training_league", False),
                    )
                    next_block = last + 1
                    active = [winner, *young]
            if step + GRACE <= self.end:
                known = {tuple(checkpoint(b, step)["team"]) for b in active}
                for parent in active.copy():
                    if len(active) >= self.width:
                        break
                    proposal = alternative(parent, step)
                    team = tuple(checkpoint(parent, step)["team"][:4] + [proposal])
                    if proposal and team not in known:
                        active.append(fork(parent, step))
                        known.add(team)
            self.store.record(
                f"research/rounds/{step}",
                dict(
                    active=[b.name for b in active],
                    checkpoints=[fingerprint(checkpoint(b, step)) for b in active],
                    next_block=next_block,
                ),
            )
        require(len(active) == 1, "Unresolved research branches")
        best = active[0]
        row = checkpoint(best, self.end)
        return self.store.record(
            "research/selection",
            dict(
                spec=fingerprint(self.spec),
                name=best.name,
                version=self.end,
                checkpoint=fingerprint(row),
                team=panels.playing_team(row),
                last=fingerprint(self.store.find(f"research/rounds/{self.end}")),
            ),
        )

    def selected(self):
        selected = self.store.find("research/selection")
        require(
            selected
            and selected["version"] == self.end
            and selected["spec"] == fingerprint(self.spec),
            "Missing frozen research selection",
        )
        source = Branch(self.store, selected["name"])
        row = checkpoint(source, self.end)
        last = self.store.find(f"research/rounds/{self.end}")
        require(
            selected["checkpoint"] == fingerprint(row)
            and selected["team"] == panels.playing_team(row)
            and selected["last"] == fingerprint(last)
            and last["active"] == [source.name]
            and last["checkpoints"] == [selected["checkpoint"]],
            "Selection does not match the final research round",
        )
        return source, row

    async def confirm(self):
        source, row = self.selected()
        final = self.store.find("final")
        if not self.store.find("frozen"):
            require(final is None, "Missing frozen roster for completed final")
            copy_prefix(source, self.store, self.end)
        flow = self.flow(self.store)
        frozen = await flow.freeze()
        closed = self.store.find("closed")
        trial = panels.playing_team(row)
        flags = dict(attack=self.initial[:2] == trial[:2], defence=self.initial[2:] == trial[2:])
        require(
            closed == dict(version=self.end, checkpoint=fingerprint(row))
            and checkpoint(self.store, self.end) == row
            and frozen["version"] == self.end
            and frozen["trial"] == trial
            and frozen["initial"] == self.initial
            and frozen["roster"] == panels.roster(self.initial, trial, self.controls)
            and frozen["blocks"] == self.decks.blocks
            and frozen["diagnostic_sides"] == flags
            and frozen["diagnostic_only"] == all(flags.values())
            and frozen["checkpoint"] == fingerprint(row)
            and frozen["exclusions"] == fingerprint(self.store.find("exclusions")),
            "Different validation nominee",
        )
        if final is None:
            await panels.confirm(self.store, self.pool, self.decks, frozen, self.controls)
        return panels.verify_final(self.store, self.decks, self.initial, self.controls)
