import json
import tempfile
from pathlib import Path
import unittest
from unittest.mock import patch

from scripts import probe_pdftex_documents as probe


class DocumentProbeTests(unittest.TestCase):
    def test_does_not_start_a_process_without_resource_limits(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(probe.shutil, 'which', return_value='pdflatex'):
            root = Path(tmp)
            documents = probe.Documents(root)
            with patch('scripts.probe_pdftex_format.resource', None), patch('subprocess.Popen') as popen:
                with self.assertRaisesRegex(RuntimeError, 'POSIX resource limits'):
                    documents.run(['pdflatex'], root, 'unsupported')
                popen.assert_not_called()
                self.assertEqual(list(root.iterdir()), [])

    def test_boundary_preserves_encoding_and_skips_comments(self):
        preamble = b'% \\begin{document}\r\n\\documentclass{article}\r\n% \xff\r\n'
        body = b'  \\begin {document}Alpha\r\n\\end{document}'
        self.assertEqual(probe.split_document(preamble + body), (preamble + b'\\dump\n', body))
        self.assertIsNone(probe.split_document(preamble + b'\\startbody'))

    def test_profile_tracks_file_names_and_bytes(self):
        original = {'a.sty': '123', 'font.tfm': 'abc'}
        self.assertEqual(probe.identity(original), probe.identity(dict(reversed(original.items()))))
        self.assertNotEqual(probe.identity(original), probe.identity(dict(original, **{'a.sty': '456'})))
        self.assertNotEqual(probe.identity(original), probe.identity({'b.sty': '123', 'font.tfm': 'abc'}))

    def test_all_pages_and_effects_count(self):
        clean = dict(pages=2, text='text', rasters=['a', 'b'], effects={'a.aux': 'x'})
        changed = dict(clean, rasters=['a', 'c'], effects={})
        self.assertEqual(probe.compare(clean, changed),
                         dict(pages=True, text=True, rasters=False, effects=False))
        self.assertIsNone(probe.compare(clean, None))

    def test_does_not_read_a_recorder_shipped_in_the_source(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(probe.shutil, 'which', return_value='pdflatex'):
            root = Path(tmp)
            documents = probe.Documents(root)
            old = root / 'manuscript.fls'
            old.write_text('INPUT /outside/source\n')
            with patch.object(documents, 'run', return_value={'exit_status': 1}) as run:
                self.assertIsNone(documents.native(root, 'manuscript.tex', 'clean'))
                self.assertFalse(old.exists())
                self.assertIn('-jobname=manuscript', run.call_args.args[0])
                self.assertFalse(documents.inputs)

    def test_observation_hashes_every_page_in_order_and_rejects_partial_batches(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(probe.shutil, 'which', return_value='pdflatex'):
            root = Path(tmp)
            documents = probe.Documents(root)
            pdf = root / 'document.pdf'
            pdf.write_bytes(b'placeholder')

            def simulate(command, work, label):
                if label == 'info':
                    (work / 'info.log').write_text('Pages: 17\n')
                elif label == 'text':
                    (work / 'text.txt').write_text('Text')
                elif label.startswith('raster-'):
                    first, last = int(command[4]), int(command[6])
                    self.assertLessEqual(last - first + 1, 4)
                    for number in range(last, first - 1, -1):
                        if number != skip:
                            (work / f'page-{number}.ppm').write_bytes(bytes([number]))
                return {'exit_status': 0, 'log': work / 'info.log'}

            with patch.object(documents, 'run', side_effect=simulate):
                skip = None
                result = documents.observe_pdf(pdf)
                self.assertEqual(result['pages'], 17)
                self.assertEqual(result['rasters'], [probe.digest(bytes([i])) for i in range(1, 18)])
                skip = 17
                with self.assertRaisesRegex(ValueError, 'incomplete PDF'):
                    documents.observe_pdf(pdf)
                self.assertEqual(list(root.iterdir()), [pdf])

    def test_reference_failure_keeps_native_result_and_skips_incomplete_comparison(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(probe.shutil, 'which', return_value='pdflatex'):
            root = Path(tmp)
            project = root / 'source'
            project.mkdir()
            (project / 'main.tex').write_text('missing literal boundary')
            documents = probe.Documents(root)
            with (patch.object(documents, 'observe_pdf', side_effect=ValueError('incomplete PDF')),
                  patch.object(documents, 'native', return_value={'pages': 1})):
                result = documents.measure(project, 'main.tex', root / 'reference.pdf', None)
            self.assertEqual(documents.errors, [{'lane': 'reference', 'error': 'incomplete PDF'}])
            self.assertEqual(result['clean']['pages'], 1)
            self.assertIsNone(result['clean_vs_reference'])
            self.assertEqual(result['status'], 'unsupported_boundary')

    def test_document_profile_and_recorded_inputs_must_match(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            project = root / 'project'
            project.mkdir()
            (project / 'main.tex').write_text('source')
            lock = root / 'lock.json'
            cases = [('paper', project, 'main.tex', None)]
            profile = {'tools': {'pdflatex': 'fixed'}}
            with (patch.object(probe, 'profile', return_value=profile),
                  patch.object(probe, 'LOCK', lock),
                  patch.object(probe, 'prepare', return_value=cases),
                  patch.object(probe.os, 'umask'),
                  patch.object(probe.shutil, 'which', return_value='pdflatex'),
                  patch.object(probe.Documents, 'measure', return_value={'status': 'clean_failed'}) as run,
                  patch('builtins.print')):
                def execute(name, *flags):
                    with patch('sys.argv', ['probe', '--output', str(root / name), *flags]):
                        probe.main()

                execute('first', '--capture')
                baseline = json.loads((root / 'first' / 'profile.json').read_text())
                lock.write_text(json.dumps(baseline))
                execute('repeat')
                self.assertEqual(run.call_count, 2)
                lock.write_text(json.dumps(dict(baseline, observed_inputs_sha256='wrong')))
                with self.assertRaisesRegex(SystemExit, 'readset drift'):
                    execute('readset')
                lock.write_text(json.dumps(baseline))
                (project / 'main.tex').write_text('changed')
                with self.assertRaisesRegex(SystemExit, 'drift before execution'):
                    execute('changed')
                self.assertEqual(run.call_count, 3)

    def test_clean_failure_and_dump_effects_are_never_equivalence(self):
        equal = dict(pages=1, text='text', rasters=['a'], effects={})
        outcomes = [
            ([None], 'clean_failed'),
            ([equal, None], 'dump_failed'),
            ([equal, {'effects': {}}, None], 'restore_failed'),
            ([equal, {'effects': {'other.write': 'data'}}, equal], 'mismatch'),
            ([equal, {'effects': {}}, equal], 'match'),
        ]
        for outputs, expected in outcomes:
            with self.subTest(expected), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                project = root / 'source'
                project.mkdir()
                original = b'\\documentclass{article}\n\\begin{document}A\\end{document}'
                (project / 'paper.tex').write_bytes(original)
                with patch.object(probe.shutil, 'which', return_value='pdflatex'):
                    documents = probe.Documents(root)

                def simulate(directory, entry, lane):
                    if lane == 'dump':
                        (directory / 'paper.fmt').write_bytes(b'format')
                    if lane == 'restore':
                        self.assertEqual((directory / 'paper.fmt').read_bytes(), b'format')
                        self.assertTrue((directory / entry).read_bytes().startswith(b'\\begin'))
                    return outputs.pop(0)

                with patch.object(documents, 'native', side_effect=simulate):
                    case = documents.measure(project, 'paper.tex', None, None)
                self.assertEqual(case['status'], expected)
                self.assertEqual((project / 'paper.tex').read_bytes(), original)


if __name__ == '__main__':
    unittest.main()
