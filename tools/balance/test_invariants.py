"""Operator edits must fail balance validation before a Rust build."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from compile import ROOT, compile_rules
from invariants import I32_MAX, I64_MAX, check_recovery
from validate import server_parameters, shared_parameters


class SharedInvariants(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tables = {}
        compile_rules(ROOT, "shared", snapshot=cls.tables)
        cls.params = cls.tables.pop("parameters")
        cls.max_level = len(cls.tables["levels"])

    def reject(self, key, *values):
        for value in values:
            with self.subTest(key=key, value=value), self.assertRaisesRegex(ValueError, key):
                shared_parameters(self.tables, {**self.params, key: value})

    def replace_one(self, key, i, *values):
        for value in values:
            row = self.params[key].copy()
            row[i] = value
            self.reject(key, row)

    def test_match_and_battle(self):
        self.reject("match_coins", 0, I32_MAX // self.max_level + 1)
        self.reject("destruction_percent", 0)
        self.reject("gold_reserve_divisor", 1, 2)
        self.reject("boosted_drop_multiplier", 0, 101)
        self.reject("pvp_duration", 0, I64_MAX // 1000 + 1)

    def test_store_and_truce(self):
        self.reject("wall_unlock_count", 65536)
        self.reject("legacy_trooper_training_coins", 0)
        self.reject("legacy_mercenary_purchase_cash", 0)
        self.reject("resource_price_fallback_cash", I32_MAX)
        self.reject("speedup_free_minutes", I32_MAX // 60)
        self.reject("defence_truce_seconds", 1, 3601)
        self.reject("revenge_window_ms", 0, 1, 3_600_001)
        self.reject("attack_cooldown_ms", 0)
        self.replace_one("truce_hours", -1, 0, I64_MAX // 3600 + 1)
        self.replace_one("truce_prices", 0, 0, I32_MAX)

    def test_recovery(self):
        self.reject("recovery_slots_per_factory", 65536)
        self.reject("recovery_slots_per_camp", 65536)
        self.reject("recovery_band_offset", I64_MAX)
        self.reject("legacy_recovery_rare_cash", 0)
        self.reject("legacy_recovery_factory_multiplier", 0)
        for key in self.params:
            if "recovery_" in key and key.endswith("_rate"):
                self.reject(key, 0, I32_MAX)

    def test_highest_recovery_price_rounds_up_the_last_partial_band(self):
        # Level 41 opens a fifth band. Historical rates need the same check.
        limit = (I32_MAX - 1) // 7
        terms = dict(self.params, recovery_band_size=10, recovery_band_offset=2)
        for key in ("recovery_mercenary_scout_rate", "legacy_recovery_skalov_rate"):
            check_recovery({**terms, key: limit}, 41)
            check_recovery({**terms, key: limit + 1}, 40)
            with self.assertRaisesRegex(ValueError, key):
                check_recovery({**terms, key: limit + 1}, 41)

    def test_league_and_crate(self):
        self.reject("league_top_rank", 0, 2**32 - 1)
        self.replace_one("league_zombies", 1, 2)
        self.replace_one(
            "league_banknotes", 2, I32_MAX - self.params["league_duplicate_skalov_cash"]
        )
        self.replace_one("league_rotation_a", 1, 2112)
        self.replace_one("league_rotation_b", 2, 2001)
        self.replace_one("league_small_cans", 0, I32_MAX)
        self.replace_one("league_full_cans", 4, I32_MAX)
        with self.assertRaisesRegex(ValueError, "league_small_cans.*league_full_cans"):
            mixed = [1] * len(self.params["league_small_cans"])
            shared_parameters(
                self.tables, dict(self.params, league_small_cans=mixed, league_full_cans=mixed)
            )
        for key in ("crate_coins", "crate_quantities"):
            self.replace_one(key, -1, 0, I32_MAX)

    def test_daily_mission_generation(self):
        self.reject("daily_required_goals", 0, 4)
        for key in (
            "daily_queue_limit",
            "daily_quick_turns",
            "daily_small_squads",
            "daily_cash_amount",
            "daily_ranked_amount",
        ):
            self.reject(key, 0)
        for key in (
            "daily_reward_coins",
            "daily_reward_fuel",
            "daily_reward_iron",
            "daily_material_amounts",
        ):
            self.replace_one(key, -1, 0)
        # An early goal that vanishes at the level cap cannot be the second choice.
        first = self.params["daily_min_level"]
        self.reject("daily_challenge_levels", [first, first + 1, first + 1, first + 1, first])
        self.replace_one("daily_higher", 0, 0)
        self.replace_one("daily_stars", -1, 0)

    def test_zero_target_only_before_unlock(self):
        # Guns unlock at the first band boundary. Moving that boundary one
        # level later would make the empty target eligible.
        goals = self.params["daily_destroy_levels"].copy()
        starts = self.params["daily_band_starts"].copy()
        goals[5] = starts[0]
        params = dict(self.params, daily_destroy_levels=goals, daily_guns=[0, 1, 1, 1, 1])
        shared_parameters(self.tables, params)
        starts[0] += 1
        with self.assertRaisesRegex(ValueError, r"daily_guns\[0\]"):
            shared_parameters(self.tables, dict(params, daily_band_starts=starts))


class ServerInvariants(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        snapshot = {}
        compile_rules(ROOT, "server", snapshot=snapshot)
        cls.params = snapshot["parameters"]

    def reject(self, key, *values):
        for value in values:
            with self.subTest(key=key, value=value), self.assertRaisesRegex(ValueError, key):
                server_parameters({**self.params, key: value})

    def test_auto_raid_and_honor(self):
        self.reject("honor_win_percent", [100, 80, 60, 40, 0], [100, 80, 60, 70, 50])
        self.reject("honor_star_weights", [1, 2, I32_MAX + 1])
        self.reject("auto_raid_after_bot_ms", self.params["auto_raid_after_human_ms"] - 1)
        self.reject(
            "auto_raid_bot_jitter_ms", -1, I64_MAX - self.params["auto_raid_after_bot_ms"] + 1
        )
        server_parameters(dict(self.params, auto_raid_bot_jitter_ms=0))
        self.reject("auto_raid_active_ms", 0)
        self.reject("auto_raid_stake_limit", 0, self.params["honor_max_stake"] + 1)
        self.reject("auto_raid_stake_percent", 0)
        self.reject("auto_raid_strength_threshold", 0)
        terms = dict(self.params, auto_raid_strength_threshold=100, auto_raid_stake_percent=40)
        with self.assertRaisesRegex(ValueError, "auto_raid_stake_limit"):
            server_parameters(dict(terms, auto_raid_stake_limit=40))
        server_parameters(dict(terms, auto_raid_stake_limit=41))

    def test_bot_generation(self):
        self.reject("bot_min_level", 4)
        self.reject("bot_max_level", 41)
        self.reject("bot_standard_per_tier", 6)
        self.reject("bot_player_layouts_per_tier", 5)
        self.reject("bot_style_cycle", [0, 1, 2, 4])
        self.reject("bot_signature_weight", [0] * 4, [I32_MAX // 7 + 1] * 4)
        self.reject("bot_other_troop_weight", I32_MAX // 7 + 1)
        self.reject("bot_gold_min_before_bonus", 0)
        self.reject("bot_gold_percent", 0)
        self.reject("bot_harvester_buffer", 0)
        self.reject("bot_hq_min_landing_distance", 0)
        self.reject("bot_resource_percent", [0] * 4, [10001] * 4)
        self.reject("bot_army_percent", [0] * 4)
        self.reject("bot_cannon_percent", [0] * 4)
        self.reject("bot_army_extra_percent_max", [101] * 4)
        self.reject("bot_buildings_extra_percent_max", 101)
        self.reject("bot_upgrade_budget_extra_max", 2**32 - 1)
        self.reject("bot_fence_min", min(self.params["bot_fence_max"]) + 1)
        server_parameters(dict(self.params, bot_standard_per_tier=5, bot_player_layouts_per_tier=0))


if __name__ == "__main__":
    unittest.main()
