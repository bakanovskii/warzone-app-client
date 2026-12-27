#!/usr/bin/env python3
"""Run portable native checks sequentially, with one Cargo job."""

import argparse
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "build"))
from build import check_prepared
from prepare import ROOT, prepare

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument(
    "--release", action="store_true", help="Also build the native game and save-balance utility"
)
scope = parser.add_mutually_exclusive_group()
scope.add_argument(
    "--scripts-only", action="store_true", help="Check Python/web sources without IPA or Cargo"
)
scope.add_argument(
    "--postgres",
    action="store_true",
    help="Also run the optimized database tests on a disposable PostgreSQL cluster",
)
parser.add_argument(
    "--prepared", action="store_true", help="Verify and reuse prepared assets instead of importing"
)
args = parser.parse_args()
if not shutil.which("ruff") or not (ROOT / "web/node_modules/.bin/biome").is_file():
    parser.error(
        "Install development tools: pip install -r requirements-dev.txt; npm --prefix web ci"
    )
logs = ROOT / ".local/review"
logs.mkdir(parents=True, exist_ok=True)
env = {**os.environ, "CARGO_BUILD_JOBS": "1"}
checks = [
    ("identity-unit", [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tools/identity"]),
    ("maps-unit", [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tools/maps"]),
    ("locale-unit", [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tools/locales"]),
    ("balance-release", [sys.executable, "-B", "tools/balance/compile.py", "--check-release"]),
    ("events-release", [sys.executable, "-B", "tools/balance/events.py", "--check-release"]),
    ("ruff-lint", ["ruff", "check", "."]),
    ("ruff-format", ["ruff", "format", "--check", "."]),
    ("web-lint-format", ["npm", "--prefix", "web", "run", "check"]),
    ("web-tests", ["npm", "--prefix", "web", "test"]),
    (
        "balance-unit",
        [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tools/balance"],
    ),
    (
        "build-unit",
        [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tools/build"],
    ),
    (
        "pvp-unit",
        [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tools/pvp"],
    ),
    (
        "raid-self-play",
        [
            sys.executable,
            "-B",
            "-S",
            "-m",
            "unittest",
            "tools.ai.test_raid_continuations",
            "tools.ai.test_raid_command_budget",
            "tools.ai.test_raid_attack_stream",
            "tools.ai.test_raid_attack_preferences",
            "tools.ai.test_raid_flow_native.NativeTests.test_attack_contest_checks_actual_replies_and_separates_forced_visits",
            "tools.ai.test_raid_dense_sampling",
            "tools.ai.test_raid_vehicle",
            "tools.ai.test_raid_hyena.HyenaTests.test_skip_is_legal_and_does_not_change_the_prefix",
            "tools.ai.test_raid_hyena.HyenaTests.test_no_targets_on_old_rules_or_held_out_maps",
            "tools.ai.test_raid_hyena.HyenaTests.test_supplement_skips_kills_structures_and_repeated_choices",
            "tools.ai.test_raid_flow_native.NativeTests.test_hyena_trial_keeps_interventions_and_examples_out_of_validation",
            "tools.ai.test_raid_flow_native.NativeTests.test_deep_fork_and_probe",
            "tools.ai.test_raid_flow_native.NativeTests.test_planner_comparison_uses_no_teacher_or_external_actions",
            "tools.ai.test_raid_flow_native.NativeTests.test_planner_trial_cannot_use_held_out_cards_or_other_probes",
            "tools.ai.test_raid_flow_native.NativeTests.test_require_course_tracking_and_exact_prefix",
            "tools.ai.test_raid_flow_native.NativeTests.test_full_trace_can_follow_one_verified_teacher_offer",
            "tools.ai.test_raid_flow_native.NativeTests.test_full_trace_replays_only_declared_train_offers_with_native_provenance",
            "tools.ai.test_raid_flow.TestFlow.test_reanalysis_plans_on_immediate_parent_even_after_resume_and_odd_finale",
            "tools.ai.test_raid_flow.TestFlow.test_inherited_wins_observed_at_eight_without_consuming_the_transfer_queue",
            "tools.ai.test_raid_recovery.TestRecovery.test_off_phase_observation_keeps_the_next_delayed_veto",
            "tools.ai.test_raid_flow.TestState.test_paired_search_keeps_the_full_external_roster_at_each_depth",
            "tools.ai.test_raid_pool.TestRequest",
            "tools.ai.test_raid_pool.TestScheduling",
            "tools.ai.test_raid_recovery.TestRecovery.test_rescue_finishes_during_another_fork_and_full_traces_are_reused",
            "tools.ai.test_raid_recovery.TestRecovery.test_early_replay_cannot_promote_a_bad_suffix_or_an_ordinary_win",
            "tools.ai.test_raid_recovery.TestRecovery.test_two_required_interventions_use_pre_action_menus_and_whole_suffix",
            "tools.ai.test_raid_recovery.TestRecovery.test_waiting_challenge_is_retired_only_after_an_exact_free_win",
            "tools.ai.test_raid_recovery.TestRecovery.test_anchors_recheck_limits_on_current_heads_and_exclude_other_splits",
            "tools.ai.test_raid_recovery.TestRecovery.test_rechecked_sequence_uses_current_evidence_and_never_a_stale_suffix",
            "tools.ai.test_raid_recovery.TestRecovery.test_archived_retry_can_recover_at_a_different_reply_without_a_fresh_label",
            "tools.ai.test_raid_long_memory.LongMemory.test_no_old_targets_or_wrong_actor_after_restart",
            "tools.ai.test_raid_long_memory.LongMemory.test_rotation_keeps_sparse_targets_for_both_sides",
            "tools.ai.test_raid_long_memory.LongMemory.test_no_deferred_loss_in_generic_replay_even_when_difficult",
            "tools.ai.test_raid_long_memory.LongMemory.test_saturated_reviews_still_rotate_wins_within_six_slots",
            "tools.ai.test_raid_long_memory.LongMemory.test_recent_hold_keeps_its_attacker_and_cannot_replay_an_unresolved_game",
            "tools.ai.test_raid_continuation",
            "tools.ai.test_raid_series",
            "tools.ai.test_raid_flow.TestFlow.test_hole_after_checkpoint_stops_before_retraining_or_validation",
            "tools.ai.test_raid_outcomes",
            "tools.ai.test_raid_menu_search",
            "tools.ai.test_raid_guard_replay",
            "tools.ai.test_raid_flow.TestFlow.test_guard_replay_is_pinned_through_interrupt_and_resume",
            "tools.ai.test_raid_flow.TestFlow.test_capture_audit_cannot_switch_after_resume",
            "tools.ai.test_raid_flow.TestFlow.test_execution_audit_is_opt_in_for_both_guard_branches",
            "tools.ai.test_raid_flow.TestFlow.test_complete_menus_share_the_audit_budget_and_record_delayed_games",
            "tools.ai.test_raid_update_review",
            "tools.ai.test_raid_flow.TestFlow.test_verified_updates_are_optional_bound_and_resumable",
            "tools.ai.test_raid_defence_guard.GuardTests",
        ],
    ),
    (
        "web-http",
        [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tools/web"],
    ),
]
if args.prepared:
    check_prepared(ROOT / "assets/pack")
elif not args.scripts_only:
    prepare(ROOT / "warzone.ipa", ROOT / "assets/pack")
if not args.scripts_only:
    # Check standalone include! fragments and the shared build code as well.
    packages = ("client", "shared", "server")
    rust_sources = sorted(
        path
        for package in packages
        for directory in ("src", "tests", "examples")
        for path in (ROOT / package / directory).rglob("*.rs")
    )
    rust_sources.extend(ROOT / package / "build.rs" for package in packages)
    rust_sources.extend(sorted((ROOT / "tools/build").glob("*.rs")))
    # Build the API independently, so the workspace cannot enable the client's
    # optional UI dependencies for the server's copy of warzone-shared.
    server = ["--locked", "--target-dir", "target/server", "--manifest-path", "server/Cargo.toml"]
    checks += [
        ("config-inputs", [sys.executable, "-B", "tools/build/check_config_inputs.py"]),
        ("fmt", ["cargo", "fmt", "--all", "--", "--check"]),
        ("server-fmt", ["cargo", "fmt", "--manifest-path", "server/Cargo.toml", "--", "--check"]),
        (
            "fmt-sources",
            [
                "rustfmt",
                "--edition",
                "2024",
                "--config",
                "skip_children=true",
                "--check",
                *rust_sources,
            ],
        ),
        (
            "clippy",
            [
                "cargo",
                "clippy",
                "--locked",
                "--workspace",
                "--all-targets",
                "--message-format=json",
            ],
        ),
        # Cargo unifies the client's UI feature across the workspace. Check
        # shared tests separately with only the features used by the API.
        (
            "headless-clippy",
            [
                "cargo",
                "clippy",
                "--locked",
                "-p",
                "warzone-shared",
                "--no-default-features",
                "--all-targets",
                "--message-format=json",
            ],
        ),
        ("tests", ["cargo", "test", "--locked", "--workspace", "--lib", "--tests"]),
        ("server-clippy", ["cargo", "clippy", *server, "--all-targets", "--message-format=json"]),
        ("server-tests", ["cargo", "test", *server]),
    ]
if args.postgres:
    checks.append(("postgres", [sys.executable, "-B", "tools/pvp/check_postgres.py"]))
if args.release and not args.scripts_only:
    checks.append(
        (
            "release",
            [
                "cargo",
                "build",
                "--release",
                "--locked",
                "--bin",
                "warzone-app-client",
                "--example",
                "profile_banknotes",
            ],
        )
    )
results = []
for label, command in checks:
    start = time.monotonic()
    path = logs / ("final-" + label + ".log")
    with path.open("w") as stream:
        result = subprocess.run(command, cwd=ROOT, env=env, stdout=stream, stderr=subprocess.STDOUT)
    results.append(
        {
            "check": label,
            "exit_code": result.returncode,
            "seconds": round(time.monotonic() - start, 3),
        }
    )
    (logs / "check-results.json").write_text(json.dumps(results, indent=2) + "\n")
    print(label + (": passed" if result.returncode == 0 else ": FAILED; " + str(path)), flush=True)
    if result.returncode:
        print(path.read_text()[-3000:])
        raise SystemExit(result.returncode)
