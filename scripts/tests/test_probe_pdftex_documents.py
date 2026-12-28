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

    def test_only_the_last_pass_can_supply_the_native_pdf(self):
        for lane in ('clean', 'restore'):
            for outcome in ('stale', 'wrong_recorder', 'empty', 'fresh'):
                with (self.subTest(lane=lane, outcome=outcome), tempfile.TemporaryDirectory() as tmp,
                      patch.object(probe.shutil, 'which', return_value='pdflatex')):
                    root = Path(tmp)
                    documents = probe.Documents(root)
                    pdf = root / 'paper.pdf'
                    pdf.write_bytes(b'shipped PDF')
                    if lane == 'restore':
                        (root / 'paper.fmt').write_bytes(b'format')

                    def simulate(command, work, label):
                        output = 'OUTPUT ./paper.pdf\n'
                        if label == 'tex-2':
                            self.assertEqual(pdf.read_bytes(), b'previous pass')
                            if outcome != 'stale':
                                pdf.write_bytes(b'' if outcome == 'empty' else b'last pass')
                            if outcome == 'wrong_recorder':
                                output = 'OUTPUT ./other.pdf\n'
                        else:
                            pdf.write_bytes(b'previous pass')
                        if lane == 'restore':
                            output += 'INPUT ./paper.fmt\n'
                        (work / 'paper.fls').write_text(output)
                        return {'exit_status': 0}

                    with (patch.object(documents, 'run', side_effect=simulate),
                          patch.object(documents, 'observe', return_value={'pages': 1}) as observe):
                        result = documents.native(root, 'paper.tex', lane,
                                                  expected_format_sha256=probe.digest(b'format'))
                    if outcome == 'fresh':
                        observe.assert_called_once_with(pdf, lane)
                        self.assertEqual(result['effects'], {})
                    else:
                        self.assertIsNone(result)
                        observe.assert_not_called()
                        self.assertEqual(documents.errors[0]['lane'], lane)
                        self.assertIn('paper.pdf', documents.errors[0]['error'])

    def test_format_observation_requires_a_fresh_dump_and_the_same_input_on_every_pass(self):
        for fault, expected in [('none', 'match'), ('no_output', 'dump_failed'),
                                ('empty', 'dump_failed'), ('wrong_output', 'dump_failed'),
                                ('no_input', 'restore_failed'), ('wrong_input', 'restore_failed'),
                                ('extra_input', 'restore_failed'), ('rewritten', 'restore_failed'),
                                ('mutated', 'restore_failed'), ('deleted', 'restore_failed')]:
            with (self.subTest(fault=fault), tempfile.TemporaryDirectory() as tmp,
                  patch.object(probe.shutil, 'which', return_value='pdflatex')):
                root = Path(tmp)
                project = root / 'source'
                project.mkdir()
                (project / 'paper.tex').write_bytes(b'\\documentclass{article}\n\\begin{document}A')
                documents = probe.Documents(root)
                passes = []

                def simulate(command, work, label):
                    fmt = work / 'paper.fmt'
                    if work.name == 'dump':
                        fmt.write_bytes(b'' if fault == 'empty' else b'format')
                        lines = {'no_output': '', 'wrong_output': 'OUTPUT other.fmt\n'}.get(
                            fault, 'OUTPUT ./paper.fmt\n')
                    else:
                        (work / 'paper.pdf').write_bytes(b'pdf' + label.encode() * int(label[-1]))
                        lines = 'OUTPUT ./paper.pdf\n'
                        if work.name == 'restore':
                            passes.append(label)
                            self.assertIn('-fmt=./paper.fmt', command)
                            name = ('paper.fmt', './paper.fmt', str(fmt))[int(label[-1])]
                            if label == 'tex-1':
                                if fault == 'wrong_input':
                                    name = str(root / 'system' / 'paper.fmt')
                                if fault == 'extra_input':
                                    lines += 'INPUT other.fmt\n'
                                if fault == 'rewritten':
                                    lines += 'OUTPUT paper.fmt\n'
                                if fault == 'deleted':
                                    fmt.unlink()
                            if label == 'tex-2' and fault == 'mutated':
                                fmt.write_bytes(b'change')
                            if label != 'tex-1' or fault != 'no_input':
                                lines += f'INPUT {name}\n'
                    (work / 'paper.fls').write_text(lines)
                    return {'exit_status': 0}

                observed = dict(pages=1, text='text', rasters=['a'])
                with (patch.object(documents, 'run', side_effect=simulate),
                      patch.object(documents, 'observe', return_value=observed)):
                    case = documents.measure(project, 'paper.tex', root / 'reference.pdf', None)
                self.assertEqual(case['status'], expected)
                self.assertTrue(all(case['clean_vs_reference'].values()))
                if expected == 'match':
                    self.assertEqual(passes, ['tex-0', 'tex-1', 'tex-2'])
                    for lane in ('dump', 'restore'):
                        self.assertEqual(case[lane]['format_sha256'], probe.digest(b'format'))
                    self.assertEqual(documents.errors, [])
                else:
                    lane = expected.split('_')[0]
                    self.assertEqual(documents.errors[0]['lane'], lane)
                    self.assertIsNone(case[lane])
                    self.assertNotIn('restore_vs_clean', case)
                    self.assertEqual(len(passes), 0 if lane == 'dump' else 3 if fault == 'mutated' else 2)

    def test_unexpected_or_changed_format_is_rejected_before_running_tex(self):
        for lane, expected in [('clean', None), ('dump', None), ('restore', None),
                               ('restore', probe.digest(b'format'))]:
            with (self.subTest(lane=lane, expected=expected), tempfile.TemporaryDirectory() as tmp,
                  patch.object(probe.shutil, 'which', return_value='pdflatex')):
                root = Path(tmp)
                documents = probe.Documents(root)
                (root / 'paper.fmt').write_bytes(b'change')
                with patch.object(documents, 'run') as run:
                    self.assertIsNone(documents.native(root, 'paper.tex', lane,
                                                       expected_format_sha256=expected))
                run.assert_not_called()
                self.assertEqual(documents.errors[0]['lane'], lane)
                self.assertIn('paper.fmt', documents.errors[0]['error'])

    def test_repeated_system_input_drift_aborts_pass_and_case_aggregation(self):
        with (tempfile.TemporaryDirectory() as tmp,
              patch.object(probe.shutil, 'which', return_value='pdflatex')):
            root = Path(tmp)
            project = root / 'project'
            project.mkdir()
            package = root / 'package.sty'
            documents = probe.Documents(root)

            def simulate(command, work, label):
                package.write_text(label)
                (work / 'paper.fls').write_text(f'INPUT {package}\n')
                return {'exit_status': 0}

            with (patch.object(probe, 'TEXMF', (str(root),)),
                  patch.object(documents, 'run', side_effect=simulate),
                  self.assertRaisesRegex(ValueError, 'readset drift')):
                documents.native(project, 'paper.tex', 'clean')

            cases = [(name, project, 'paper.tex', None) for name in ('one', 'two', 'three')]
            results = [(name, {'status': 'clean_failed'}, {str(package): value})
                       for name, value in [('one', 'a'), ('two', 'a'), ('three', 'b')]]
            output = root / 'report'
            with (patch.object(probe, 'profile', return_value={}),
                  patch.object(probe, 'prepare', return_value=cases),
                  patch.object(probe, 'measure_case', side_effect=results),
                  patch.object(probe.os, 'umask'), patch('builtins.print'),
                  patch('sys.argv', ['probe', '--capture', '--output', str(output)]),
                  self.assertRaisesRegex(ValueError, 'readset drift')):
                probe.main()
            partial = json.loads((output / 'partial.json').read_text())
            self.assertEqual(list(partial['cases']), ['one', 'two'])
            self.assertFalse((output / 'profile.json').exists())

    def test_observation_hashes_every_page_in_order_and_rejects_partial_batches(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(probe.shutil, 'which', return_value='pdflatex'):
            root = Path(tmp)
            documents = probe.Documents(root)
            pdf = root / 'document.pdf'
            pdf.write_bytes(b'placeholder')

            def simulate(command, work, label):
                if label == 'info':
                    (work / 'info.log').write_text('Pages: 17\n')
                elif label == 'text' and not missing_text:
                    (work / 'text.txt').write_text('Text')
                elif label.startswith('raster-'):
                    first, last = int(command[4]), int(command[6])
                    self.assertLessEqual(last - first + 1, 4)
                    for number in range(last, first - 1, -1):
                        if number != skip:
                            page = 99 if number == mislabel else number
                            data = b'' if number == empty else bytes([number])
                            (work / f'page-{page:02}.ppm').write_bytes(data)
                return {'exit_status': 0, 'log': work / 'info.log'}

            with patch.object(documents, 'run', side_effect=simulate):
                missing_text = False
                skip = mislabel = empty = None
                result = documents.observe_pdf(pdf)
                self.assertEqual(result['pages'], 17)
                self.assertEqual(result['rasters'], [probe.digest(bytes([i])) for i in range(1, 18)])
                skip = 17
                with self.assertRaisesRegex(ValueError, 'incomplete PDF'):
                    documents.observe_pdf(pdf)
                skip, mislabel = None, 17
                with self.assertRaisesRegex(ValueError, 'incomplete PDF'):
                    documents.observe_pdf(pdf)
                mislabel, empty = None, 17
                with self.assertRaisesRegex(ValueError, 'incomplete PDF'):
                    documents.observe_pdf(pdf)
                missing_text = True
                with self.assertRaisesRegex(ValueError, 'cannot extract text'):
                    documents.observe_pdf(pdf)
                self.assertEqual(list(root.iterdir()), [pdf])

    def test_same_page_count_can_hide_text_pixels_and_auxiliary_drift(self):
        # Synthetic replay of the KOMA-Script failure through the normal file
        # inventory, PDF observation and case report paths.
        with (tempfile.TemporaryDirectory() as tmp,
              patch.object(probe.shutil, 'which', return_value='pdflatex')):
            root = Path(tmp)
            project = root / 'project'
            project.mkdir()
            (project / 'paper.tex').write_bytes(b'\\documentclass{article}\n\\begin{document}Hello')
            documents = probe.Documents(root)

            def simulate(command, work, label):
                if label.startswith('tex-'):
                    if work.name == 'dump':
                        (work / 'paper.fmt').write_bytes(b'format')
                        output = 'paper.fmt'
                    else:
                        output = 'paper.pdf'
                        (work / output).write_text(work.name + 'x' * int(label[-1]))
                        for suffix in ('aux', 'toc'):
                            (work / f'paper.{suffix}').write_text(work.name)
                        (work / 'paper.slnc').write_text('unchanged')
                    inputs = 'INPUT paper.fmt\n' if work.name == 'restore' else ''
                    (work / 'paper.fls').write_text(f'{inputs}OUTPUT {output}\n')
                elif label == 'info':
                    (work / 'info.log').write_text('Pages: 1\n')
                elif label == 'text':
                    (work / 'text.txt').write_text(Path(command[-2]).parent.name)
                elif label == 'raster-1':
                    (work / 'page-1.ppm').write_text(Path(command[-2]).parent.name)
                return {'exit_status': 0, 'log': work / 'info.log'}

            with patch.object(documents, 'run', side_effect=simulate):
                case = documents.measure(project, 'paper.tex', None, None)
            self.assertEqual(case['status'], 'mismatch')
            self.assertEqual(case['restore_vs_clean'],
                             dict(pages=True, text=False, rasters=False, effects=False))
            self.assertEqual(case['restore_differences'], {
                'raster_pages': [1], 'changed_effects': ['paper.aux', 'paper.toc'],
                'clean_only_effects': [], 'restore_only_effects': [], 'dump_effects': [],
            })

    def test_extra_pages_and_effects_are_reported_by_lane(self):
        clean = dict(rasters=['a'], effects={'removed.aux': None, 'same.toc': 'a'})
        restored = dict(rasters=['a', 'b'], effects={'new.aux': 'b', 'same.toc': 'a'})
        dump = dict(effects={'preamble.write': 'c'})
        self.assertEqual(probe.restore_differences(clean, restored, dump), {
            'raster_pages': [2], 'changed_effects': [], 'clean_only_effects': ['removed.aux'],
            'restore_only_effects': ['new.aux'], 'dump_effects': ['preamble.write'],
        })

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
        partial = dict(pages=1, effects={})
        pdf_only = dict(pages=1, text='text', rasters=['a'])
        truncated = dict(equal, pages=2)
        outcomes = [
            ([None], 'clean_failed'),
            ([equal, None], 'dump_failed'),
            ([equal, {'effects': {}}, None], 'restore_failed'),
            ([equal, {'effects': {'other.write': 'data'}}, equal], 'mismatch'),
            ([partial, {'effects': {}}, partial], 'incomplete_observation'),
            ([truncated, {'effects': {}}, truncated], 'incomplete_observation'),
            ([pdf_only, {'effects': {}}, equal], 'incomplete_observation'),
            ([equal, {'effects': {}}, pdf_only], 'incomplete_observation'),
            ([equal, {'format_bytes': 6}, equal], 'incomplete_observation'),
            ([dict(equal, pdf_sha256='x'), {'effects': {}}, dict(equal, pdf_sha256='y')], 'match'),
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

                def simulate(directory, entry, lane, *, expected_format_sha256=None):
                    value = outputs.pop(0)
                    if lane == 'dump':
                        (directory / 'paper.fmt').write_bytes(b'format')
                        if value is not None:
                            value = dict(value, format_sha256=probe.digest(b'format'))
                    if lane == 'restore':
                        self.assertEqual(expected_format_sha256, probe.digest(b'format'))
                        self.assertEqual((directory / 'paper.fmt').read_bytes(), b'format')
                        self.assertTrue((directory / entry).read_bytes().startswith(b'\\begin'))
                    return value

                with patch.object(documents, 'native', side_effect=simulate):
                    case = documents.measure(project, 'paper.tex', None, None)
                self.assertEqual(case['status'], expected)
                if expected == 'incomplete_observation':
                    self.assertIsNone(case['restore_vs_clean'])
                    self.assertEqual(documents.errors[0]['lane'], 'restore_vs_clean')
                self.assertEqual((project / 'paper.tex').read_bytes(), original)


if __name__ == '__main__':
    unittest.main()
