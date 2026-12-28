#!/usr/bin/env python3
"""Compare complete local documents on native pdfTeX, format restore and latexd.

Run only on trusted, reviewed inputs. No downloads, package installs, use of
project build directories or changes to the installed TeX distribution.
"""
from __future__ import annotations

import argparse
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
import gzip
from itertools import zip_longest
import json
import os
from pathlib import Path
import re
import shutil
import tempfile

if __package__:
    from .fetch_arxiv_cc0_corpus import DEFAULT_MANIFEST, extract_source, read_manifest
    from .probe_pdftex_format import Probe, digest, inventory
else:
    from fetch_arxiv_cc0_corpus import DEFAULT_MANIFEST, extract_source, read_manifest
    from probe_pdftex_format import Probe, digest, inventory


LOCK = Path(__file__).with_name('pdftex-documents.lock.json')
DOCS = Path('/usr/share/doc/texlive-doc')
# Single, independently authored documents. Additional sibling inputs follow the
# entry point. These are a distinct package/typography cohort, never paper counts.
EXAMPLES = (
    ('etex/base/etex_man.tex.gz', 'etex_man.sty'),
    ('fonts/ec/dcdoc.tex.gz',),
    ('fonts/fontinst/encspecs/encspecs.tex.gz',),
    ('fonts/fontinst/examples/mathptmx/mathtestx.tex.gz', 'mathptmx.sty'),
    ('generic/epsf/epsf-doc.tex.gz',),
    ('generic/fntproof/fntproof-doc.tex.gz',),
    ('generic/iftex/iftex.tex.gz',),
    ('generic/multido/multido-doc.tex.gz',),
    ('generic/path/path-doc.tex.gz',),
    ('generic/ulem/ulem.ltx.gz',),
    ('latex/koma-script/examples/scrjura-example-en.tex',),
    ('latex/koma-script/examples/scrlayer-notecolumn-example-en.tex',),
    ('support/cluttex/doc/cluttex.tex.gz',),
    ('support/de-macro/user-guide.tex.gz',),
    ('support/pdflatexpicscale/pdflatexpicscale.tex.gz',),
    ('support/pkfix-helper/encoding-samples.tex.gz',),
)
TEXMF = ('/etc/texmf', '/var/lib/texmf', '/usr/share/texmf', '/usr/share/texlive/texmf-dist')
ENV = {
    'PATH': '/usr/bin:/bin', 'LC_ALL': 'C', 'TZ': 'UTC',
    'SOURCE_DATE_EPOCH': '1788825600', 'FORCE_SOURCE_DATE': '1',
    'openin_any': 'p', 'openout_any': 'p', 'MKTEXPK': '0', 'MKTEXTFM': '0', 'MKTEXFMT': '0',
    'TEXMF': '{' + TEXMF[0] + ',!!' + ',!!'.join(TEXMF[1:]) + '}',
    'TEXMFDBS': '{!!' + ',!!'.join(TEXMF[1:]) + '}',
    'TOKIO_WORKER_THREADS': '1', 'RAYON_NUM_THREADS': '1',
}
MAX_PAGES = 96


def identity(values: dict) -> str:
    return digest(json.dumps(values, sort_keys=True, separators=(',', ':')).encode())


def profile() -> dict:
    tools = {tool: digest(Path('/usr/bin', tool).read_bytes())
             for tool in ('pdflatex', 'pdftoppm', 'pdftotext', 'pdfinfo')}
    trees = {}
    for name in TEXMF:
        root = Path(name)
        files = {}
        for subdir in ('tex', 'fonts', 'web2c'):
            for path in (root / subdir).rglob('*'):
                if path.is_file() and path.suffix != '.log':
                    files[str(path.relative_to(root))] = digest(path.read_bytes())
        for path in root.glob('ls-R*'):
            files[path.name] = digest(path.read_bytes())
        trees[name] = {'count': len(files), 'sha256': identity(files)}
    return {'tools': tools, 'trees': trees, 'environment': ENV}


def prepare(corpus: Path, root: Path):
    for case in read_manifest(DEFAULT_MANIFEST):
        key = case['arxiv_id']
        project = root / key
        reference = shutil.copyfile(corpus / 'pdfs' / f'{key}.pdf', root / f'{key}.pdf')
        extract_source(corpus / 'raw' / f'{key}.src', project, case['toplevel'], force=False)
        yield key + case['version'], project, case['toplevel'], reference
    for name, *extras in EXAMPLES:
        source = DOCS / name
        entry = source.name.removesuffix('.gz')
        project = root / entry
        project.mkdir()
        for path in [source, *(source.parent / extra for extra in extras)]:
            data = gzip.open(path, 'rb') if path.suffix == '.gz' else path.open('rb')
            with data:
                (project / path.name.removesuffix('.gz')).write_bytes(data.read())
        yield name, project, entry, None


def split_document(source: bytes) -> tuple[bytes, bytes] | None:
    # A limited literal boundary for this reviewed corpus. Preserve encoding,
    # comments and line endings, including indentation before the body.
    match = re.search(rb'^[ \t]*\\begin[ \t]*\{document\}', source, re.M)
    if not match:
        return None
    return source[:match.start()] + b'\\dump\n', source[match.start():]


def complete_pdf(observation: dict | None) -> bool:
    if not observation:
        return False
    pages = observation.get('pages')
    text = observation.get('text')
    rasters = observation.get('rasters')
    return (type(pages) is int and 0 < pages <= MAX_PAGES
            and isinstance(text, str) and bool(text)
            and isinstance(rasters, list) and len(rasters) == pages
            and all(isinstance(value, str) and value for value in rasters))


def compare(left: dict | None, right: dict | None) -> dict | None:
    if not complete_pdf(left) or not complete_pdf(right):
        return None
    match = {key: left[key] == right[key] for key in ('pages', 'text', 'rasters')}
    # Reference and internal exports only have PDF observations.
    if 'effects' in left and 'effects' in right:
        match['effects'] = left['effects'] == right['effects']
    return match


def restore_differences(clean: dict, restored: dict, dump: dict) -> dict:
    left, right = clean['effects'], restored['effects']
    pages = zip_longest(clean['rasters'], restored['rasters'])
    return {
        'raster_pages': [i for i, (a, b) in enumerate(pages, 1) if a != b],
        'clean_only_effects': sorted(left.keys() - right.keys()),
        'restore_only_effects': sorted(right.keys() - left.keys()),
        'changed_effects': sorted(k for k in left.keys() & right.keys() if left[k] != right[k]),
        'dump_effects': sorted(dump['effects']),
    }


def record_input(inputs: dict, path: str, sha256: str) -> None:
    if inputs.setdefault(path, sha256) != sha256:
        raise ValueError(f'TeX readset drift for {path}')


def pdf_stamp(pdf: Path) -> tuple | None:
    if not pdf.is_file() or pdf.is_symlink():
        return None
    stat = pdf.stat()
    if not stat.st_size:
        return None
    return stat.st_dev, stat.st_ino, stat.st_size, stat.st_mtime_ns, stat.st_ctime_ns


def format_digest(fmt: Path) -> str | None:
    try:
        if fmt.is_file() and not fmt.is_symlink():
            data = fmt.read_bytes()
            return digest(data) if data else None
    except OSError:
        return None
    return None


def recorded_formats(lines: set[str], directory: Path, action: str) -> set[Path]:
    # pdfTeX may spell the same path as paper.fmt, ./paper.fmt or an
    # absolute name. A system format with the same basename is distinct.
    prefix = action + ' '
    return {directory / line[len(prefix):] for line in lines
            if line.startswith(prefix) and line.endswith('.fmt')}


class Documents(Probe):
    def __init__(self, root: Path):
        super().__init__(root, 180)
        self.pdftex = '/usr/bin/pdflatex'
        self.environment = dict(ENV, HOME=str(root / 'empty-home'))
        self.inputs = {}
        self.errors = []

    def readset(self, cwd: Path) -> None:
        # Only inspect the named recorder after TeX runs. Some source archives
        # ship stale .fls files referring to unrelated build hosts.
        pass

    def native(self, directory: Path, entry: str, lane: str, *,
               expected_format_sha256: str | None = None) -> dict | None:
        def reject(reason: str) -> None:
            self.errors.append({'lane': lane, 'error': reason})

        job = Path(entry).stem
        recorder = directory / f'{job}.fls'
        fmt = directory / f'{job}.fmt'
        pdf = directory / f'{job}.pdf'
        if lane != 'restore' and (fmt.exists() or fmt.is_symlink()):
            return reject(f'unexpected source format {fmt.name}')
        before = inventory(directory)
        command = [self.pdftex, '-no-shell-escape', '-no-mktex=pk', '-no-mktex=tfm',
                   '-interaction=nonstopmode', '-halt-on-error', '-recorder', f'-jobname={job}']
        if lane == 'dump':
            command.extend(['-ini', '&pdflatex'])
        elif lane == 'restore':
            command.append(f'-fmt=./{job}.fmt')
        passes = 1 if lane == 'dump' else 3
        for number in range(passes):
            if lane == 'restore' and (not expected_format_sha256
                                      or format_digest(fmt) != expected_format_sha256):
                return reject(f'missing or changed {fmt.name} before pass {number + 1}')
            recorder.unlink(missing_ok=True)
            final_pdf = lane != 'dump' and number == passes - 1
            if final_pdf:
                previous = pdf_stamp(pdf)
            run = self.run(command + [entry], directory, f'tex-{number}')
            lines = set()
            if recorder.is_file():
                lines = set(recorder.read_text(errors='replace').splitlines())
                formats = recorded_formats(lines, directory, 'INPUT')
                if lane == 'restore':
                    if formats != {fmt}:
                        return reject(f'expected only {fmt.name} as format input on pass {number + 1}')
                    if format_digest(fmt) != expected_format_sha256:
                        return reject(f'missing or changed {fmt.name} after pass {number + 1}')
                elif any(path.is_relative_to(directory) for path in formats):
                    return reject(f'unexpected project format input on pass {number + 1}')
                for line in lines:
                    if not line.startswith('INPUT '):
                        continue
                    path = directory / line[6:]
                    if path.resolve().is_relative_to(directory):
                        continue
                    if not any(path.is_relative_to(base) for base in TEXMF) or '..' in path.parts:
                        raise ValueError(f'unexpected system input {path}')
                    record_input(self.inputs, str(path), digest(path.read_bytes()))
            if run['exit_status']:
                return None
            if not recorder.is_file():
                return reject(f'missing TeX recorder on pass {number + 1}')
            outputs = recorded_formats(lines, directory, 'OUTPUT')
            if lane == 'dump':
                if outputs != {fmt}:
                    return reject(f'expected only {fmt.name} as format output')
            elif outputs or (lane == 'clean' and fmt.exists()):
                return reject(f'unexpected format output on pass {number + 1}')
            if final_pdf:
                # A successful pass may ship no pages. Preserve prior PDFs as
                # possible inputs but never observe one as this pass's output.
                recorded = any(directory / line[7:] == pdf for line in lines if line.startswith('OUTPUT '))
                current = pdf_stamp(pdf)
                if not recorded or current is None or current == previous:
                    return reject(f'no fresh recorded output for {pdf.name}')
        # Ignore the main PDF, recorder, format and diagnostic logs. Preserve
        # changed, added and removed files, including nonstandard write targets.
        after = inventory(directory)
        ignored = {f'{job}.{ext}' for ext in ('log', 'fls', 'fmt')}
        ignored.update(f'probe-tex-{i}.log' for i in range(3))
        if lane != 'dump':
            ignored.add(f'{job}.pdf')
        effects = {name: after.get(name) for name in sorted(before.keys() | after.keys())
                   if name not in ignored
                   and before.get(name) != after.get(name)}
        if lane == 'dump':
            # inventory excludes symlinks and non-regular files.
            if fmt.name not in after or not (size := fmt.stat().st_size):
                return reject(f'missing or empty recorded format {fmt.name}')
            return {'effects': effects, 'format_bytes': size, 'format_sha256': after[fmt.name]}
        observation = self.observe(pdf, lane)
        if observation and lane == 'restore':
            observation = dict(observation, format_sha256=expected_format_sha256)
        return dict(observation, effects=effects) if observation else None

    def observe(self, pdf: Path, lane: str) -> dict | None:
        try:
            return self.observe_pdf(pdf)
        except ValueError as error:
            # A missing observation is never a match. Keep independent lanes
            # measurable if a reference PDF or diagnostic export hits a limit.
            self.errors.append({'lane': lane, 'error': str(error)})
            return None

    def observe_pdf(self, pdf: Path) -> dict:
        with tempfile.TemporaryDirectory(dir=self.output) as tmp:
            work = Path(tmp)
            info = self.run(['pdfinfo', str(pdf)], work, 'info')
            log = (self.output / info['log']).read_text(errors='replace')
            pages = re.search(r'^Pages:\s+(\d+)\s*$', log, re.M)
            if info['exit_status'] or not pages or not 0 < int(pages[1]) <= MAX_PAGES:
                raise ValueError(f'invalid or oversized PDF {pdf}')
            text = self.run(['pdftotext', '-layout', str(pdf), 'text.txt'], work, 'text')
            if text['exit_status'] or not (work / 'text.txt').is_file():
                raise ValueError(f'cannot extract text from {pdf}')
            # Hash raw pixels, never PNG metadata. Limit temporary disk use and
            # bound CPU per process even for image-heavy multi-page papers.
            rasters = []
            for first in range(1, int(pages[1]) + 1, 4):
                last = min(first + 3, int(pages[1]))
                raster = self.run(['pdftoppm', '-r', '72', '-f', str(first), '-l', str(last),
                                   str(pdf), 'page'], work, f'raster-{first}')
                images = sorted(work.glob('page-*.ppm'), key=lambda p: int(p.stem[5:]))
                numbers = [int(path.stem[5:]) for path in images]
                if (raster['exit_status'] or numbers != list(range(first, last + 1))
                        or any(not path.stat().st_size for path in images)):
                    raise ValueError(f'incomplete PDF observation {pdf} on pages {first} to {last}')
                for path in images:
                    rasters.append(digest(path.read_bytes()))
                    path.unlink()
            return {'pdf_sha256': digest(pdf.read_bytes()), 'pages': len(rasters),
                    'text': digest((work / 'text.txt').read_bytes()), 'rasters': rasters}

    def measure(self, project: Path, entry: str, reference: Path | None, latexd: Path | None) -> dict:
        result = {}
        if reference:
            result['reference'] = self.observe(reference, 'reference')
        if latexd:
            internal = shutil.copytree(project, self.output / 'internal')
            output = self.output / 'render-ir'
            run = self.run([str(latexd), 'render-ir', '--root', str(internal), '--input', entry,
                            '--output-dir', str(output)], internal, 'internal')
            result['internal'] = (self.observe(output / 'display-list.pdf', 'internal')
                                  if not run['exit_status'] else None)
        clean = shutil.copytree(project, self.output / 'clean')
        result['clean'] = self.native(clean, entry, 'clean')
        result['internal_vs_reference'] = compare(result.get('internal'), result.get('reference'))
        result['internal_vs_clean'] = compare(result.get('internal'), result['clean'])
        result['clean_vs_reference'] = compare(result['clean'], result.get('reference'))
        parts = split_document((project / entry).read_bytes())
        if not result['clean']:
            return dict(result, status='clean_failed')
        if not parts:
            return dict(result, status='unsupported_boundary')
        dump = shutil.copytree(project, self.output / 'dump')
        (dump / entry).write_bytes(parts[0])
        result['dump'] = self.native(dump, entry, 'dump')
        if not result['dump']:
            return dict(result, status='dump_failed')
        restored = shutil.copytree(project, self.output / 'restore')
        (restored / entry).write_bytes(parts[1])
        fmt_name = Path(entry).stem + '.fmt'
        try:
            with (dump / fmt_name).open('rb') as source, (restored / fmt_name).open('xb') as target:
                shutil.copyfileobj(source, target)
        except OSError as error:
            self.errors.append({'lane': 'restore', 'error': f'cannot copy {fmt_name}: {error}'})
            return dict(result, restore=None, status='restore_failed')
        result['restore'] = self.native(restored, entry, 'restore',
                                        expected_format_sha256=result['dump']['format_sha256'])
        if not result['restore']:
            return dict(result, status='restore_failed')
        match = compare(result['clean'], result['restore'])
        # A restore must account for file effects on all three native lanes.
        # Absent observations and empty effect inventories are distinct.
        if match is None or any(not isinstance(result[lane].get('effects'), dict)
                                for lane in ('clean', 'dump', 'restore')):
            self.errors.append({'lane': 'restore_vs_clean', 'error': 'incomplete native observations'})
            return dict(result, restore_vs_clean=None, status='incomplete_observation')
        result['restore_vs_clean'] = match
        if all(match.values()) and not result['dump']['effects']:
            return dict(result, status='match')
        differences = restore_differences(result['clean'], result['restore'], result['dump'])
        return dict(result, status='mismatch', restore_differences=differences)


def measure_case(args):
    root, latexd, (name, project, entry, reference) = args
    with tempfile.TemporaryDirectory(dir=root) as work:
        probe = Documents(Path(work))
        case = probe.measure(project, entry, reference, latexd)
        case['cohort'] = 'cc0' if reference else 'texlive'
        case['commands'] = [{k: v for k, v in command.items() if k not in ('log', 'pid')}
                            for command in probe.commands]
        case['inputs'] = sorted(probe.inputs)
        case['observation_errors'] = probe.errors
        return name, case, probe.inputs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--corpus', type=Path, default=Path('.codex/corpus/cc0'))
    parser.add_argument('--latexd', type=Path, help='also measure the internal render-ir PDF')
    parser.add_argument('--output', type=Path, required=True, help='fresh private report directory')
    parser.add_argument('--capture', action='store_true', help='record a candidate profile instead of verifying')
    parser.add_argument('--jobs', type=int, choices=[1, 2], default=1)
    args = parser.parse_args()
    os.umask(0o077)
    output = args.output.resolve()
    output.mkdir(parents=True)
    latexd = args.latexd.resolve() if args.latexd else None
    report = {'cases': {}}
    lock = {'profile': profile(), 'documents': {}}
    expected = None if args.capture else json.loads(LOCK.read_text())
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        root = Path(tmp)
        if latexd:
            latexd = shutil.copy(latexd, root / 'latexd')
            report['latexd_sha256'] = digest(latexd.read_bytes())
        cases = list(prepare(args.corpus.resolve(), root))
        for name, project, entry, reference in cases:
            lock['documents'][name] = {'entry': entry, 'project_sha256': identity(inventory(project)),
                                       'reference_sha256': digest(reference.read_bytes()) if reference else None}
        if expected is not None and any(expected.get(k) != v for k, v in lock.items()):
            raise SystemExit('document or TeX profile drift before execution')
        inputs = {}
        jobs = [(root, latexd, case) for case in cases]
        with ProcessPoolExecutor(max_workers=args.jobs) as pool:
            results = pool.map(measure_case, jobs) if args.jobs > 1 else map(measure_case, jobs)
            for name, case, observed in results:
                for path, sha256 in observed.items():
                    record_input(inputs, path, sha256)
                report['cases'][name] = case
                (output / 'partial.json').write_text(json.dumps(report))
                print(name, case['status'], flush=True)
    if profile() != lock['profile']:
        raise SystemExit('TeX profile drift during execution')
    lock['observed_inputs_sha256'] = identity(inputs)
    report['observed_inputs'] = inputs
    report['summary'] = {group: Counter(case['status'] for case in report['cases'].values()
                                        if case['cohort'] == group) for group in ('cc0', 'texlive')}
    for filename, data in [('profile.json', lock), ('report.json', report)]:
        (output / filename).write_text(json.dumps(data, sort_keys=True, indent=2) + '\n')
    (output / 'partial.json').unlink()
    if expected is not None and expected != lock:
        raise SystemExit('TeX readset drift')


if __name__ == '__main__':
    main()
