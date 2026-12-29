import argparse
import io
import random
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

from scripts import compare_tex_bibtex as compare


class CompareBibtexTests(unittest.TestCase):
    def test_drops_the_banner_sizes_and_statistics(self):
        log = b'\n'.join([
            b'This is BibTeX, Version 0.99d (TeX Live 2023/Debian)',
            b'Capacity: max_strings=200000, hash_size=200000, hash_prime=170003',
            b'The top-level auxiliary file: a.aux',
            b'Reallocated wiz_functions (elt_size=4) to 6000 items from 3000.',
            b'Field filled up at 61, reallocating.',
            b'Warning--empty title in x',
            b"You've used 1 entries,",
            b'            2118 wiz_defined-function locations,',
            b'warning$ -- 1',
            b'write$ -- 3',
            b'(There was 1 warning)',
            b'',
        ])
        self.assertEqual(compare.normalized(log), [
            'The top-level auxiliary file: a.aux',
            'Warning--empty title in x',
            '(There was 1 warning)',
            '',
        ])

    def test_the_seed_makes_the_same_files(self):
        for seed in range(12):
            self.assertEqual(compare.fuzz_case(seed), compare.fuzz_case(seed))
        self.assertNotEqual(compare.fuzz_case(1), compare.fuzz_case(7))
        style = compare.Case('x', 'job.aux', {'style.bst': b'READ\n', 'all.bib': b'@book{a}\n'})
        self.assertEqual(compare.changed_style([style], 3), compare.changed_style([style], 3))
        self.assertNotEqual(compare.changed_style([style], 3).files, style.files)
        self.assertEqual(style.files['style.bst'], b'READ\n')
        self.assertEqual(compare.style_database(1), compare.style_database(1))

    def test_random_texts_close_their_braces(self):
        generator = random.Random(1)
        for _ in range(200):
            text = compare.random_text(generator, 8)
            self.assertEqual(text.count('{'), text.count('}'), text)

    def test_reports_every_difference(self):
        case = compare.Case('x', 'x.aux')
        args = argparse.Namespace(record=False, binary='bibtexrun')
        good = compare.Result(0, b'text\n', ['message'])
        for bad in (
            compare.Result(2, b'text\n', ['message']),
            compare.Result(0, b'other\n', ['message']),
            compare.Result(0, b'text\n', ['another message']),
            compare.Result(None, b'text\n', ['message']),
        ):
            with patch.object(compare, 'run', side_effect=[good, bad]):
                self.assertTrue(compare.compare(case, args)[0])
        with patch.object(compare, 'run', side_effect=[good, good]):
            self.assertEqual(compare.compare(case, args), ([], False, 5))

    def test_an_endless_style_must_stop_with_an_error(self):
        case = compare.Case('x', 'x.aux')
        args = argparse.Namespace(record=False, binary='bibtexrun')
        endless = compare.Result(None, b'', [])
        for status, problems in ((3, 0), (0, 1)):
            ours = compare.Result(status, b'', [])
            with patch.object(compare, 'run', side_effect=[endless, ours]):
                self.assertEqual(len(compare.compare(case, args)[0]), problems)

    def test_fatal_styles_are_checked_but_not_recorded_or_counted_as_matches(self):
        with tempfile.TemporaryDirectory() as directory:
            stem = Path(directory, "job.aux")
            stem.write_text("")
            for suffix in (".bbl", ".blg"):
                stem.with_suffix(suffix).write_bytes(b"original")
            for status in (None, 3):
                reference = compare.Result(status, b"partial", ["fatal"])
                ours = compare.Result(3, b"", [])
                with (
                    self.subTest(status=status),
                    patch.object(compare, "run", side_effect=[reference, ours]),
                    patch("sys.argv", ["compare", "--binary", "bibtexrun", "--record", str(stem)]),
                    redirect_stdout(io.StringIO()) as output,
                ):
                    self.assertEqual(compare.main(), 0)
                    self.assertIn("0 of 1 cases give the same result", output.getvalue())
                    self.assertIn("fatal", output.getvalue())
                    self.assertNotIn("empty .bbl", output.getvalue())
                    for suffix in (".bbl", ".blg"):
                        self.assertEqual(stem.with_suffix(suffix).read_bytes(), b"original")


if __name__ == '__main__':
    unittest.main()
