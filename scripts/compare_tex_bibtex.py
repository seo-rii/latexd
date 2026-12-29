#!/usr/bin/env python3
"""Compare the tex-bibtex crate with an installed BibTeX.

    compare_tex_bibtex.py [--record] CASE.aux ...
    compare_tex_bibtex.py --styles [STYLE.bst ...]
    compare_tex_bibtex.py --corpus SOURCES AUXFILES
    compare_tex_bibtex.py [--styles [STYLE.bst ...]] --fuzz COUNT [--seed N]

Both programs run on copies of the same files. The .bbl files must have the same
bytes, the .blg files the same lines without sizes and statistics, and the exit
status must be the same. A style that exhausts the reference program's resources
must produce a fatal error in tex-bibtex. This checks error handling only. These
cases are excluded from output matches and never replace recorded files.

The first form takes .aux files with their .bst and .bib files next to them. With
`--record`, what BibTeX wrote goes to CASE.bbl and CASE.blg. The test
`tests/cases.rs` reads these files, so it needs no TeX installation.

`--styles` runs all styles of the TeX installation, or the given ones, on a database
that this script makes. `--corpus` runs the documents of a directory with one
directory for each paper; AUXFILES has the .aux files of pdfTeX in the same layout.
`--fuzz` makes broken databases, styles and .aux files. The same seed makes the same
files. With `--styles`, it makes random changes in these styles and their database.
"""

from __future__ import annotations

import argparse
import difflib
import os
import random
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from pathlib import Path

# The limit callback runs after fork. Import before starting worker threads.
# Pure comparison tests can still import this module on other systems.
if os.name == "posix":
    import resource

ROOT = Path(__file__).resolve().parent.parent
CASES = ROOT / "crates/tex-bibtex/tests/cases"
# Seconds after which a style counts as endless.
PATIENCE = 6


@dataclass
class Case:
    name: str
    aux: str
    files: dict[str, bytes] = field(default_factory=dict)


@dataclass
class Result:
    # None if the program did not end or crashed.
    status: int | None
    bbl: bytes
    log: list[str]


def normalized(log: bytes) -> list[str]:
    """The messages without what depends on the program and its tables."""
    lines = log.decode("latin-1").split("\n")
    result = []
    for line in lines:
        if line.startswith("You've used "):
            # The statistics end with the line of the last built-in function.
            result.append(None)
        elif result and result[-1] is None:
            if line.startswith("write$ -- "):
                result.pop()
        elif not (
            line.startswith(("This is BibTeX, ", "Capacity: ", "Reallocated "))
            or re.fullmatch(r"Field filled up at \d+, reallocating\.", line)
        ):
            result.append(line)
    return [line for line in result if line is not None]


def limit_resources() -> None:
    resource.setrlimit(resource.RLIMIT_CPU, (PATIENCE, PATIENCE))
    resource.setrlimit(resource.RLIMIT_AS, (2 << 30, 2 << 30))
    resource.setrlimit(resource.RLIMIT_FSIZE, (200 << 20, 200 << 20))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


def run(command: list[str], case: Case, good: tuple[int, ...]) -> Result:
    with tempfile.TemporaryDirectory() as directory:
        folder = Path(directory)
        for name, data in case.files.items():
            path = folder / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        # Only the files of the case, and the same limit of the memory for both.
        environment = dict(os.environ, BSTINPUTS=".", BIBINPUTS=".", max_strings="200000",
            texmf_casefold_search="0")
        try:
            status = subprocess.run(
                [*command, case.aux],
                cwd=folder,
                env=environment,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
                timeout=20 * PATIENCE,
                preexec_fn=limit_resources,
            ).returncode
        except subprocess.TimeoutExpired:
            status = None

        def read(suffix: str) -> bytes:
            path = (folder / case.aux).with_suffix(suffix)
            return path.read_bytes()[: 100 << 20] if path.exists() else b""

        bbl, blg = read(".bbl"), read(".blg")
    return Result(status if status in good else None, bbl, normalized(blg))


def compare(case: Case, args: argparse.Namespace) -> tuple[list[str], bool, int]:
    """The differences, whether BibTeX did not end, and its .bbl size."""
    reference = run(["bibtex"], case, (0, 1, 2, 3))
    if args.record and reference.status not in (None, 3):
        target = args.files_by_name[case.name]
        target.with_suffix(".bbl").write_bytes(reference.bbl)
        text = "\n".join(reference.log)
        target.with_suffix(".blg").write_text(text, encoding="latin-1", newline="")
    ours = run([str(args.binary)], case, (0, 1, 2, 3))
    if ours.status is None:
        return ["tex-bibtex crashed or did not end"], reference.status in (None, 3), 0
    if reference.status in (None, 3):
        # A style that does not end, that calls itself until the stack is full, or that
        # needs too much memory. The limits are not the same.
        good = ours.status == 3
        return [] if good else [f"status {ours.status}, but BibTeX did not end"], True, 0
    problems = []
    if reference.status != ours.status:
        problems.append(f"status {ours.status} instead of {reference.status}")
    pairs = (
        (reference.bbl.decode("latin-1").split("\n"), ours.bbl.decode("latin-1").split("\n")),
        (reference.log, ours.log),
    )
    for (want, got), suffix in zip(pairs, ("bbl", "blg")):
        names = f"{suffix} of BibTeX", f"{suffix} of tex-bibtex"
        problems += difflib.unified_diff(want, got, *names, lineterm="", n=1)
    return problems, False, len(reference.bbl)


def read_case(aux: Path) -> Case:
    """An .aux file with the styles and databases next to it."""
    files = {
        path.name: path.read_bytes()
        for path in aux.parent.iterdir()
        if path.suffix in (".aux", ".bst", ".bib")
    }
    return Case(aux.stem, aux.name, files)


def find(name: str) -> bytes | None:
    """A file of the TeX installation."""
    command = ["kpsewhich", name]
    path = subprocess.run(command, capture_output=True, check=False, text=True).stdout.strip()
    return Path(path).read_bytes() if path else None


# --- (a) all styles ---------------------------------------------------------------------


NAMES = [
    "Ada Lovelace",
    "Ludwig van Beethoven",
    "van der Berg, Jan",
    "de la Vall{\\'e}e Poussin, Jr., Charles Louis Xavier Joseph",
    "Jean-Paul Sartre",
    "J.-P. Serre",
    "{Barnes and Noble, Inc.}",
    "{\\'E}mile Zola",
    "{\\O}ystein Ore",
    "Per Brinch Hansen",
    "Maria Skłodowska-Curie",
    "Donald~E. Knuth",
    "P{\\'a}l Erd{\\H o}s",
    "others",
    "von Neumann, John",
    "Aristotle",
    "Charles {de Gaulle}",
    "{\\relax Ch}ristos H. Papadimitriou",
    "Peter O'Neil",
    "H.-W. {von} Ranke",
    "Smith III, John",
    "Kim, Jr., Min-jun",
    "d'Ormesson, Jean",
    "{{\\'A}}lvarez, {\\'I}{\\~n}igo",
    "Ho Thi Minh and others",
]
WORDS = (
    "a on the of Proof theorem {TeX} {\\TeX} {\\'e}tude {\\\"U}ber NP-complete $x^2$ "
    "{$\\alpha$}-decay GPU: Colon: na{\\\"\\i}ve {W}orld-wide IEEE \\& co 3{D} "
    "it's ``quoted'' ``Is it?'' Why? Stop! 100\\% re-use {\\ss}tra{\\ss}e {\\OE}uvre"
).split()
TYPES = (
    "article book booklet conference inbook incollection inproceedings manual "
    "mastersthesis misc phdthesis proceedings techreport unpublished online electronic "
    "patent www thesis standard software dataset collection report Unknown"
).split()
FIELDS = (
    "address annote author booktitle chapter edition editor howpublished institution "
    "journal key month note number organization pages publisher school series title type "
    "volume year url doi eprint isbn issn abstract keywords archiveprefix primaryclass "
    "lastchecked language date eid numpages urldate translator"
).split()


def style_field(random: random.Random, name: str, index: int) -> str:
    words = lambda low, high: " ".join(random.choices(WORDS, k=random.randint(low, high)))
    match name:
        case "author" | "editor" | "translator":
            people = random.choice([1, 1, 1, 2, 2, 3, 4, 8, 12])
            value = " and ".join(random.choices(NAMES, k=people))
        case "year":
            value = random.choice(["1999", "2005", "2020", "1987a", "in press", "{\\noop{x}}2001"])
        case "month":
            return random.choice(["jan", "feb", "jun # \"~3\"", "dec", "{May}", "sep"])
        case "pages":
            value = random.choice(["1--10", "17", "3-5", "100+", "1,3,5", "S1--S12", "e12345"])
        case "volume" | "number" | "chapter" | "eid" | "numpages":
            value = str(random.randint(1, 400))
        case "edition":
            value = random.choice(["Second", "third", "2nd", "2"])
        case "key":
            value = f"Key {index}"
        case "date" | "urldate" | "lastchecked":
            value = "2020-01-02"
        case "url":
            value = f"http://example.org/~x/a_b/{index}?q=%7E&long=" + "z" * random.choice([3, 60])
        case "doi":
            value = f"10.1000/{index}.a(b)c;1"
        case "eprint":
            value = random.choice(["1234.56789", "math/0102030", "hep-th/9901001v2"])
        case "archiveprefix":
            value = "arXiv"
        case "title" | "booktitle" | "note" | "annote" | "abstract":
            value = words(1, 14)
        case _:
            value = words(1, 4)
    return "{" + value + "}"


def style_database(seed: int) -> bytes:
    """Entries of all types with many different sets of fields."""
    random_ = random.Random(seed)
    entries = [
        "@preamble{ \"\\newcommand{\\noop}[1]{}\" # \" % \" }",
        "@string{shared = \"Shared {S}eries\"}",
    ]
    index = 0
    for kind in TYPES:
        for density in (1.0, 0.7, 0.4, 0.15):
            index += 1
            names = [name for name in FIELDS if random_.random() < density]
            if density == 1.0:
                # Most styles want either authors or editors.
                names.remove(random_.choice(["author", "editor"]))
            lines = [f"  {name} = {style_field(random_, name, index)}" for name in names]
            if random_.random() < 0.2:
                lines.append("  crossref = {parent" + random_.choice("abc") + "}")
            if random_.random() < 0.2:
                lines.append("  series = shared # { and more}")
            entries.append(f"@{kind}{{k{index}:{kind},\n" + ",\n".join(lines) + "\n}")
    for name in "abc":
        kind = random_.choice(["proceedings", "book"])
        fields = ("title", "booktitle", "editor", "year", "publisher", "address")
        lines = [f"  {name_} = {style_field(random_, name_, index)}" for name_ in fields]
        entries.append(f"@{kind}{{parent{name},\n" + ",\n".join(lines) + "\n}")
    return "\n\n".join(entries).encode() + b"\n"


def style_cases(paths: list[Path]) -> list[Case]:
    if not paths:
        roots = subprocess.run(
            ["kpsewhich", "--expand-path=$TEXMF"], capture_output=True, check=True, text=True
        ).stdout.strip()
        found = [path for root in roots.split(":") for path in Path(root).rglob("*.bst")]
        paths = sorted({path.resolve() for path in found})
    database = style_database(1)
    keys = re.findall(rb"@\w+\{([^,\s]+),", database)
    aux = b"\\relax\n\\citation{" + b",".join(keys[::-1]) + b"}\n\\bibdata{all}\n"
    cases = []
    for path in paths:
        files = {"all.bib": database, "style.bst": path.read_bytes()}
        files["job.aux"] = aux + b"\\bibstyle{style}\n"
        cases.append(Case(f"{path.parent.name}/{path.name}", "job.aux", files))
    return cases


# --- (b) documents ----------------------------------------------------------------------


def corpus_cases(sources: Path, aux_files: Path) -> list[Case]:
    """Every .aux file that asks for a bibliography."""
    cases = []
    for paper in sorted(path.name for path in aux_files.iterdir() if path.is_dir()):
        files = {}
        for folder in (sources / paper, aux_files / paper):
            for path in folder.rglob("*"):
                if path.suffix in (".aux", ".bib", ".bst") and path.is_file():
                    files[str(path.relative_to(folder))] = path.read_bytes()
        for name, data in sorted(files.items()):
            style = re.search(rb"^\\bibstyle\{(.*)\}", data, re.M)
            if not name.endswith(".aux") or not style:
                continue
            wanted = [style[1].decode("latin-1") + ".bst"]
            databases = re.search(rb"^\\bibdata\{(.*)\}", data, re.M)
            if databases:
                wanted += [
                    base.removesuffix(".bib") + ".bib"
                    for base in databases[1].decode("latin-1").split(",")
                ]
            extra = {}
            for file in wanted:
                if file not in files and (content := find(file)) is not None:
                    extra[file] = content
            # BibTeX runs in the main directory of a paper.
            cases.append(Case(f"{paper}/{name}", name, files | extra))
    return cases


# --- (c) broken files -------------------------------------------------------------------


NASTY = [
    "{", "}", "\"", "#", "%", "'", "(", ")", ",", "=", "\\", "@", "~", "-", " ", "\t", "\n",
    "\r\n", "\n\n", "  ", "{}", "{{", "}}", "{\\", "{\\'", "\\'", "{\\oe}", "{\\AA ", ":", ": ",
    ".", "?", "!", "0", "1", "#1", "#-2", "\xe9", "\xff", "\x80", "\x01", "\x7f", "\x0c", " and ",
    " AND ", "and", " others", ", ", ",,", "a", "B", "$", "*", "''", "x" * 90, "y z " * 30, "@string{",
    "@comment{", "@preamble{", "@book{", "crossref={k1},", "crossref = k2,", "title = ", "\0",
]  # fmt: skip


def mutate(random: random.Random, text: str, changes: int) -> str:
    for _ in range(changes):
        at = random.randrange(len(text) + 1)
        match random.randrange(6):
            case 0:
                text = text[:at] + text[at + 1 :]
            case 1:
                text = text[:at] + random.choice(NASTY) + text[at:]
            case 2:
                text = text[:at] + random.choice(NASTY) + text[at + 1 :]
            case 3:
                # Move a piece to another place.
                end = at + random.randint(1, 30)
                piece, text = text[at:end], text[:at] + text[end:]
                to = random.randrange(len(text) + 1)
                text = text[:to] + piece + text[to:]
            case 4:
                text = text[:at] + text[at + random.randint(1, 30) :]
            case 5:
                text = text[:at] + text[at : at + random.randint(1, 60)] + text[at:]
    return text


def random_text(random: random.Random, pieces: int) -> str:
    """Text whose braces match most of the time."""
    parts, depth = [], 0
    for _ in range(random.randrange(pieces)):
        part = random.choice([*NASTY[:-9], *WORDS, *NAMES[:12], "x", "Yy", "zz", "Von"])
        for char in part:
            depth += (char == "{") - (char == "}")
        if depth < 0:
            depth = 0
            part = part.replace("}", "")
        parts.append(part)
        if random.random() < 0.7:
            parts.append(random.choice([" ", " ", " ", "~", "-", ""]))
    return "".join(parts) + "}" * depth


def random_database(random: random.Random) -> str:
    names = "address author editor journal month note number pages title year other".split()
    entries = []
    for index in range(random.randint(1, 8)):
        lines = []
        for name in random.sample(names, random.randint(0, 6)):
            if random.random() < 0.15:
                name = random.choice(["Title", "crossref", "note", name.upper()])
            value = "{" + random_text(random, 8) + "}"
            if name == "crossref":
                value = "{" + random.choice(["k1", "K2", "k3", "k9"]) + "}"
            for _ in range(random.choice([0, 0, 0, 1, 2])):
                value += random.choice(["#", " # ", "\n#"])
                value += random.choice(["jan", "spaces", "12", "one", "undefined", '" x  y "'])
            lines.append(f" {name} = {value}")
        kind = random.choice(["article", "book", "Book", "misc", "string", "STRING", "preamble"])
        if kind in ("string", "STRING"):
            entries.append(f"@{kind}{{{random.choice(['one', 'jan'])} = {random_text(random, 4)!r}}}")
            entries[-1] = entries[-1].replace("'", '"')
        elif kind == "preamble":
            entries.append("@preamble{ {" + random_text(random, 5) + "} # one }")
        else:
            key = random.choice([f"k{index}", f"K{index}", "k1", "k(2)"])
            entries.append(f"@{kind}{{{key},\n" + ",\n".join(lines) + "\n}")
    return random.choice(["\n", "\n\n", " junk ", ""]).join(entries) + random.choice(["\n", ""])


def random_aux(random: random.Random, style: str) -> str:
    lines = ["\\relax"]
    for _ in range(random.randint(1, 5)):
        keys = random.choices(["k0", "k1", "k2", "K3", "k4", "k(2)", "k7", "*"], k=random.randint(1, 3))
        lines.append("\\citation{" + ",".join(keys) + "}")
    lines += [f"\\bibstyle{{{style}}}", "\\bibdata{data}"]
    if random.random() < 0.3:
        random.shuffle(lines)
    return "\n".join(lines) + "\n"


FUNCTIONS = (
    "> < = + - * := add.period$ call.type$ change.case$ chr.to.int$ cite$ duplicate$ empty$ "
    "format.name$ if$ int.to.chr$ int.to.str$ missing$ newline$ num.names$ pop$ preamble$ "
    "purify$ quote$ skip$ stack$ substring$ swap$ text.length$ text.prefix$ top$ type$ "
    "warning$ while$ width$ write$"
).split()
VARIABLES = "title author year n label i s sort.key$ entry.max$ global.max$ crossref".split()


def random_code(random: random.Random, known: list[str], size: int, depth: int = 0) -> str:
    words = []
    for _ in range(random.randint(0, size)):
        match random.randrange(12):
            case 0 | 1 | 2:
                words.append(random.choice(FUNCTIONS))
            case 3 | 4:
                words.append(random.choice(VARIABLES))
            case 5:
                words.append("'" + random.choice(VARIABLES + FUNCTIONS + known))
            case 6 | 7:
                words.append(f"#{random.choice([0, 1, 2, 3, -1, -2, 65, 1000, 2147483647])}")
            case 8 | 9:
                text = random_text(random, 4).replace('"', "").replace("\n", " ")
                words.append(f'"{text}"')
            case 10 if depth < 3:
                words.append("{ " + random_code(random, known, size // 2, depth + 1) + " }")
            case 11 if known:
                words.append(random.choice(known))
        # Pairs that make sense, so that not everything ends with an error.
        if random.random() < 0.25:
            words.append(
                random.choice(
                    [
                        f"'{random.choice(['s', 'label', 'sort.key$'])} :=",
                        f"#{random.randint(-1, 9)} '{random.choice(['i', 'n'])} :=",
                        "author #1 \"{ff }{vv }{ll}{, jj}\" format.name$",
                        f"\"{random.choice('utlx')}\" change.case$",
                        "duplicate$ missing$ { pop$ \"none\" } 'skip$ if$ write$",
                        "write$ newline$",
                        "i #1 + 'i :=",
                        "{ i #3 < } { i #1 + 'i := cite$ write$ } while$",
                    ]
                )
            )
        words.append(random.choice(["", "", "", "", "\n"]))
    return " ".join(words)


def random_style(random: random.Random) -> str:
    parts = [
        "ENTRY { title author year } { n } { label }",
        "INTEGERS { i }",
        "STRINGS { s }",
        'MACRO {jan} {"January"}',
    ]
    known: list[str] = []
    for name in ("one", "two", "article", "book", "default.type", "last"):
        parts.append(f"FUNCTION {{{name}}}\n{{ {random_code(random, known, 14)} }}")
        known.append(name)
    parts.append("READ")
    for _ in range(random.randint(1, 5)):
        command = random.choice(["EXECUTE", "ITERATE", "ITERATE", "REVERSE", "SORT"])
        parts.append(command if command == "SORT" else f"{command} {{{random.choice(known)}}}")
    return "\n\n".join(parts) + "\n"


CALLS = (
    '#1 "{ff}|{vv}|{ll}|{jj}" format.name$',
    '#2 "{f.}|{v.}|{ll~}|{j{}}" format.name$',
    "num.names$ int.to.str$",
    '"u" change.case$',
    '"l" change.case$',
    '"t" change.case$',
    "purify$",
    "width$ int.to.str$",
    "text.length$ int.to.str$",
    "#3 text.prefix$",
    "#2 #3 substring$",
    "#-2 #3 substring$",
    "add.period$",
    "empty$ int.to.str$",
)
# Parts of texts, and groups of the function `format.name$`.
PIECES = (
    r"{ } { } \ {\ a b A B \oe \OE \i \j \ss \aa \AA \L \o \x \ae {\'e} {\'{E}} {\relax~A} ~ - , : . ! "
    "? ' 1 \xe9 \xc9 $ and # % & _ / \x01 \x7f"
).split() + [" ", " ", " ", "  ", "\t", ": ", " and ", " And ", " von ", "{\\ae b}"]
GROUPS = (
    "{f.} {f} {f~} {ff~} {ff~~} {f~~} {~f} {~~f~~} {ff} {vv~} {v~} {vv} {l~} {ll~} {ll} {l} {l.~} "
    "{jj~} {~~} {~} {} {f{}} {f{~}} {f{~~}~} {v{-}~} ~ ~~ x {{l}ll} {ll{}~} {ff{~}~~}"
).split()


def random_calls(random: random.Random) -> str:
    """A style that calls functions with random texts."""
    code = []
    for _ in range(60):
        text = "".join(random.choices(PIECES, k=random.randint(0, 9)))
        call = random.choice(CALLS)
        if random.random() < 0.3:
            text = random.choice(NAMES)
            call = f'#1 "{"".join(random.choices(GROUPS, k=random.randint(1, 4)))}" format.name$'
        text = text.replace('"', "")
        code.append(f'"{text}" {call} "<" swap$ * ">" * write$ newline$')
    code = "\n".join(code)
    return f"ENTRY {{title}} {{}} {{}}\nREAD\nFUNCTION {{x}}\n{{ {code} }}\nEXECUTE {{x}}\n"


def fuzz_case(seed: int) -> Case:
    random_ = random.Random(seed)
    kind = ("bib", "style", "bst", "calls", "aux", "bib")[seed % 6]
    functions = (CASES / "functions.bst").read_text()
    database = random_database(random_)
    style = random_style(random_) if kind == "style" else functions
    aux = random_aux(random_, "test")
    changes = random_.choice([0, 1, 1, 2, 3, 6])
    if kind == "bib":
        database = mutate(random_, database, changes)
    elif kind == "calls":
        style = random_calls(random_)
    elif kind == "aux":
        aux = mutate(random_, aux, changes)
    elif kind == "bst":
        style = mutate(random_, functions, 1 + changes)
    encode = lambda text: text.encode("latin-1", "replace")
    files = {"job.aux": encode(aux), "test.bst": encode(style), "data.bib": encode(database)}
    return Case(f"{kind} {seed}", "job.aux", files)


def changed_style(cases: list[Case], seed: int) -> Case:
    """One of the cases with a broken style, and sometimes a broken database."""
    random_ = random.Random(seed)
    case = random_.choice(cases)
    files = dict(case.files)
    for name in ("style.bst", random_.choice(["style.bst", "all.bib"])):
        text = mutate(random_, files[name].decode("latin-1"), random_.choice([1, 2, 4]))
        files[name] = text.encode("latin-1", "replace")
    return Case(f"{case.name} {seed}", case.aux, files)


# ----------------------------------------------------------------------------------------


def shown(line: str) -> str:
    return re.sub(r"[\x00-\x08\x0b-\x1f\x7f-\x9f]", "?", line)[:300]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("files", nargs="*", type=Path)
    parser.add_argument("--record", action="store_true", help="write the expected results")
    parser.add_argument("--styles", action="store_true", help="run styles, by default all")
    parser.add_argument("--corpus", nargs=2, type=Path, metavar=("SOURCES", "AUXFILES"))
    parser.add_argument("--fuzz", type=int, metavar="COUNT", help="run broken files")
    parser.add_argument("--seed", type=int, default=0, help="number of the first broken file")
    parser.add_argument("--binary", type=Path, help="the example program bibtexrun")
    parser.add_argument("--keep", type=Path, help="copy the files of cases that differ")
    parser.add_argument("--lines", type=int, default=40, help="lines to show for each case")
    parser.add_argument("--jobs", type=int, default=3)
    args = parser.parse_args()
    if args.binary is None:
        subprocess.run(
            ["cargo", "build", "-q", "--release", "-p", "tex-bibtex", "--example", "bibtexrun"],
            cwd=ROOT,
            check=True,
        )
        target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
        args.binary = target / "release/examples/bibtexrun"
    args.binary = args.binary.resolve()
    if args.styles:
        cases = style_cases([path.resolve() for path in args.files])
        if args.fuzz:
            seeds = range(args.seed, args.seed + args.fuzz)
            cases = [changed_style(cases, seed) for seed in seeds]
    elif args.corpus:
        cases = corpus_cases(*args.corpus)
    elif args.fuzz:
        cases = [fuzz_case(seed) for seed in range(args.seed, args.seed + args.fuzz)]
    else:
        args.files_by_name = {path.stem: path for path in args.files}
        cases = [read_case(path) for path in args.files]
    args.record = args.record and hasattr(args, "files_by_name")
    matched = failed = endless = empty = 0
    with ThreadPoolExecutor(args.jobs) as pool:
        results = pool.map(lambda case: compare(case, args), cases)
        for case, (problems, stopped, size) in zip(cases, results):
            endless += stopped
            failed += bool(problems)
            if not problems and not stopped:
                matched += 1
                empty += size == 0
            if problems or not args.fuzz:
                result = "differs" if problems else "fatal" if stopped else "same   "
                print(f"{result} {case.name} ({size} bytes)")
            for line in problems[: args.lines]:
                print("   ", shown(line))
            if len(problems) > args.lines:
                print(f"    ... {len(problems) - args.lines} more lines")
            if problems and args.keep:
                for name, data in case.files.items():
                    path = args.keep / case.name.replace("/", "_").replace(" ", "_") / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_bytes(data)
    print(f"{matched} of {len(cases)} cases give the same result")
    if empty:
        print(f"{empty} of them have an empty .bbl file")
    if endless:
        print(f"BibTeX failed fatally or did not end in {endless} cases")
    return int(failed > 0)


if __name__ == "__main__":
    sys.exit(main())
