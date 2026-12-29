from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from scripts import compare_tex_engine as check


class ReferencePdfTests(unittest.TestCase):
    def test_two_incomplete_renders_are_not_a_pdf_match(self):
        with tempfile.TemporaryDirectory() as temp:
            paths = [Path(temp, stem + ".pdf") for stem in ("first", "second")]
            for path in paths:
                path.write_bytes(b"pdf")
            for payload in (None, b"invalid", b"P5\n2 1\n255\n\x00", b"P5\n0 1\n255\n"):
                def render(command, **options):
                    self.assertTrue(options["check"])
                    if payload is not None:
                        Path(command[-1] + "-1.pgm").write_bytes(payload)

                with self.subTest(payload=payload), patch.object(check.subprocess, "run", side_effect=render):
                    self.assertTrue(check.compare_pdf(*paths, 120, lambda _: []))

    def test_a_whitespace_pixel_is_part_of_the_image(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp, "test.pdf")
            path.with_name("test-1.pgm").write_bytes(b"P5\n2 1\n255\n\x20\x0a")
            with patch.object(check.subprocess, "run"):
                self.assertEqual(check.pdf_pages(path, 120), [(2, 1, b"\x20\x0a")])

    def test_map_name_leaves_a_space_at_the_edge_of_the_line(self):
        line = b"(./test.tex [0{" + b"a" * 57 + b".map}] "
        self.assertEqual(len(line), 79)
        log = b"**test.tex\n" + line + b"\n)\n"
        self.assertEqual(check.normalized(log), [line.decode().rstrip(), ")"])
        lines = check.normalized(log, keep_width=True)
        self.assertEqual(check.without_files(lines), ["(./test.tex [0] )"])

    def test_only_an_agreeing_reference_can_replace_a_description(self):
        for outcome in ("missing", "invalid", "different", "match"):
            with self.subTest(outcome), tempfile.TemporaryDirectory() as temp:
                root = Path(temp).resolve()
                folder = root / "crates/tex-engine/tests/programs"
                folder.mkdir(parents=True)
                source = folder / "pdf_trial.tex"
                source.write_text("")
                expected = source.with_suffix(".pdf.txt")
                expected.write_bytes(b"old")
                argv = ["compare", "--binary", "texrun", "--record-pdf", str(source)]

                def generate(source, directory, *args):
                    if outcome != "missing":
                        (directory / "pdf_trial.pdf").write_bytes(b"placeholder")

                def describe(path, binary):
                    self.assertEqual(path.parent.name, "reference")
                    return b"invalid" if outcome == "invalid" else b"PDF 1.4 trailer ...\n"

                diff = ["different"] if outcome == "different" else []
                with (patch.object(check, "ROOT", root),
                      patch.object(check.sys, "argv", argv),
                      patch.object(check, "run_reference", side_effect=generate),
                      patch.object(check, "run_engine", side_effect=generate),
                      patch.object(check, "compare_pdf", return_value=[]),
                      patch.object(check, "compare_objects", return_value=diff) as compare,
                      patch.object(check, "reference_objects", side_effect=describe),
                      patch("builtins.print")):
                    self.assertEqual(check.main(), int(outcome != "match"))
                compare.assert_called_once()
                want = b"PDF 1.4 trailer ...\n" if outcome == "match" else b"old"
                self.assertEqual(expected.read_bytes(), want)
                self.assertFalse(source.with_suffix(".log").exists())
