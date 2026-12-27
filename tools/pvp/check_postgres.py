"""Run the ignored server tests on a disposable, socket-only PostgreSQL cluster."""

import argparse
import json
import os
import shutil
import signal
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def build_tests(env, *, debug):
    # Compile before starting PostgreSQL. The full search tests need an optimized build.
    command = [
        "cargo",
        "test",
        "--locked",
        "--jobs=1",
        "--manifest-path=server/Cargo.toml",
        "--bin=warzone-pvp",
        "--no-run",
        "--message-format=json-render-diagnostics",
    ]
    if not debug:
        command.append("--release")
    output = subprocess.check_output(command, cwd=ROOT, env=env, text=True)
    (executable,) = [
        event["executable"]
        for line in output.splitlines()
        if (event := json.loads(line))["reason"] == "compiler-artifact"
        and event["profile"]["test"]
        and event.get("executable")
    ]
    return executable


def main(*, debug):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PG", "WARZONE_"))}
    env.setdefault("CARGO_TARGET_DIR", str(ROOT / "target/server"))
    bindir = Path(subprocess.check_output(["pg_config", "--bindir"], env=env, text=True).strip())
    for program in ("initdb", "pg_ctl", "createdb"):
        if not (bindir / program).is_file():
            raise SystemExit(f"Install the PostgreSQL server tools. Missing {bindir / program}")
    executable = build_tests(env, debug=debug)
    cases = subprocess.check_output(
        [executable, "--ignored", "--list"], cwd=ROOT / "server", env=env, text=True
    )
    if ": test" not in cases:
        raise SystemExit("No database tests found")
    if not debug:
        for test in (
            "manual_attack_with_live_search_records_the_pinned_model",
            "spatial_search_records_both_assigned_revisions",
        ):
            if f"auto_raid::tests::{test}: test" not in cases:
                raise SystemExit(f"Optimized database suite is missing {test}")
    # Stay below the Unix socket path limit even with long checkout names.
    root = Path(tempfile.mkdtemp(prefix="warzone-pg-", dir="/tmp"))
    data = root / "data"
    control = [bindir / "pg_ctl", "-D", data, "-w"]
    try:
        subprocess.run(
            [
                bindir / "initdb",
                "-D",
                data,
                "--auth-local=trust",
                "--auth-host=reject",
                "--encoding=UTF8",
                "--locale=C",
            ],
            env=env,
            check=True,
            stdout=subprocess.DEVNULL,
        )
        with (data / "postgresql.conf").open("a") as config:
            config.write(
                f"\nlisten_addresses = ''\nunix_socket_directories = '{root}'\nport = 5432\n"
            )
        subprocess.run([*control, "start", "-l", root / "server.log"], env=env, check=True)
        subprocess.run(
            [bindir / "createdb", "-h", root, "-p", "5432", "warzone_test"], env=env, check=True
        )
        subprocess.run(
            [executable, "--ignored", "--test-threads=1"],
            cwd=ROOT / "server",
            env={**env, "WARZONE_DATABASE_URL": f"host={root} port=5432 dbname=warzone_test"},
            check=True,
        )
    finally:
        # If shutdown fails, leave the cluster intact for diagnosis.
        if (data / "postmaster.pid").exists():
            subprocess.run([*control, "stop", "-m", "fast"], env=env, check=True)
        shutil.rmtree(root)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--debug",
        action="store_true",
        help="Run the development suite without timed model searches",
    )
    args = parser.parse_args()

    # Let the cleanup block run when a build host stops this job.
    def terminate(signum, _frame):
        raise SystemExit(128 + signum)

    signal.signal(signal.SIGTERM, terminate)
    main(debug=args.debug)
