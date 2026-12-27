"""Semantic checks for resolved balance parameters, independent of the YAML reader."""

I32_MAX = 2**31 - 1
I64_MAX = 2**63 - 1
TRUCES = tuple(str(i) for i in range(4579, 4583))


def _bound(key, value, low, high=I64_MAX):
    if type(value) is not int or not low <= value <= high:
        raise ValueError(f"{key} must be in {low}..{high}, got {value!r}")


def _bounds(params, key, low, high=I64_MAX):
    for i, value in enumerate(params[key]):
        _bound(f"{key}[{i}]", value, low, high)


def check_recovery(params, max_level):
    """Keep the price on the highest level within the signed wallet limit."""
    _bound("recovery_band_size", params["recovery_band_size"], 1, 2**32 - 1)
    _bound("recovery_band_offset", params["recovery_band_offset"], 0)
    size = params["recovery_band_size"]
    bands = (max_level + size - 1) // size + params["recovery_band_offset"]
    if bands >= I32_MAX:
        raise ValueError("recovery_band_offset leaves no room for a positive rate")
    max_rate = (I32_MAX - 1) // bands
    _bound("recovery_window_seconds", params["recovery_window_seconds"], 1, I32_MAX)
    _bound("recovery_training_percent", params["recovery_training_percent"], 1, 100)
    for key in ("legacy_recovery_rare_cash", "legacy_recovery_factory_multiplier"):
        _bound(key, params[key], 1)
    for unit in ("zombie", "scout_zombie", "skalov", "mercenary_trooper", "mercenary_scout"):
        rate = f"recovery_{unit}_rate"
        seconds = f"recovery_{unit}_seconds"
        _bound(rate, params[rate], 1, max_rate)
        _bound(seconds, params[seconds], 1, I32_MAX)
        if not unit.startswith("mercenary_"):
            _bound("legacy_" + rate, params["legacy_" + rate], 1, max_rate)


def _league(params):
    _bound("league_top_rank", params["league_top_rank"], 1, 2**32 - 2)
    _bounds(params, "league_zombies", 0, 1)
    for key in ("league_rotation_a", "league_rotation_b"):
        for i, unit in enumerate(params[key]):
            if unit not in (0, 2100, 2113):
                raise ValueError(f"{key}[{i}] must be empty, Skalov or a scout zombie")
    for i, notes in enumerate(params["league_banknotes"]):
        if notes + params["league_duplicate_skalov_cash"] >= I32_MAX:
            raise ValueError(f"league_banknotes[{i}] + league_duplicate_skalov_cash exceeds wallet")
        small, full = params["league_small_cans"][i], params["league_full_cans"][i]
        if small and full or small + full >= I32_MAX:
            raise ValueError(
                f"invalid league_small_cans[{i}] and league_full_cans[{i}] combination"
            )


# The indices in each *_levels array follow Goal::available in campaign/daily.rs.
DAILY_GROUPS = {
    "battle": "stars wins raids fuel iron perfect",
    "destroy": "hq factory academy wells mines guns cannons tank hyena sniper scout trooper",
    "challenge": "foot safe quick small higher",
}


def _daily(params, max_level):
    _bound("daily_required_goals", params["daily_required_goals"], 1, len(DAILY_GROUPS))
    for key in (
        "daily_queue_limit",
        "daily_quick_turns",
        "daily_small_squads",
        "daily_cash_amount",
        "daily_ranked_amount",
    ):
        _bound(key, params[key], 1)
    for key in (
        "daily_reward_coins",
        "daily_reward_fuel",
        "daily_reward_iron",
        "daily_material_amounts",
    ):
        _bounds(params, key, 1)
    first = params["daily_min_level"]
    ends = [start - 1 for start in params["daily_band_starts"]] + [max_level]
    for group, names in DAILY_GROUPS.items():
        key = f"daily_{group}_levels"
        goals = dict(zip(names.split(), params[key], strict=True))
        # Exclude yesterday's goal. Higher disappears near the level cap.
        if sum(level <= first for goal, level in goals.items() if goal != "higher") < 2:
            raise ValueError(f"{key} needs two permanent goals by daily_min_level")
        for goal, level in goals.items():
            target = f"daily_{goal}"
            for i, highest in enumerate(ends):
                if highest >= first and (highest >= level or goal == "higher"):
                    _bound(f"{target}[{i}]", params[target][i], 1)


def check_shared(params, *, max_level):
    """Validate cross-field rules after the compiler checks types and array lengths."""
    for key in ("recovery_slots_per_camp", "recovery_slots_per_factory", "wall_unlock_count"):
        _bound(key, params[key], 1, 65535)
    for key in (
        "legacy_mercenary_purchase_cash",
        "legacy_trooper_training_coins",
        "attack_cooldown_ms",
    ):
        _bound(key, params[key], 1)
    _bound("resource_price_fallback_cash", params["resource_price_fallback_cash"], 0, I32_MAX - 1)
    _bound("speedup_free_minutes", params["speedup_free_minutes"], 0, I32_MAX // 60 - 1)
    # match_price validates the level before applying the level step.
    _bound("match_coins", params["match_coins"], 1, I32_MAX // max_level)
    _bound("destruction_percent", params["destruction_percent"], 1, 100)
    _bound("gold_reserve_divisor", params["gold_reserve_divisor"], 3)
    _bound("boosted_drop_multiplier", params["boosted_drop_multiplier"], 1, 100)
    _bound("pvp_duration", params["pvp_duration"], 1, I64_MAX // 1000)
    for key, hour in (("defence_truce_seconds", 3600), ("revenge_window_ms", 3_600_000)):
        if params[key] <= 0 or params[key] % hour:
            raise ValueError(f"{key} must be a positive whole number of hours")
    _bounds(params, "truce_hours", 1, I64_MAX // 3600)
    for key in ("truce_prices", "crate_quantities", "crate_coins"):
        _bounds(params, key, 1, I32_MAX - 1)
    check_recovery(params, max_level)
    _league(params)
    _daily(params, max_level)


def check_server(params):
    """Mirror the raid settlement and deterministic opponent generator limits."""
    _bounds(params, "honor_star_weights", 1, I32_MAX)
    wins = params["honor_win_percent"]
    if wins[-1] <= 0 or wins != sorted(wins, reverse=True):
        raise ValueError("honor_win_percent must be positive and non-increasing")
    _bound("auto_raid_active_ms", params["auto_raid_active_ms"], 1)
    if params["auto_raid_after_bot_ms"] < params["auto_raid_after_human_ms"]:
        raise ValueError("auto_raid_after_bot_ms must be at least auto_raid_after_human_ms")
    # Both the longest lookback and the inclusive jitter modulus must fit bigint.
    _bound(
        "auto_raid_bot_jitter_ms",
        params["auto_raid_bot_jitter_ms"],
        0,
        I64_MAX - max(1, params["auto_raid_after_bot_ms"]),
    )
    limit = params["auto_raid_stake_limit"]
    percent = params["auto_raid_stake_percent"]
    threshold = params["auto_raid_strength_threshold"]
    _bound("auto_raid_stake_limit", limit, 1, params["honor_max_stake"])
    _bound("auto_raid_stake_percent", percent, 1, 100)
    _bound("auto_raid_strength_threshold", threshold, 1)
    if limit * 100 <= threshold * percent:
        raise ValueError(
            "auto_raid_stake_limit must exceed the stake at auto_raid_strength_threshold"
        )

    # Four difficulty tiers share twenty slots per level in the bot pool.
    _bound("bot_min_level", params["bot_min_level"], 5, 40)
    _bound("bot_max_level", params["bot_max_level"], params["bot_min_level"], 40)
    if 4 * (params["bot_standard_per_tier"] + params["bot_player_layouts_per_tier"]) > 20:
        raise ValueError("bot_standard_per_tier + bot_player_layouts_per_tier exceeds five")
    for key in (
        "bot_gold_min_before_bonus",
        "bot_gold_percent",
        "bot_harvester_buffer",
        "bot_hq_min_landing_distance",
    ):
        _bound(key, params[key], 1)
    _bound("bot_upgrade_budget_extra_max", params["bot_upgrade_budget_extra_max"], 0, 2**32 - 2)
    _bound("bot_buildings_extra_percent_max", params["bot_buildings_extra_percent_max"], 0, 100)
    _bound("bot_other_troop_weight", params["bot_other_troop_weight"], 1, I32_MAX // 7)
    _bounds(params, "bot_signature_weight", 1, I32_MAX // 7)
    _bounds(params, "bot_style_cycle", 0, 3)
    _bounds(params, "bot_resource_percent", 1, 10000)
    _bounds(params, "bot_army_extra_percent_max", 0, 100)
    _bounds(params, "bot_army_percent", 1, 100)
    _bounds(params, "bot_cannon_percent", 1, 100)
    if params["bot_fence_min"] > min(params["bot_fence_max"]):
        raise ValueError("bot_fence_min exceeds bot_fence_max for at least one tier")
