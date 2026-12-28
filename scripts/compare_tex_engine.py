#!/usr/bin/env python3
"""Compare the tex-engine crate with an installed pdfTeX.

    compare_tex_engine.py [--record] [--format plain|latex|none] FILE.tex ...

Every file runs in both programs from the same input. The transcripts must be
equal except for the banner and the memory statistics, and the DVI files must
have the same bytes. With `--record`, the transcript of pdfTeX and the MD5 sum
of its DVI file are written to FILE.log, next to the program. The test
`tests/programs.rs` reads these files, so it needs no TeX installation.
"""

from __future__ import annotations

import argparse
import difflib
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EPOCH = "1000000000"


def normalized(log: bytes) -> list[str]:
    """The transcript without what depends on the program and its memory."""
    lines = log.decode("latin-1").splitlines()
    while lines and not lines[0].startswith("**"):
        del lines[0]
    result = []
    skipping = False
    for line in lines[1:]:
        if line.startswith("Here is how much of"):
            skipping = True
        elif skipping and not line.startswith(" "):
            skipping = False
        if not skipping and line.strip() != "":
            result.append(line.rstrip())
    return result


def run_reference(source: Path, out: Path, form: str) -> None:
    command = ["pdftex", "-interaction=nonstopmode", "-output-format=dvi"]
    command += ["-ini", "-etex"] if form == "none" else [f"-fmt={reference_format(form)}"]
    environment = dict(os.environ, SOURCE_DATE_EPOCH=EPOCH, FORCE_SOURCE_DATE="1")
    # A program that does not end is an error in the program.
    subprocess.run(
        [*command, source.name],
        cwd=out,
        env=environment,
        stdout=subprocess.DEVNULL,
        stdin=subprocess.DEVNULL,
        check=False,
        timeout=60,
    )


def reference_format(form: str) -> str:
    return {"plain": "pdftex", "latex": "pdflatex"}.get(form, form)


def run_engine(source: Path, out: Path, form: str, binary: Path, formats: Path) -> None:
    command = [str(binary), "--dir", str(out), "--out", str(out), "--epoch", EPOCH]
    command += ["--ini"] if form == "none" else ["--fmt", str(formats / f"{form}.fmt")]
    result = subprocess.run(
        [*command, source.name], capture_output=True, check=False, timeout=300
    )
    if b"panicked" in result.stderr:
        sys.stderr.write(result.stderr.decode())


def compare(source: Path, args: argparse.Namespace) -> list[str]:
    with tempfile.TemporaryDirectory() as directory:
        reference, engine = Path(directory, "reference"), Path(directory, "engine")
        for folder in (reference, engine):
            folder.mkdir()
            shutil.copy(source, folder)
        run_reference(source, reference, args.format)
        name = source.stem

        def read(folder: Path, suffix: str) -> bytes:
            path = folder / (name + suffix)
            return path.read_bytes() if path.exists() else b""

        want_log, want_dvi = normalized(read(reference, ".log")), read(reference, ".dvi")
        if args.record:
            digest = hashlib.md5(want_dvi).hexdigest() if want_dvi else "none"
            text = "\n".join([*want_log, f"MD5 of the DVI file: {digest}", ""])
            source.with_suffix(".log").write_text(text, encoding="latin-1")
        run_engine(source, engine, args.format, args.binary, args.formats)
        got_log, got_dvi = normalized(read(engine, ".log")), read(engine, ".dvi")
        if args.keep:
            for folder in (reference, engine):
                target = args.keep / name / folder.name
                target.mkdir(parents=True, exist_ok=True)
                for path in folder.iterdir():
                    if path.is_file():
                        (target / path.name).write_bytes(path.read_bytes())
    problems = list(
        difflib.unified_diff(want_log, got_log, "pdfTeX", "tex-engine", lineterm="", n=1)
    )
    if want_dvi != got_dvi:
        pairs = zip(want_dvi, got_dvi)
        at = next((i for i, (a, b) in enumerate(pairs) if a != b), "the end")
        problems.append(
            f"DVI: {len(got_dvi)} bytes instead of {len(want_dvi)}, first difference at {at}"
        )
    return problems


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("files", nargs="+", type=Path)
    parser.add_argument("--record", action="store_true", help="write the expected transcripts")
    parser.add_argument("--format", default="none", help="none, plain, latex")
    parser.add_argument("--formats", type=Path, help="directory with our format files")
    parser.add_argument("--binary", type=Path, help="the example program texrun")
    parser.add_argument("--keep", type=Path, help="copy all output files to this directory")
    parser.add_argument("--lines", type=int, default=40, help="lines to show for each file")
    parser.add_argument("--jobs", type=int, default=3)
    args = parser.parse_args()
    if args.binary is None:
        subprocess.run(
            ["cargo", "build", "-q", "--release", "-p", "tex-engine", "--example", "texrun"],
            cwd=ROOT,
            check=True,
        )
        target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
        args.binary = target / "release/examples/texrun"
    if args.format != "none" and args.formats is None:
        parser.error("--format needs --formats")
    failed = 0
    with ThreadPoolExecutor(args.jobs) as pool:
        sources = [path.resolve() for path in args.files]
        for source, problems in zip(sources, pool.map(lambda s: compare(s, args), sources)):
            print(f"{'differs' if problems else 'same   '} {source.name}")
            failed += bool(problems)
            for line in problems[: args.lines]:
                print("   ", re.sub(r"[\x00-\x08\x0b-\x1f\x7f-\x9f]", "?", line))
            if len(problems) > args.lines:
                print(f"    ... {len(problems) - args.lines} more lines")
    print(f"{len(args.files) - failed} of {len(args.files)} programs give the same result")
    return int(failed > 0)


if __name__ == "__main__":
    sys.exit(main())
