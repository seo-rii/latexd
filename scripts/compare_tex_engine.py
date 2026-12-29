#!/usr/bin/env python3
"""Compare the tex-engine crate with an installed pdfTeX.

    compare_tex_engine.py [--record] [--format plain|latex|none] FILE.tex ...

Every file runs in both programs from the same input. The transcripts must be
equal except for the banner and the memory statistics, and the DVI files must
have the same bytes. With `--record`, the transcript of pdfTeX and the MD5 sum
of its DVI file are written to FILE.log, next to the program. The test
`tests/programs.rs` reads these files, so it needs no TeX installation.

With `--pdf`, both programs write PDF. Then the transcripts are compared without
file names and object numbers, the pages as pictures, and page sizes, link areas
and destinations as text. This needs poppler and mutool. `--objects` compares all
objects of the PDF files, too, with the example program pdfdump.

Use --record-pdf for a self-contained PDF test program. This compares the PDF
and all objects, then writes pdfdump's description of the reference to
FILE.pdf.txt on success. No transcript or PDF is saved by this option.

`--program xetex` compares the XeTeX profile with XeTeX: the XDV files, or with
`--pdf` the files of XeTeX and xdvipdfmx. `--program dvipdfmx` is for `\\special`
in documents with 8-bit fonts: there pdfTeX writes the DVI file for xdvipdfmx, and
the engine runs with the same format and executes `\\special` itself. The structure
of the PDF files is read with pypdf.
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
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

Marks = Callable[[Path], list[str]]
ROOT = Path(__file__).resolve().parent.parent
EPOCH = "1000000000"


def normalized(log: bytes, *, keep_width: bool = False) -> list[str]:
    """The transcript without what depends on the program and its memory."""
    lines = log.decode("latin-1").split("\n")
    while lines and not lines[0].startswith("**"):
        del lines[0]
    result = []
    skipping = False
    for line in lines[1:]:
        if line.startswith("Here is how much of") or line == "PDF statistics:":
            skipping = True
        elif skipping and not line.startswith(" "):
            skipping = False
        if not skipping and line.strip() != "":
            # The size of a PDF file differs.
            size = re.match(r"(Output written on .*\.pdf \(.*), \d+ bytes\)\.$", line)
            # without_files joins wrapped lines before dropping filenames.
            # A space at column 79 belongs to that line too.
            if not keep_width or len(line) != 79:
                line = line.rstrip()
            result.append(size[1] if size else line)
    return result


def without_files(lines: list[str]) -> list[str]:
    """Drops what pdfTeX prints about fonts, images and the size of the PDF file."""
    text = ""
    for line in lines:
        # A line of full width goes on in the next one.
        text += line if len(line) == 79 else line + "\n"
    text = re.sub(r"\{[^{}\n]*\.(map|enc)\}", "", text)
    text = re.sub(r"<[^<>\n]*\.(pfb|pfa|ttf|otf|enc)>", "", text)
    text = re.sub(r"<[^<>]*, id=[^<>]*>|<use [^<>]*>", "", text)
    text = re.sub(r"(Output written on .* pages?), .* bytes\)", r"\1)", text)
    text = re.sub(r"\nPDF statistics:(\n .*)*", "", text)
    lines = [re.sub(r"  +", " ", line).strip() for line in text.splitlines()]
    return [line for line in lines if line]


def without_output(lines: list[str]) -> list[str]:
    """The transcript without what the driver in the engine adds."""
    text = "\n".join(lines)
    # Lines of the transcript end after 79 characters.
    text = re.sub(r"\n?xdvipdfmx:warning: (?:.{60}\n(?:.{79}\n)*)?.*\n?", "", text)
    text = text.replace("\n]", "]")
    return [line for line in text.splitlines() if not line.startswith("Output written on")]


def pdf_pages(path: Path, resolution: int) -> list[tuple[int, int, bytes]]:
    """Gray pictures of all pages: width, height, samples."""
    prefix = path.with_suffix("")
    command = ["pdftoppm", "-gray", "-r", str(resolution), str(path), str(prefix)]
    subprocess.run(command, check=True, capture_output=True, timeout=120)
    pages = []
    for picture in sorted(path.parent.glob(prefix.name + "-*.pgm")):
        data = picture.read_bytes()
        header = re.match(rb"P5\s+(\d+)\s+(\d+)\s+255\s", data)
        if not header:
            raise ValueError("invalid grayscale page header")
        width, height = map(int, header.groups())
        pixels = data[header.end():]
        if not width or not height or len(pixels) != width * height:
            raise ValueError("incomplete grayscale page")
        pages.append((width, height, pixels))
        picture.unlink()
    if not pages:
        raise ValueError("PDF renderer produced no pages")
    return pages


def pdf_marks(path: Path) -> list[str]:
    """Rectangles, destinations and annotations, without object numbers."""
    command = ["mutool", "show", "-g", str(path), "grep"]
    shown = subprocess.run(command, check=False, capture_output=True, timeout=60).stdout
    keep = re.compile(r"/Rect|/XYZ|/Fit|/URI|/GoTo|/Title|/MediaBox|/OpenAction|/Names")
    result = []
    for line in shown.decode("latin-1").splitlines():
        line = re.sub(r"\b\d+ 0 R", "R", line.partition(": ")[2])
        if keep.search(line) and "/Contents" not in line.replace("/Contents R", ""):
            result.append(re.sub(r"-?\d+\.\d+", lambda n: f"{float(n[0]):.2f}", line))
    return sorted(result)


def compare_pdf(want: Path, got: Path, resolution: int, marks: Marks) -> list[str]:
    if not want.exists() or not got.exists():
        return [] if want.exists() == got.exists() else [f"PDF only from {(want, got)[got.exists()]}"]
    problems = []
    try:
        with ThreadPoolExecutor(2) as pool:
            wanted, pages = pool.map(lambda path: pdf_pages(path, resolution), (want, got))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        return [f"PDF rendering failed ({type(error).__name__})"]
    if len(wanted) != len(pages):
        problems.append(f"{len(pages)} pages instead of {len(wanted)}")
    for number, (one, two) in enumerate(zip(wanted, pages), 1):
        if one[:2] != two[:2]:
            problems.append(f"page {number}: size {two[:2]} instead of {one[:2]}")
        elif one[2] != two[2]:
            # Rounding moves glyphs by a tiny part of a pixel.
            wrong = sum(abs(a - b) > 64 for a, b in zip(one[2], two[2]))
            ink = sum(value < 128 for value in one[2]) or 1
            if wrong > ink / 200:
                problems.append(f"page {number}: {wrong} pixels differ, {ink} are dark")
    problems += difflib.unified_diff(
        marks(want), marks(got), "PDF of the reference", "PDF of tex-engine", lineterm="", n=0
    )
    return problems


def compare_objects(want: Path, got: Path, binary: Path) -> list[str]:
    """Differences of all objects, except for names of subsets and font files."""
    if not want.exists() or not got.exists():
        return []
    command = [str(binary.with_name("pdfdump")), str(want), str(got)]
    shown = subprocess.run(command, check=True, capture_output=True, timeout=60).stdout
    return shown.decode().splitlines()


def reference_objects(path: Path, binary: Path) -> bytes:
    command = [str(binary.with_name("pdfdump")), str(path)]
    return subprocess.run(command, check=True, capture_output=True, timeout=60).stdout


def structure(path: Path) -> list[str]:
    """What a viewer can use, in a form that does not depend on the writer: page sizes,
    links, destinations, outline and document information."""
    from pypdf import PdfReader
    from pypdf.generic import ArrayObject, DictionaryObject, NullObject

    reader = PdfReader(path)
    pages = {page.indirect_reference.idnum: n for n, page in enumerate(reader.pages, 1)}

    def show(value: object, depth: int = 0) -> str:
        number = getattr(value, "idnum", None)
        if number in pages:
            return f"page {pages[number]}"
        value = value.get_object() if hasattr(value, "get_object") else value
        if depth > 6:
            return "..."
        if isinstance(value, DictionaryObject):
            skipped = ("/Parent", "/P", "/Type", "/Popup")
            entries = sorted((k, v) for k, v in dict.items(value) if k not in skipped)
            return "{" + " ".join(f"{k} {show(v, depth + 1)}" for k, v in entries) + "}"
        if isinstance(value, ArrayObject):
            return "[" + " ".join(show(v, depth + 1) for v in list.__iter__(value)) + "]"
        if isinstance(value, NullObject) or value is None:
            return "null"
        if isinstance(value, (int, float)) and not isinstance(value, bool):
            return f"{float(value):.1f}".replace("-0.0", "0.0")
        if isinstance(value, bytes):
            return repr(value)
        return str(value)

    root = reader.root_object
    names = {}

    def name_tree(node: object) -> None:
        node = node.get_object()
        entries = list(list.__iter__(node.get("/Names", ArrayObject())))
        for key, value in zip(entries[::2], entries[1::2]):
            value = value.get_object()
            if isinstance(value, DictionaryObject):
                value = value.raw_get("/D").get_object()
            names[show(key)] = show(value)
        for kid in node.get("/Kids", []):
            name_tree(kid)

    tree = root.get("/Names", DictionaryObject()).get_object()
    if "/Dests" in tree:
        name_tree(tree["/Dests"])

    def target(value: object) -> str:
        return f"to {names[show(value)]}" if show(value) in names else show(value)

    def what(entry: DictionaryObject) -> str:
        action = entry.get("/A")
        if "/Dest" in entry:
            return target(entry["/Dest"])
        if action is not None and action.get("/S") == "/GoTo":
            return target(action.raw_get("/D"))
        return show(action)

    lines = [f"name {name}: {view}" for name, view in names.items()]
    for number, page in enumerate(reader.pages, 1):
        lines.append(f"page {number}: {show(page.mediabox)} rotated {page.get('/Rotate', 0)}")
        for link in page.get("/Annots", ArrayObject()).get_object():
            link = link.get_object()
            other = DictionaryObject()
            for key, value in dict.items(link):
                if key not in ("/A", "/Dest", "/Rect", "/Type"):
                    other[key] = value
            text = f"{show(link['/Rect'])} {what(link)} {show(other)}"
            lines.append(f"page {number}: annotation {text}")
    outlines = root.get("/Outlines", DictionaryObject()).get_object()

    def items(node: DictionaryObject, depth: int) -> None:
        entry = node.get("/First")
        while entry is not None:
            entry = entry.get_object()
            place = f"outline {'  ' * depth}{show(entry['/Title'])}"
            opened = "open" if entry.get("/Count", 0) > 0 else "closed"
            lines.append(f"{place}: {opened} {what(entry)}")
            items(entry, depth + 1)
            entry = entry.get("/Next")

    items(outlines, 0)
    for key, value in sorted(dict.items(root)):
        if key not in ("/Pages", "/Names", "/Outlines", "/Type", "/Metadata"):
            lines.append(f"catalog {key}: {show(value)}")
    for key, value in sorted((reader.metadata or {}).items()):
        if key not in ("/Producer", "/CreationDate", "/ModDate", "/Creator"):
            lines.append(f"information {key}: {show(value)}")
    return sorted(lines[: len(names)]) + lines[len(names) :]


def run_reference(source: Path, out: Path, args: argparse.Namespace) -> None:
    form, program = args.format, args.program
    # The engine never runs a program, so \write18 is off here too.
    command = ["pdftex", "-interaction=nonstopmode", "-no-shell-escape"]
    if program == "xetex":
        command[0] = "xetex"
        command.append("-no-pdf")
    elif program == "dvipdfmx" or not args.pdf:
        command.append("-output-format=dvi")
    if form == "none":
        command += ["-ini", "-etex"]
        if program != "xetex":
            # The formats of TeX Live print 8-bit characters in this way, too.
            command.append("-translate-file=cp227.tcx")
    else:
        command += [f"-fmt={reference_format(form, program)}"]
    environment = dict(os.environ, SOURCE_DATE_EPOCH=EPOCH, FORCE_SOURCE_DATE="1")

    def run(command: list[str]) -> None:
        # A program that does not end is an error in the program.
        subprocess.run(
            command,
            cwd=out,
            env=environment,
            stdout=subprocess.DEVNULL,
            stdin=subprocess.DEVNULL,
            check=False,
            timeout=60,
        )

    for _ in range(args.runs):
        run([*command, source.name])
    if args.pdf and program != "pdftex":
        # Unused destinations are kept, as in the engine.
        extension = "xdv" if program == "xetex" else "dvi"
        run(["xdvipdfmx", "-q", "-C", "0x10", f"{source.stem}.{extension}"])


def reference_format(form: str, program: str) -> str:
    if program == "xetex":
        return {"plain": "xetex", "latex": "xelatex"}.get(form, form)
    return {"plain": "pdftex", "latex": "pdflatex"}.get(form, form)


def run_engine(source: Path, out: Path, form: str, args: argparse.Namespace) -> None:
    binary, formats = args.binary, args.formats
    command = [str(binary), "--dir", str(out), "--out", str(out), "--epoch", EPOCH]
    if args.program != "pdftex":
        command += ["--program", args.program]
        if not args.pdf:
            command.append("--xdv")
    command += ["--ini"] if form == "none" else ["--fmt", str(formats / f"{form}.fmt")]
    for _ in range(args.runs):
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
            for extra in args.with_file:
                shutil.copy(extra, folder)
        run_reference(source, reference, args)
        name = source.stem

        def read(folder: Path, suffix: str) -> bytes:
            path = folder / (name + suffix)
            return path.read_bytes() if path.exists() else b""

        dvi = ".xdv" if args.program == "xetex" else ".dvi"
        want_log = normalized(read(reference, ".log"), keep_width=args.pdf)
        want_dvi = read(reference, dvi)
        if args.record:
            digest = hashlib.md5(want_dvi).hexdigest() if want_dvi else "none"
            lines = [line.rstrip() for line in want_log]
            text = "\n".join([*lines, f"MD5 of the DVI file: {digest}", ""])
            source.with_suffix(".log").write_text(text, encoding="latin-1")
        run_engine(source, engine, args.format, args)
        got_log = normalized(read(engine, ".log"), keep_width=args.pdf)
        got_dvi = read(engine, dvi)
        if args.pdf and args.program != "pdftex":
            # The other driver writes to the terminal, and its page numbers are not here.
            want_dvi = got_dvi = b""
            want_log, got_log = without_output(want_log), without_output(got_log)
        if args.keep:
            for folder in (reference, engine):
                target = args.keep / name / folder.name
                target.mkdir(parents=True, exist_ok=True)
                for path in folder.iterdir():
                    if path.is_file():
                        (target / path.name).write_bytes(path.read_bytes())
        pdf_problems = []
        if args.pdf:
            want_log, got_log = without_files(want_log), without_files(got_log)
            marks = pdf_marks if args.program == "pdftex" else structure
            files = [folder / f"{name}.pdf" for folder in (reference, engine)]
            pdf_problems = compare_pdf(*files, args.resolution, marks)
            if args.objects:
                pdf_problems += compare_objects(*files, args.binary)
        problems = list(
            difflib.unified_diff(want_log, got_log, "pdfTeX", "tex-engine", lineterm="", n=1)
        )
        if want_dvi != got_dvi:
            pairs = zip(want_dvi, got_dvi)
            at = next((i for i, (a, b) in enumerate(pairs) if a != b), "the end")
            problems.append(
                f"DVI: {len(got_dvi)} bytes instead of {len(want_dvi)}, first difference at {at}"
            )
        if args.record_pdf and not problems and not pdf_problems:
            # Matching failures without output are useful in the general
            # comparison, but must never replace a reference description.
            pdf = reference / f"{name}.pdf"
            if not pdf.is_file():
                return ["no reference PDF to record"]
            description = reference_objects(pdf, args.binary)
            if not description.startswith(b"PDF "):
                return ["cannot describe the reference PDF"]
            source.with_suffix(".pdf.txt").write_bytes(description)
        return problems + pdf_problems


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("files", nargs="+", type=Path)
    parser.add_argument("--record", action="store_true", help="write the expected transcripts")
    parser.add_argument("--record-pdf", action="store_true",
                        help="compare PDF objects and record their reference description")
    parser.add_argument("--format", default="none", help="none, plain, latex")
    parser.add_argument("--program", default="pdftex", choices=("pdftex", "xetex", "dvipdfmx"))
    parser.add_argument("--runs", type=int, default=1, help="how often each program runs")
    parser.add_argument("--with-file", type=Path, action="append", default=[], metavar="FILE",
                        help="another file for the document, such as a picture")
    parser.add_argument("--formats", type=Path, help="directory with our format files")
    parser.add_argument("--pdf", action="store_true", help="compare PDF instead of DVI files")
    parser.add_argument("--objects", action="store_true", help="with --pdf, compare all objects")
    parser.add_argument("--resolution", type=int, default=72, help="of the page pictures")
    parser.add_argument("--binary", type=Path, help="the example program texrun")
    parser.add_argument("--keep", type=Path, help="copy all output files to this directory")
    parser.add_argument("--lines", type=int, default=40, help="lines to show for each file")
    parser.add_argument("--jobs", type=int, default=3)
    args = parser.parse_args()
    if args.record_pdf:
        if (args.record or args.program != "pdftex" or args.format != "none"
                or args.runs != 1 or args.with_file):
            parser.error("--record-pdf needs one pdfTeX INITEX run without --record or --with-file")
        tests = ROOT / "crates/tex-engine/tests/programs"
        for path in args.files:
            source = path.resolve()
            if source.parent not in (tests, tests / "pdf") or not source.match("pdf_*.tex"):
                parser.error("--record-pdf is for pdf_*.tex in tests/programs or tests/programs/pdf")
        args.pdf = args.objects = True
    if args.binary is None:
        subprocess.run(
            ["cargo", "build", "-q", "--release", "-p", "tex-engine", "--examples"],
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
