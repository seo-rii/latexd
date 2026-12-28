import contextlib
import io
import json
import re
import stat
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from scripts import sweep_preview_edits as sweep


# Serves the parts of the daemon interface that the sweep reads. A source with
# \errmessage fails, STOP makes the process exit during a build, and UNTRACED
# leaves out the build trace.
FAKE_DAEMON = '''#!{python}
import http.server, json, os, sys, threading, time
from pathlib import Path

options = dict(zip(sys.argv[2::2], sys.argv[3::2]))
root = Path(options["--root"])
state = dict(current_rev=0, last_applied_rev=0, page_ids=[], building=True,
             last_build_succeeded=None, diagnostics=[], source_snapshot=[])


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *arguments):
        pass

    def do_GET(self):
        body = b"png"
        if self.path == "/api/state":
            body = json.dumps(state).encode()
        elif self.path == "/api/debug/renderer-session":
            body = json.dumps(dict(tile_cache_bytes=5, full_page_raster=dict(
                entries=1, bytes=100, hits=0, misses=1, evictions=0))).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


host, port = options["--bind"].rsplit(":", 1)
server = http.server.ThreadingHTTPServer((host, int(port)), Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()
built = None
while True:
    files = {{path.name: path.read_text() for path in sorted(root.glob("*.*")) if path.is_file()}}
    if files == built:
        time.sleep(0.002)
        continue
    built, revision = files, state["current_rev"] + 1
    text = "".join(files.values())
    if "STOP" in text:
        print("fake daemon stops")
        sys.exit(3)
    if "\\\\errmessage" in text:
        state = dict(state, current_rev=revision, building=False, last_build_succeeded=False,
                     diagnostics=[dict(message="planned")])
        continue
    directory = root / ".latexd/build" / f"rev-{{revision}}"
    directory.mkdir(parents=True)
    trace = dict(total_us=revision * 1000, phases_us={{}}, vm_executions=2, dispatched_tokens=10,
                 skipped_execution_tokens=None if revision == 2 else 4, session_prefix_restores=1,
                 restored_prefix_source_bytes=7, semantic_passes=1, emitted_render_events=3,
                 output_pages=2, reused_output_pages=1)
    if "UNTRACED" not in text:
        (directory / "build-meta.json").write_text(json.dumps(dict(trace=trace)))
    state = dict(current_rev=revision, last_applied_rev=revision, building=False,
                 last_build_succeeded=True, diagnostics=[], page_ids=["same", f"page-{{revision}}"],
                 source_snapshot=[dict(file=name, content=content) for name, content in files.items()])
'''


class EditPlanTests(unittest.TestCase):
    def setUp(self) -> None:
        self.initial = sweep.Document()
        self.edits = sweep.plan_edits(self.initial)

    def test_plan_is_long_fixed_and_equal_in_every_round(self) -> None:
        self.assertGreaterEqual(len(self.edits), 50)
        self.assertEqual(self.edits, sweep.plan_edits(self.initial))
        rounds = [[edit.kind for edit in self.edits if edit.round == number]
                  for number in range(1, sweep.ROUNDS + 1)]
        self.assertTrue(all(kinds == rounds[0] for kinds in rounds))

    def test_every_edit_changes_one_file(self) -> None:
        previous = self.initial.files()
        for edit in self.edits:
            files = edit.document.files()
            changed = [name for name in files if files[name] != previous[name]]
            with self.subTest(round=edit.round, kind=edit.kind):
                self.assertEqual(len(changed), 1)
            previous = files

    def test_repair_differs_from_the_last_good_source(self) -> None:
        for good, broken, repair in zip(self.edits, self.edits[1:], self.edits[2:]):
            if broken.kind == "planned_error":
                self.assertTrue(broken.document.error)
                self.assertFalse(repair.document.error)
                self.assertNotEqual(repair.document.files(), good.document.files())

    def test_comment_edits_keep_the_rest_of_the_source(self) -> None:
        def without_comments(document: sweep.Document) -> str:
            return re.sub(r"(?m)^%.*\n", "", document.files()["main.tex"])

        previous = self.initial
        for edit in self.edits:
            if edit.kind.startswith("comment_"):
                self.assertEqual(without_comments(edit.document), without_comments(previous))
            previous = edit.document


class FakeDaemonTests(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.binary = self.root / "latexd"
        self.binary.write_text(FAKE_DAEMON.format(python=sys.executable))
        self.binary.chmod(self.binary.stat().st_mode | stat.S_IXUSR)

    def run_main(self, name: str, *arguments: str) -> dict[str, object]:
        output = self.root / name
        with (patch.object(sweep, "SETTLE_SECONDS", 0),
              patch("sys.argv", ["sweep", "--binary", str(self.binary), "--output", str(output),
                                 "--timeout", "10", *arguments]),
              contextlib.redirect_stdout(io.StringIO())):
            self.assertEqual(sweep.main(), 0)
        return json.loads(output.read_text())

    def test_report_covers_every_edit_and_compares_with_the_previous_run(self) -> None:
        summary_file = self.root / "summary.md"
        first = self.run_main("first.json", "--previous", str(self.root / "missing.json"))
        self.assertEqual(first["comparison"], {"status": "no_previous_report"})
        edits = sweep.plan_edits(sweep.Document())
        self.assertEqual([row["kind"] for row in first["revisions"]],
                         ["first_build", *(edit.kind for edit in edits)])
        self.assertEqual([row["succeeded"] for row in first["revisions"][1:]],
                         [not edit.document.error for edit in edits])

        summary = first["summary"]
        successes = sum(not edit.document.error for edit in edits)
        self.assertEqual(summary["edits"]["count"], successes)
        self.assertEqual(summary["planned_failures"], len(edits) - successes)
        self.assertEqual(summary["work"]["dispatched_tokens"], 10 * successes)
        # Revision 2 has no measured skip count, and null must not count as zero.
        self.assertEqual(summary["unmeasured_skip_counts"], 1)
        self.assertEqual(summary["work"]["skipped_execution_tokens"], 4 * (successes - 1))
        self.assertEqual(summary["raster_cache_bytes"], {"last": 105, "max": 105})
        self.assertGreater(summary["disk_bytes"]["last"], summary["disk_bytes"]["first"])
        self.assertEqual(len(summary["rounds"]), sweep.ROUNDS)
        for row in first["revisions"]:
            self.assertGreater(row["wall_ms"], 0)
            self.assertEqual(row["work"] is None, not row["succeeded"])

        second = self.run_main("second.json", "--previous", str(self.root / "first.json"),
                               "--summary", str(summary_file))
        metrics = second["comparison"]["metrics"]
        self.assertEqual(second["comparison"]["status"], "compared")
        self.assertEqual(metrics["work.dispatched_tokens"]["ratio"], 1)
        self.assertIn("| work.dispatched_tokens |", summary_file.read_text())

    def test_unplanned_results_stop_the_sweep_with_the_daemon_log(self) -> None:
        class Stop(sweep.Document):
            def files(self) -> dict[str, str]:
                return {**super().files(), "part.tex": "STOP"}

        class Broken(sweep.Document):
            def files(self) -> dict[str, str]:
                return {**super().files(), "part.tex": "\\errmessage{unplanned}"}

        class Accepted(sweep.Document):
            def files(self) -> dict[str, str]:
                return {**super().files(), "main.tex": "no error"}

        class Untraced(sweep.Document):
            def files(self) -> dict[str, str]:
                return {**super().files(), "part.tex": "UNTRACED"}

        cases = (
            (Untraced(), "revision 2 succeeded without a build trace"),
            (Stop(), "(?s)step 1 .*status 3.*fake daemon stops"),
            (Broken(), "step 1 .*revision 2 failed"),
            (Accepted(error=True), "step 1 .*revision 2 succeeded"),
        )
        for index, (document, message) in enumerate(cases):
            with self.subTest(message=message), patch.object(sweep, "SETTLE_SECONDS", 0):
                workspace = self.root / str(index)
                workspace.mkdir()
                with self.assertRaisesRegex(sweep.SweepError, message):
                    sweep.run_sweep(self.binary, workspace, sweep.Document(),
                                    [sweep.Edit(1, "case", document)], 10)


class ComparisonTests(unittest.TestCase):
    def test_different_workloads_and_schemas_are_not_compared(self) -> None:
        report = {"schema_version": 1, "workload_sha256": "a"}
        self.assertEqual(
            sweep.compare({"schema_version": 1, "workload_sha256": "b"}, report)["status"],
            "workload_changed",
        )
        self.assertEqual(
            sweep.compare({"schema_version": 0, "workload_sha256": "a"}, report)["status"],
            "schema_changed",
        )

    def test_a_damaged_or_older_report_never_costs_the_new_one(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "previous.json"
            for text in ("", "{broken", "[]", '"text"', "3"):
                path.write_text(text)
                with self.subTest(text=text):
                    self.assertEqual(sweep.compare(sweep.read_previous(path), {}),
                                     {"status": "unreadable_previous_report"})
        report = {"schema_version": 1, "workload_sha256": "a", "machine": None,
                  "summary": {"work": {"vm_executions": 4}}}
        for summary in ({}, {"work": {}}, {"work": None}):
            with self.subTest(summary=summary):
                metrics = sweep.compare({**report, "summary": summary}, report)["metrics"]
                self.assertEqual(metrics["work.vm_executions"],
                                 {"previous": None, "current": 4, "ratio": None})


if __name__ == "__main__":
    unittest.main()
