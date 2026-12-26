"""Post-update TRAIN search. Keep the existing forward tests and branch journal."""

import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from tools.ai import raid_continuations
from tools.ai.raid_flow import defence_guard, plans, preservation
from tools.ai.raid_flow.store import Store, fingerprint
from tools.ai.test_raid_continuations import outcome, tree


class RefitTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.store = Store(temp.name)
        self.actor = ["opponent", "leaf"]
        self.core = ["new_policy", "new_value", "old_plan"]
        self.cards = [dict(split="train", family=f) for f in ("fresh", "dropped", "held")]
        self.panel = [dict(card=c, actor=self.actor) for c in self.cards]
        self.controls = [["first", "a"], ["second", "b"]]
        self.decks = SimpleNamespace(
            steps=4, get=self.deck, train={c["family"] for c in self.cards}
        )
        self.decks.train.update(c["family"] for i in (3, 4) for c in self.deck("train", i))
        self.free, self.win = outcome([0], 2), outcome([1], 0)
        self.after = dict(fresh=self.free, dropped=self.win, held=self.win)
        self.before = dict(self.after, dropped=self.free)
        self.source = dict(self.after)
        self.fit = dict(source="old_plan", output="refit", changed=True)
        self.feedback = dict(
            panel=self.store.put_json(self.panel),
            fresh=["fresh", "dropped", "held"],
            allowed=["fresh", "dropped", "held"],
            plan="old_plan",
            baseline=self.store.put_json(self.source),
            outcomes=self.store.put_json({k: dict(free=v) for k, v in self.source.items()}),
            preserve_wins=True,
            recovery_budget=1,
        )
        self.evidence = raid_continuations.extract("dropped", tree(1), 1)
        self.pairs = []
        self.forks = []
        self.forward_win = True

    def deck(self, split, block):
        self.assertEqual(split, "train")
        self.assertIn(block, (3, 4))
        return [dict(family=f"{block}/{j}", split=split) for j in range(3)]

    async def game(self, task, team):
        f = task["card"]["family"]
        self.assertEqual(task["card"]["split"], "train")
        if task.get("pair"):
            self.pairs.append((f, team))
            return [self.free, self.win if self.forward_win else self.free]
        self.assertEqual(team[:4], self.actor + self.core[:2])
        if task["mode"] == "fork":
            self.assertEqual(team[2:], self.core)
            self.forks.append(f)
            return dict(stock=self.before[f], **self.evidence)
        self.assertEqual(task["mode"], "match")
        return (self.after if team[4] == "refit" else self.before)[f]

    async def transfer(self, enabled=True):
        row = dict(
            version=2,
            team=["student", "leaf", *self.core],
            adam="unchanged",
            memory=self.store.put_json([]),
            safety=defence_guard.state(["incumbent", "v", "plan"]),
        )
        await plans.transfer(
            self.store,
            SimpleNamespace(run=self.game),
            row,
            self.feedback,
            self.decks,
            self.controls,
            refit_planner=enabled,
        )
        self.assertEqual(row["adam"], "unchanged")
        self.assertEqual(row["safety"]["defence"], ["incumbent", "v", "plan"])
        return row

    async def test_same_parent_plan_refits_updated_menus_with_one_forward_schedule(self):
        with patch.object(preservation, "direct_paths", return_value=(self.fit, "refit")) as fit:
            baseline = await self.transfer(False)
            self.assertNotIn("planner_refit", baseline)
            self.assertFalse(self.forks)
            row = await self.transfer()
            self.assertEqual(self.forks, ["dropped"])
            self.assertEqual(
                fit.await_args.args[3:], (self.core, self.before, self.evidence["labels"])
            )
            self.assertEqual(row["team"][4], "refit")
            report = row["planner_refit"]
            self.assertEqual(report["status"], "accepted")
            self.assertEqual(report["rescued"], ["dropped"])
            self.assertEqual(report["applied"], ["dropped"])
            self.assertEqual(report["reproduced"], ["dropped"])
            self.assertNotIn("next_pairs", row)
            self.assertEqual((report["saved"], report["lost"]), (1, 0))
            self.assertEqual(len(self.pairs), 12)
            self.assertEqual(self.store.find("planner-check/2/schedule")["after"][2], "refit")
            self.assertEqual(fingerprint(row), fingerprint(await self.transfer()))

    async def test_rejected_new_proposal_cannot_replace_the_original_branch_candidate(self):
        self.feedback["plan"] = "proposal"
        self.forward_win = False
        self.after["dropped"] = outcome([2], 0)
        with patch.object(preservation, "direct_paths", return_value=(self.fit, "refit")):
            row = await self.transfer()
        self.assertEqual(row["team"][2:], self.core)
        self.assertEqual(row["transfer"]["proposed"], "proposal")
        self.assertEqual(row["transfer"]["revision"]["transfer"]["proposed"], "refit")
        self.assertEqual(row["planner_refit"]["status"], "forward_rejected")
        self.assertEqual(row["planner_refit"]["applied"], ["dropped"])
        self.assertEqual(row["planner_refit"]["reproduced"], [])
        self.assertEqual(len(self.pairs), 12)

    async def test_no_refit_after_any_forward_result(self):
        self.feedback["plan"] = "refit"
        self.forward_win = False
        row = await self.transfer()
        self.assertEqual(row["planner_refit"]["status"], "forward_used")
        self.assertFalse(self.forks)
        self.assertEqual(len(self.pairs), 12)

    async def test_lost_win_veto_prevents_forward_and_branch_when_parent_had_no_proposal(self):
        self.after["held"] = self.free
        with patch.object(preservation, "direct_paths", return_value=(self.fit, "refit")):
            row = await self.transfer()
        self.assertNotIn("transfer", row)
        self.assertEqual(row["planner_refit"]["status"], "transfer_rejected")
        self.assertEqual(row["planner_refit"]["transfer"]["unsafe_wins"], ["held"])
        self.assertFalse(self.pairs)

    async def test_unavailable_offer_teaches_heads_only(self):
        self.evidence["labels"][0]["heads_only"] = True
        row = await self.transfer()
        self.assertEqual(row["planner_refit"]["status"], "no_targets")
        self.assertEqual(row["next_pairs"]["defence"], self.core)
        self.assertEqual(self.store.json(row["next_pairs"]["pairs"])[0]["family"], "dropped")
        self.assertFalse(self.pairs)
        self.assertNotIn("transfer", row)
        feedback = dict(direct=self.store.put_json([]))
        self.assertEqual(
            list(defence_guard.hints(self.store, row, feedback, {})), self.evidence["labels"]
        )
        row["team"][4] = "another"
        self.assertEqual(list(defence_guard.hints(self.store, row, feedback, {})), [])

    async def test_rejected_plan_keeps_its_verified_single_move_for_the_current_heads(self):
        self.forward_win = False
        with patch.object(preservation, "direct_paths", return_value=(self.fit, "refit")):
            row = await self.transfer()
        self.assertEqual(row["planner_refit"]["status"], "forward_rejected")
        self.assertEqual(row["planner_refit"]["reproduced"], ["dropped"])
        self.assertEqual(row["planner_refit"]["teaching_pairs"], 1)
        self.assertEqual(row["next_pairs"]["defence"], self.core)
        self.assertEqual(
            self.store.json(row["next_pairs"]["pairs"]),
            [raid_continuations.training_pair(self.evidence["labels"][0])],
        )

    async def test_reduced_damage_uses_only_unassisted_offers_and_old_wins_still_veto(self):
        labels = self.evidence["labels"]
        row = dict(labels[0], better_stars=1)
        self.evidence.update(
            labels=[row, dict(row, parent=1), dict(row, heads_only=True)], line=None
        )
        self.after["dropped"] = outcome([1], 1)

        async def fit(function, *args):
            self.assertIs(function, plans.propose)
            self.assertEqual(args, (self.store, "old_plan", [row]))
            return self.fit, "refit"

        with patch.object(plans.asyncio, "to_thread", side_effect=fit):
            result = await self.transfer()
        report = result["planner_refit"]
        self.assertEqual(report["status"], "transfer_rejected")
        self.assertEqual(report["stars_saved"], 1)
        self.assertEqual(report["rescued"], [])
        self.assertFalse(self.pairs)

    async def test_stale_data_wrong_split_and_disabled_preservation_fail_closed(self):
        self.evidence["labels"][0]["stock_digest"] = "a" * 64
        with self.assertRaisesRegex(ValueError, "Unbound planner refit target"):
            await self.transfer()
        self.decks.train.remove("dropped")
        with self.assertRaisesRegex(ValueError, "Unknown refit family"):
            await self.transfer()
        self.feedback["preserve_wins"] = False
        with self.assertRaisesRegex(ValueError, "requires guarded recovery"):
            await self.transfer()


if __name__ == "__main__":
    unittest.main()
