import contextlib
import io
import json
import os
import stat
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from scripts import run_ignored_test


def result_line(passed: int, failed: int = 0, ignored: int = 0) -> str:
    return (f"test result: ok. {passed} passed; {failed} failed; {ignored} ignored; "
            "0 measured; 7 filtered out; finished in 0.01s")


class RunIgnoredTestTests(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.report = self.root / "reports" / "case.json"

    def run_main(self, output: str, status: int = 0, *arguments: str) -> tuple[int, dict]:
        cargo = self.root / "cargo"
        cargo.write_text(
            f"#!/bin/sh\nprintf '%s\\n' \"$@\" > '{self.root}/arguments'\n"
            f"cp '{self.report}' '{self.root}/during.json'\n"
            f"cat <<'END'\n{output}\nEND\nexit {status}\n"
        )
        cargo.chmod(cargo.stat().st_mode | stat.S_IXUSR)
        environment = {"PATH": f"{self.root}:{os.environ['PATH']}", "LATEXD_MUTATION_SEED": "41"}
        with (patch.dict(os.environ, environment),
              patch("sys.argv", ["run", "module::long_case", "--report", str(self.report),
                                 *arguments]),
              contextlib.redirect_stdout(io.StringIO())):
            code = run_ignored_test.main()
        return code, json.loads(self.report.read_text())

    def test_one_passed_test_is_a_success_and_keeps_the_seed(self) -> None:
        code, report = self.run_main("running 1 test\n" + result_line(1), 0, "--release")

        self.assertEqual((code, report["status"], report["reason"]), (0, "passed", None))
        self.assertEqual(report["environment"]["LATEXD_MUTATION_SEED"], "41")
        self.assertEqual(
            (self.root / "arguments").read_text().split(),
            ["test", "--locked", "--release", "-p", "latexd", "--lib", "--", "--ignored",
             "--exact", "module::long_case", "--nocapture"],
        )

    def test_a_colored_result_line_is_read(self) -> None:
        output = result_line(1).replace("ok", "\x1b[32mok\x1b[0m")

        self.assertEqual(self.run_main(output)[0], 0)

    def test_report_exists_while_the_test_still_runs(self) -> None:
        self.run_main(result_line(1))

        during = json.loads((self.root / "during.json").read_text())
        self.assertEqual(during["status"], "running")
        self.assertEqual(during["environment"]["LATEXD_MUTATION_SEED"], "41")

    def test_a_name_that_selects_no_test_fails(self) -> None:
        for output in (result_line(0), result_line(0, ignored=1), result_line(2), ""):
            with self.subTest(output=output):
                code, report = self.run_main(output)
                self.assertEqual((code, report["status"]), (1, "failed"))
                self.assertIn("expected exactly one passed test", report["reason"])

    def test_cargo_failure_is_reported(self) -> None:
        code, report = self.run_main("seed=0x29 step=5", 101, "--test", "arxiv_smoke")

        self.assertEqual((code, report["status"], report["exit_status"]), (1, "failed", 101))
        self.assertIn("arxiv_smoke", report["command"])


if __name__ == "__main__":
    unittest.main()
