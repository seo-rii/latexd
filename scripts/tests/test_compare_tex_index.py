import argparse
import io
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

from scripts import compare_tex_index as check


class CompareIndexTests(unittest.TestCase):
    def test_only_the_version_banner_is_removed(self):
        warning = b"Couldn't find any page number in job.log...ignored\n"
        banner = b"This is makeindex, version 2.17 (latexd).\n"
        body = b"Scanning input file job.idx...\n"
        self.assertEqual(check.without_banner(warning + banner + body), warning + body)
        self.assertEqual(check.without_banner(warning + body), warning + body)
        self.assertEqual(check.without_banner(banner + body + banner), body + banner)
        self.assertEqual(check.without_banner(b"This is makeindex, version 2.17 [TeX Live]\r\n"), b"")

    def test_incomplete_reference_never_replaces_a_recording(self):
        with tempfile.TemporaryDirectory() as directory:
            stem = Path(directory, "job.idx")
            args = argparse.Namespace(binary="indexrun", record=True, files_by_name={"job": stem})
            for suffix in (".ind", ".ilg"):
                stem.with_suffix(suffix).write_bytes(b"original")
            for ours in (0, None):
                results = [check.Result(None, b"partial", b"log"), check.Result(ours, b"", b"")]
                with patch.object(check, "run", side_effect=results):
                    issues, stopped, _ = check.compare(check.Case("job", []), args)
                self.assertTrue(stopped)
                self.assertIn("MakeIndex crashed or did not end", issues)
                self.assertEqual("tex-index crashed or did not end" in issues, ours is None)
                for suffix in (".ind", ".ilg"):
                    self.assertEqual(stem.with_suffix(suffix).read_bytes(), b"original")

    def test_incomplete_reference_is_not_an_empty_match(self):
        ok = check.Result(0, b"index", b"log")
        stopped = check.Result(None, b"", b"")
        for results, matches, status in [
            ([ok, ok], 1, 0),
            ([stopped, ok], 0, 1),
            ([ok, stopped], 0, 1),
            ([stopped, stopped], 0, 1),
        ]:
            with (
                self.subTest(results=results),
                patch.object(check, "set_limits"),
                patch.object(check, "run", side_effect=results),
                patch("sys.argv", ["compare", "--binary", "indexrun", "--fuzz", "1"]),
                redirect_stdout(io.StringIO()) as output,
            ):
                self.assertEqual(check.main(), status)
                self.assertIn(f"{matches} of 1 cases give the same result", output.getvalue())
                self.assertNotIn("empty .ind", output.getvalue())
                self.assertEqual("incomplete" in output.getvalue(), results[0].status is None)

    def test_replay_reads_specific_seeds_and_keeps_differences(self):
        ok = check.Result(0, b"text", b"log")
        changed = check.Result(0, b"changed", b"log")
        with tempfile.TemporaryDirectory() as root:
            seeds = Path(root, "seeds.txt")
            seeds.write_text("110 64\n278\n", encoding="ascii")
            with (
                patch.object(check, "set_limits"),
                patch.object(check, "fuzz_case", wraps=check.fuzz_case) as generated,
                patch.object(check, "run", side_effect=[ok, ok, ok, changed, ok, ok]),
                patch("sys.argv", ["compare", "--binary", "indexrun", "--seeds", str(seeds), "--jobs", "1"]),
                redirect_stdout(io.StringIO()) as output,
            ):
                self.assertEqual(check.main(), 1)
                self.assertEqual([call.args[0] for call in generated.call_args_list], [110, 64, 278])
                self.assertIn("differs fuzz 64", output.getvalue())
                self.assertIn("2 of 3 cases give the same result", output.getvalue())

    def test_replay_rejects_invalid_or_duplicated_seeds(self):
        from contextlib import redirect_stderr

        with tempfile.TemporaryDirectory() as root:
            seeds = Path(root, "seeds.txt")
            for data in ["", "42 42", "1 typo"]:
                seeds.write_text(data, encoding="ascii")
                with (
                    self.subTest(data=data),
                    patch("sys.argv", ["compare", "--seeds", str(seeds)]),
                    redirect_stderr(io.StringIO()),
                    self.assertRaises(SystemExit) as error,
                ):
                    check.main()
                self.assertEqual(error.exception.code, 2)
