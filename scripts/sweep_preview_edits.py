#!/usr/bin/env python3
"""Drive one preview daemon through a fixed edit list and record its cost.

The document and the edits are synthetic and built in this file, so two runs of
the same revision do the same work. The sweep reports numbers and applies no
time, memory or cache limit. It fails only when the daemon stops, an edit times
out, a build result differs from the planned one, or a build has no trace.
"""

from __future__ import annotations

import argparse
import dataclasses
import hashlib
import json
import math
import os
import platform
import shutil
import socket
import statistics
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path


SCHEMA_VERSION = 1
SECTIONS = 12
ROUNDS = 4
POLL_SECONDS = 0.005
SETTLE_SECONDS = 0.1
WORDS = ("alpha", "bravo", "charm", "delta", "ember", "fable", "globe", "hotel")
FILLER = (
    "The preview keeps every finished page and paints only what an edit has changed. "
    "A long paragraph gives the line breaker enough words to move a break by one line. "
    "Later sections depend on earlier counters, labels and page numbers. "
)
# Copied from the build trace. A counter that is null was not measured.
WORK_COUNTERS = (
    "vm_executions",
    "dispatched_tokens",
    "skipped_execution_tokens",
    "session_prefix_restores",
    "restored_prefix_source_bytes",
    "semantic_passes",
    "emitted_render_events",
    "output_pages",
    "reused_output_pages",
)
COMPARED_METRICS = (
    ("edits", "wall_ms", "p50"),
    ("edits", "wall_ms", "p95"),
    ("edits", "compile_ms", "p50"),
    ("edits", "compile_ms", "p95"),
    ("work", "vm_executions"),
    ("work", "dispatched_tokens"),
    ("work", "skipped_execution_tokens"),
    ("work", "session_prefix_restores"),
    ("work", "reused_output_pages"),
    ("resident_bytes", "last"),
    ("resident_bytes", "peak"),
    ("disk_bytes", "last"),
    ("disk_bytes", "max"),
    ("raster_cache_bytes", "max"),
)


class SweepError(RuntimeError):
    pass


@dataclasses.dataclass(frozen=True)
class Document:
    words: tuple[int, ...] = (0,) * SECTIONS
    long_sections: frozenset[int] = frozenset()
    comment_lines: int = 0
    inline_digit: int = 1
    display_digit: int = 1
    macro_word: int = 0
    included_word: int = 0
    label: str = "last"
    extra_section: bool = False
    error: bool = False

    def with_word(self, section: int) -> Document:
        words = list(self.words)
        words[section] = (words[section] + 1) % len(WORDS)
        return dataclasses.replace(self, words=tuple(words))

    def files(self) -> dict[str, str]:
        body = []
        for section, word in enumerate(self.words):
            label = self.label if section == SECTIONS - 1 else f"s{section}"
            body.append(f"\\section{{Part {section + 1}}}\\label{{{label}}}")
            if section == SECTIONS // 2 and self.error:
                body.append("\\errmessage{planned failure}")
            extra = " An added sentence moves the lines below." if section in self.long_sections else ""
            body.append(f"Marker {WORDS[word]}. {FILLER}{extra}\n")
            if section == 1 and self.comment_lines:
                body.append("\n".join(["% Only source positions move."] * self.comment_lines))
            body.append(
                f"See section \\ref{{{self.label}}} on page \\pageref{{{self.label}}}. "
                f"The \\word{{}} has $x_{{{section}}}^2+y^{self.inline_digit}$. {FILLER * 2}\n"
            )
            if section % 3 == 0:
                body.append(f"\\[\\frac{{a_{{{section}}}+{self.display_digit}}}{{b}}=\\sqrt{{c}}\\]")
            if section % 4 == 1:
                body.append(
                    "\\begin{itemize}\\item First item.\\item Second item.\\end{itemize}\n"
                    "\\begin{tabular}{lr}Name & Size\\\\ One & 1\\\\ Two & 2\\end{tabular}\n"
                )
            body.append(FILLER * 3 + "\n")
            if section == SECTIONS // 2:
                body.append("\\input{part.tex}")
                if self.extra_section:
                    body.append(f"\\section{{Added part}}\n{FILLER * 6}\n")
        return {
            "main.tex": "\\documentclass{article}\n\\input{defs.sty}\n\\begin{document}\n"
            + "\n".join(body)
            + "\n\\end{document}\n",
            "defs.sty": f"\\newcommand{{\\word}}{{{WORDS[self.macro_word]}}}\n",
            "part.tex": f"Included {WORDS[self.included_word]}. {FILLER * 2}\n",
        }


@dataclasses.dataclass(frozen=True)
class Edit:
    round: int
    kind: str
    document: Document


def plan_edits(initial: Document) -> list[Edit]:
    """Return the fixed list: the same kinds in every round, at moving places."""
    edits: list[Edit] = []

    def current() -> Document:
        return edits[-1].document if edits else initial

    def change(kind: str, *, word_in: int | None = None, **fields: object) -> None:
        document = current() if word_in is None else current().with_word(word_in)
        edits.append(Edit(number, kind, dataclasses.replace(document, **fields)))

    for number in range(1, ROUNDS + 1):
        odd = number % 2
        middle = SECTIONS // 2 - 1 + odd
        change("early_word", word_in=odd)
        change("middle_word", word_in=middle)
        change("late_word", word_in=SECTIONS - 1 - odd)
        change("comment_insert", comment_lines=number)
        change("inline_math", inline_digit=number + 1)
        change("display_math", display_digit=number + 1)
        change("preamble_macro", macro_word=number)
        change("included_file", included_word=number)
        change("sentence_insert", long_sections=frozenset({middle}))
        change("label_rename", label="tail" if odd else "last")
        change("section_insert", extra_section=True)
        change("planned_error", error=True)
        # The daemon skips a save that restores the last good input, so the
        # repair also changes a word.
        change("repair", word_in=middle, error=False)
        change("section_delete", extra_section=False)
        change("sentence_delete", long_sections=frozenset())
        change("comment_delete", comment_lines=0)
    return edits


def workload_sha256(initial: Document, edits: list[Edit]) -> str:
    content = [initial.files(), *([edit.kind, edit.document.files()] for edit in edits)]
    return hashlib.sha256(json.dumps(content, sort_keys=True).encode()).hexdigest()


def directory_bytes(root: Path) -> int:
    total = 0
    for directory, _, names in os.walk(root):
        for name in names:
            try:
                total += os.lstat(os.path.join(directory, name)).st_size
            except FileNotFoundError:
                pass  # The daemon may still remove an old revision.
    return total


def resident_bytes(pid: int) -> dict[str, int | None]:
    values: dict[str, int | None] = {"current": None, "peak": None}
    try:
        status = Path(f"/proc/{pid}/status").read_text(encoding="utf-8")
    except OSError:
        return values
    for line in status.splitlines():
        for field, key in (("VmRSS:", "current"), ("VmHWM:", "peak")):
            if line.startswith(field):
                values[key] = int(line.split()[1]) * 1024
    return values


class Daemon:
    def __init__(self, binary: Path, workspace: Path, timeout: float) -> None:
        self.workspace = workspace
        self.root = workspace / "project"
        self.timeout = timeout
        self.log = workspace / "daemon.log"
        # Loopback requests must not follow the proxy settings of the machine.
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            address = f"127.0.0.1:{probe.getsockname()[1]}"
        self.url = f"http://{address}"
        environment = {
            name: value for name, value in os.environ.items() if not name.startswith("LATEXD_")
        }
        with self.log.open("wb") as log:
            self.process = subprocess.Popen(
                [str(binary), "serve", "--root", str(self.root), "--bind", address,
                 "--compiler-bin", "internal"],
                stdout=log,
                stderr=subprocess.STDOUT,
                env=environment,
            )

    def stop(self) -> None:
        self.process.terminate()
        try:
            self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()

    def get(self, path: str) -> bytes:
        with self.opener.open(self.url + path, timeout=self.timeout) as response:
            return response.read()

    def write(self, files: dict[str, str]) -> None:
        # A rename from outside the project gives the watcher one event per file.
        for name, content in files.items():
            temporary = self.workspace / f"{name}.next"
            temporary.write_text(content, encoding="utf-8")
            os.replace(temporary, self.root / name)

    def wait_for_build(self, previous: int, succeeds: bool) -> dict[str, object]:
        """Return the state after a build newer than previous reached its result."""
        deadline = time.monotonic() + self.timeout
        while True:
            if self.process.poll() is not None:
                raise SweepError(f"the daemon stopped with status {self.process.returncode}")
            try:
                state = json.loads(self.get("/api/state"))
            except (ConnectionError, urllib.error.URLError):
                state = None  # The listener opens shortly after the start.
            if state and state["current_rev"] > previous and not state["building"]:
                applied = state["last_applied_rev"] == state["current_rev"]
                failed = state["last_build_succeeded"] is False
                if applied if succeeds else failed:
                    return state
                if applied or (failed and state["diagnostics"]):
                    raise SweepError(
                        f"revision {state['current_rev']} "
                        f"{'succeeded' if applied else 'failed'}: {state['diagnostics']}"
                    )
            if time.monotonic() > deadline:
                raise SweepError(f"no build result within {self.timeout:g} s: {state}")
            time.sleep(POLL_SECONDS)


def observe(daemon: Daemon, state: dict[str, object], known_pages: set[str]) -> dict[str, object]:
    """Read the counters of a finished build, then request one page as a viewer does."""
    revision = state["current_rev"]
    build_root = daemon.root / ".latexd" / "build"
    metadata = build_root / f"rev-{revision}" / "build-meta.json"
    trace = json.loads(metadata.read_bytes())["trace"] if metadata.is_file() else None
    raster_ms = None
    succeeded = state["last_applied_rev"] == revision
    if succeeded and trace is None:
        raise SweepError(f"revision {revision} succeeded without a build trace")
    if succeeded and state["page_ids"]:
        page = next((page for page in state["page_ids"] if page not in known_pages),
                    state["page_ids"][0])
        started = time.perf_counter()
        daemon.get(f"/artifacts/rev/{revision}/page-raster/{page}.png")
        raster_ms = (time.perf_counter() - started) * 1000
    time.sleep(SETTLE_SECONDS)  # Old revisions are removed after the commit.
    renderer = json.loads(daemon.get("/api/debug/renderer-session"))
    return {
        "compile_ms": trace["total_us"] / 1000 if trace else None,
        "raster_ms": round(raster_ms, 3) if raster_ms is not None else None,
        "phases_us": trace["phases_us"] if trace else None,
        "work": {name: trace.get(name) for name in WORK_COUNTERS} if trace else None,
        "checkpoint_fallback": trace.get("checkpoint_fallback") if trace else None,
        "resident_bytes": resident_bytes(daemon.process.pid),
        "disk_bytes": directory_bytes(daemon.root / ".latexd"),
        "retained_revisions": sum(1 for path in build_root.glob("rev-*") if path.is_dir()),
        "raster_cache": {
            **{name: renderer["full_page_raster"][name]
               for name in ("entries", "bytes", "hits", "misses", "evictions")},
            "tile_bytes": renderer["tile_cache_bytes"],
        },
    }


def percentile(values: list[float], fraction: float) -> float:
    return sorted(values)[max(0, math.ceil(fraction * len(values)) - 1)]


def distribution(values: list[float]) -> dict[str, float] | None:
    if not values:
        return None
    return {
        "p50": round(statistics.median(values), 3),
        "p95": round(percentile(values, 0.95), 3),
        "max": round(max(values), 3),
    }


def summarize(revisions: list[dict[str, object]]) -> dict[str, object]:
    first, edits = revisions[0], revisions[1:]
    built = [row for row in edits if row["succeeded"]]

    def times(rows: list[dict[str, object]]) -> dict[str, object]:
        return {
            "count": len(rows),
            "wall_ms": distribution([row["wall_ms"] for row in rows]),
            "compile_ms": distribution([row["compile_ms"] for row in rows]),
        }

    def total(name: str) -> int | None:
        measured = [row["work"][name] for row in built if row["work"][name] is not None]
        return sum(measured) if measured else None

    residents = [row["resident_bytes"]["current"] for row in revisions]
    peaks = [row["resident_bytes"]["peak"] for row in revisions]
    known = None not in residents and None not in peaks
    disk = [row["disk_bytes"] for row in revisions]
    raster = [row["raster_cache"]["bytes"] + row["raster_cache"]["tile_bytes"] for row in revisions]
    rounds = []
    for number in sorted({row["round"] for row in edits}):
        rows = [row for row in edits if row["round"] == number]
        rounds.append({
            "round": number,
            "compile_ms": distribution([row["compile_ms"] for row in rows if row["succeeded"]]),
            "resident_bytes": rows[-1]["resident_bytes"]["current"],
            "disk_bytes": rows[-1]["disk_bytes"],
        })
    return {
        "first_build": {"wall_ms": first["wall_ms"], "compile_ms": first["compile_ms"]},
        "edits": times(built),
        "planned_failures": len(edits) - len(built),
        "kinds": {
            kind: times([row for row in built if row["kind"] == kind])
            for kind in dict.fromkeys(row["kind"] for row in built)
        },
        # The same edits repeat in every round, so growth here is drift.
        "rounds": rounds,
        "work": {name: total(name) for name in WORK_COUNTERS},
        "unmeasured_skip_counts": sum(
            row["work"]["skipped_execution_tokens"] is None for row in built
        ),
        "resident_bytes": {
            "first": residents[0], "last": residents[-1], "peak": max(peaks) if known else None,
        },
        "disk_bytes": {"first": disk[0], "last": disk[-1], "max": max(disk)},
        "raster_cache_bytes": {"last": raster[-1], "max": max(raster)},
    }


def read_previous(path: Path | None) -> object:
    """Return the earlier report, None without one, or the text of a damaged file."""
    if path is None or not path.is_file():
        return None
    text = path.read_text(encoding="utf-8", errors="replace")
    try:
        return json.loads(text)
    except ValueError:
        return text


def compare(previous: object, report: dict[str, object]) -> dict[str, object]:
    """Compare with an earlier report. A damaged one must not cost the new report."""
    if previous is None:
        return {"status": "no_previous_report"}
    if not isinstance(previous, dict):
        return {"status": "unreadable_previous_report"}
    result: dict[str, object] = {"previous_revision": previous.get("latexd_revision")}
    if previous.get("schema_version") != report["schema_version"]:
        return {"status": "schema_changed", **result}
    if previous.get("workload_sha256") != report["workload_sha256"]:
        return {"status": "workload_changed", **result}
    metrics = {}
    for path in COMPARED_METRICS:
        values = []
        for source in (previous, report):
            value = source.get("summary")
            for key in path:
                # An earlier report may lack a metric that was added later.
                value = value.get(key) if isinstance(value, dict) else None
            values.append(value)
        before, after = values
        metrics[".".join(path)] = {
            "previous": before,
            "current": after,
            "ratio": round(after / before, 4) if before and after is not None else None,
        }
    return {
        "status": "compared",
        "same_machine_kind": previous.get("machine") == report["machine"],
        **result,
        "metrics": metrics,
    }


def machine() -> dict[str, object]:
    model = platform.processor() or "unknown"
    cpuinfo = Path("/proc/cpuinfo")
    if cpuinfo.is_file():
        for line in cpuinfo.read_text(encoding="utf-8", errors="replace").splitlines():
            if line.startswith("model name") and ":" in line:
                model = line.split(":", 1)[1].strip()
                break
    return {"system": platform.system(), "cpu_model": model, "cpu_count": os.cpu_count()}


def run_sweep(
    binary: Path, workspace: Path, initial: Document, edits: list[Edit], timeout: float
) -> list[dict[str, object]]:
    daemon_root = workspace / "project"
    daemon_root.mkdir()
    files = initial.files()
    for name, content in files.items():
        (daemon_root / name).write_text(content, encoding="utf-8")
    revisions: list[dict[str, object]] = []
    daemon = Daemon(binary, workspace, timeout)
    try:
        revision = 0
        known_pages: set[str] = set()
        for step, edit in enumerate([Edit(0, "first_build", initial), *edits]):
            target = edit.document.files()
            changed = {name: text for name, text in target.items() if files[name] != text}
            files = target
            started = time.perf_counter()
            daemon.write(changed)
            try:
                state = daemon.wait_for_build(revision, not edit.document.error)
            except SweepError as error:
                raise SweepError(f"step {step} ({edit.kind}): {error}") from None
            wall_ms = (time.perf_counter() - started) * 1000
            succeeded = state["last_applied_rev"] == state["current_rev"]
            if succeeded:
                consumed = {row["file"]: row["content"] for row in state["source_snapshot"]}
                stale = [name for name, text in target.items() if consumed.get(name) != text]
                if stale:
                    raise SweepError(f"step {step} ({edit.kind}) committed older text of {stale}")
            revisions.append({
                "step": step,
                "round": edit.round,
                "kind": edit.kind,
                "revision": state["current_rev"],
                "succeeded": succeeded,
                "wall_ms": round(wall_ms, 3),
                "pages": len(state["page_ids"]) if succeeded else None,
                **observe(daemon, state, known_pages),
            })
            revision = state["current_rev"]
            known_pages = set(state["page_ids"])
    except (SweepError, OSError) as error:
        tail = daemon.log.read_text(encoding="utf-8", errors="replace").splitlines()[-20:]
        raise SweepError("\n".join([str(error), "last daemon log lines:", *tail])) from error
    finally:
        daemon.stop()
    return revisions


def render_markdown(report: dict[str, object]) -> str:
    def mebibytes(value: int | None) -> str:
        return "n/a" if value is None else f"{value / 2**20:.1f} MiB"

    def cell(value: object) -> str:
        return "n/a" if value is None else str(value)

    summary = report["summary"]
    lines = [
        "# Preview edit sweep",
        "",
        f"One daemon, {summary['edits']['count']} successful edits and "
        f"{summary['planned_failures']} planned failures on a synthetic document. "
        "The numbers are a report and no limit applies.",
        "",
        "| Edit | Count | Compile p50 | Compile p95 | Edit to commit p50 |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    for kind, row in [("all", summary["edits"]), *summary["kinds"].items()]:
        lines.append(
            f"| {kind} | {row['count']} | {row['compile_ms']['p50']} ms | "
            f"{row['compile_ms']['p95']} ms | {row['wall_ms']['p50']} ms |"
        )
    lines += ["", "| Round | Compile p50 | Resident memory | `.latexd` size |",
              "| ---: | ---: | ---: | ---: |"]
    for row in summary["rounds"]:
        lines.append(
            f"| {row['round']} | {row['compile_ms']['p50']} ms | "
            f"{mebibytes(row['resident_bytes'])} | {mebibytes(row['disk_bytes'])} |"
        )
    comparison = report["comparison"]
    lines += ["", f"Previous report: {comparison['status']}."]
    if comparison["status"] == "compared":
        lines += ["", "| Metric | Previous | Current | Ratio |", "| --- | ---: | ---: | ---: |"]
        for name, row in comparison["metrics"].items():
            lines.append(
                f"| {name} | {cell(row['previous'])} | {cell(row['current'])} | {cell(row['ratio'])} |"
            )
        if not comparison["same_machine_kind"]:
            lines += ["", "The processor differs from the previous run. "
                      "Compare the work counters, not the times."]
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/release/latexd"))
    parser.add_argument("--output", type=Path, default=Path("target/preview-edit-sweep.json"))
    parser.add_argument("--previous", type=Path, help="an earlier report to compare with")
    parser.add_argument("--summary", type=Path, help="append a Markdown summary to this file")
    parser.add_argument("--timeout", type=float, default=60.0, help="seconds for each build")
    args = parser.parse_args()
    if shutil.which(str(args.binary.resolve())) is None:
        parser.error(f"daemon executable not found: {args.binary}")

    previous = read_previous(args.previous)
    initial = Document()
    edits = plan_edits(initial)
    with tempfile.TemporaryDirectory(prefix="latexd-edit-sweep-") as workspace:
        revisions = run_sweep(
            args.binary.resolve(), Path(workspace), initial, edits, args.timeout
        )
    revision = subprocess.run(
        ["git", "rev-parse", "HEAD"],
        cwd=Path(__file__).resolve().parent, capture_output=True, text=True, check=False,
    ).stdout.strip()
    report: dict[str, object] = {
        "schema_version": SCHEMA_VERSION,
        "latexd_revision": revision or None,
        "binary_sha256": hashlib.sha256(args.binary.read_bytes()).hexdigest(),
        "workload_sha256": workload_sha256(initial, edits),
        "machine": machine(),
        "scope": {
            "wall_ms": "file write to the first state poll with the finished build; "
            "includes the watcher and the 30 ms debounce of the daemon, not the browser",
            "compile_ms": "total_us of the build trace",
            "raster": "one full-page request per revision with the mock tile renderer",
            "poll_ms": POLL_SECONDS * 1000,
            "limits": "none",
        },
        "summary": summarize(revisions),
        "revisions": revisions,
    }
    report["comparison"] = compare(previous, report)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    markdown = render_markdown(report)
    print(markdown)
    if args.summary is not None:
        with args.summary.open("a", encoding="utf-8") as handle:
            handle.write(markdown)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
