#!/usr/bin/env python3
"""Run exactly one ignored Rust test and write its result as JSON.

Cargo exits with status 0 when a name selects no test. This script fails then,
so a renamed test cannot turn a scheduled job into an empty success.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import time
from pathlib import Path


COLOR = re.compile(r"\x1b\[[0-9;]*m")
RESULT = re.compile(r"^test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored;", re.MULTILINE)


def cargo_command(package: str, target: str | None, name: str, release: bool) -> list[str]:
    return [
        "cargo", "test", "--locked", *(["--release"] if release else []),
        "-p", package, *(["--test", target] if target else ["--lib"]),
        "--", "--ignored", "--exact", name, "--nocapture",
    ]


def evaluate(exit_status: int, output: str) -> tuple[str, str | None]:
    """Return the status and the reason when the run is not one passed test."""
    if exit_status != 0:
        return "failed", f"cargo exited with status {exit_status}"
    # The toolchain action turns Cargo colors on for every later step.
    results = [tuple(map(int, match)) for match in RESULT.findall(COLOR.sub("", output))]
    if results != [(1, 0, 0)]:
        return "failed", f"expected exactly one passed test, cargo reported {results}"
    return "passed", None


def run(command: list[str], repo: Path) -> tuple[int, str]:
    lines = []
    with subprocess.Popen(
        command, cwd=repo, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        text=True, encoding="utf-8", errors="replace",
    ) as process:
        for line in process.stdout:
            print(line, end="", flush=True)
            lines.append(line)
    return process.returncode, "".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("name", help="full path of the test, for example module::tests::name")
    parser.add_argument("--package", default="latexd")
    parser.add_argument("--test", help="integration test target; the default is the library")
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--report", type=Path, required=True)
    args = parser.parse_args()

    repo = Path(__file__).resolve().parents[1]
    command = cargo_command(args.package, args.test, args.name, args.release)
    report: dict[str, object] = {
        "schema_version": 1,
        "test": args.name,
        "command": command,
        "revision": subprocess.run(
            ["git", "rev-parse", "HEAD"], cwd=repo, capture_output=True, text=True, check=False
        ).stdout.strip() or None,
        # Holds the seed and the counts that reproduce a failure.
        "environment": {
            name: value for name, value in sorted(os.environ.items()) if name.startswith("LATEXD_")
        },
        "status": "running",
    }

    def write_report() -> None:
        args.report.parent.mkdir(parents=True, exist_ok=True)
        args.report.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")

    # A job that hits its time limit still leaves a report with its settings.
    write_report()
    print(json.dumps(report), flush=True)
    started = time.monotonic()
    exit_status, output = run(command, repo)
    status, reason = evaluate(exit_status, output)
    report.update(
        status=status,
        reason=reason,
        exit_status=exit_status,
        seconds_with_build=round(time.monotonic() - started, 1),
    )
    write_report()
    if reason:
        print(f"{args.name}: {reason}")
    return 0 if status == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
