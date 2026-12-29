#!/usr/bin/env python3
"""Compare the tex-index crate with an installed MakeIndex.

    compare_tex_index.py [--record] CASE.idx ...
    compare_tex_index.py --styles [STYLE.ist ...]
    compare_tex_index.py --fuzz COUNT [--seed N]
    compare_tex_index.py --seeds FILE

Both programs run on copies of the same files. The .ind files must have the same bytes,
the .ilg files too apart from the line with the version, and the exit status must be the
same. A crash or timeout of either program fails the check. Incomplete reference
runs are counted separately and never replace recorded files.

The first form takes .idx files. The file CASE.opt next to one has the options, and the
styles are found there as well. With `--record`, what MakeIndex wrote goes to CASE.ind and
CASE.ilg. The test `tests/cases.rs` reads these files, so it needs no TeX installation.

`--styles` runs all styles of the TeX installation, or the given ones, on entries that
this script makes. `--fuzz` makes entries, styles and options with many mistakes. The
same seed makes the same files. `--seeds` replays a whitespace-separated list
of seed numbers, comparing both programs afresh for each one.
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

ROOT = Path(__file__).resolve().parent.parent
# Seconds after which a program counts as endless.
PATIENCE = 20
SUFFIXES = (".idx", ".glo", ".nlo", ".ist", ".gst", ".log")


@dataclass
class Case:
    name: str
    arguments: list[str]
    files: dict[str, bytes] = field(default_factory=dict)


@dataclass
class Result:
    # None if the program did not end or crashed.
    status: int | None
    ind: bytes
    ilg: bytes


def without_banner(log: bytes) -> bytes:
    """Keep diagnostics, including any page counter warning before the banner."""
    return re.sub(rb"(?m)^This is makeindex, version [0-9][^\r\n]*\r?\n", b"", log, count=1)


def run(program: str, case: Case) -> Result:
    with tempfile.TemporaryDirectory() as directory:
        folder = Path(directory)
        for name, data in case.files.items():
            (folder / name).write_bytes(data)
        environment = dict(os.environ, INDEXSTYLE=".", texmf_casefold_search="0", LC_ALL="C")
        try:
            status = subprocess.run(
                [program, *case.arguments],
                cwd=folder,
                env=environment,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
                timeout=PATIENCE,
            ).returncode
        except subprocess.TimeoutExpired:
            status = None

        def read(suffix: str) -> bytes:
            paths = list(folder.glob(f"*{suffix}"))
            return paths[0].read_bytes() if paths else b""

        ind, ilg = read(".ind"), read(".ilg")
    return Result(status if status in (0, 1) else None, ind, without_banner(ilg))


def compare(case: Case, args: argparse.Namespace) -> tuple[list[str], bool, int]:
    """The differences, whether MakeIndex did not end, and the size of its index."""
    reference = run("makeindex", case)
    ours = run(str(args.binary), case)
    if reference.status is None:
        problems = ["MakeIndex crashed or did not end"]
        if ours.status is None:
            problems.append("tex-index crashed or did not end")
        return problems, True, 0
    if args.record:
        target = args.files_by_name[case.name]
        target.with_suffix(".ind").write_bytes(reference.ind)
        target.with_suffix(".ilg").write_bytes(reference.ilg)
    if ours.status is None:
        return ["tex-index crashed or did not end"], False, 0
    problems = []
    if reference.status != ours.status:
        problems.append(f"status {ours.status} instead of {reference.status}")
    if ours.status:
        # An error message on the terminal, and no output or half of one.
        return problems, False, 0
    for suffix in ("ind", "ilg"):
        want, got = getattr(reference, suffix), getattr(ours, suffix)
        if want != got:
            lines = [data.decode("latin-1").split("\n") for data in (want, got)]
            names = f"{suffix} of MakeIndex", f"{suffix} of tex-index"
            problems += difflib.unified_diff(*lines, *names, lineterm="", n=1)
    return problems, False, len(reference.ind)


def read_case(index: Path) -> Case:
    """An .idx file with its options and the styles next to it."""
    options = index.with_suffix(".opt")
    arguments = options.read_text().split() if options.exists() else []
    files = {index.name: index.read_bytes()}
    for path in index.parent.iterdir():
        if path.name in arguments or path == index.with_suffix(".log"):
            files[path.name] = path.read_bytes()
    more = [] if index.name in arguments else [index.name]
    return Case(index.stem, [*arguments, *more], files)


# --- all styles -------------------------------------------------------------------------


WORDS = (
    "alpha Alpha alphabet beta Beta beta-decay beta~decay gamma Gamma \\TeX \\emph{x} $x$ "
    "+ - * _ 1 2 10 02 3a 2nd {} é ß \"a \"o \"s Öl a a-b ab aB Ab AB zeta Zoo ~ [ ] ^ ` "
    "x\\!y \\\"a \\'e , . : ; ' ( ) & % #"
).split() + ["a b", "a  b", " a", "a ", "a b c", "A b", "ab c", "alpha beta"]


def style_entries(style: str) -> str:
    """Entries with the special characters of a style."""

    def setting(name: str, default: str) -> str:
        found = re.search(rf"^\s*{name}\s+(?:'\\?(.)'|\"((?:[^\"\\]|\\.)*)\")", style, re.M)
        value = (found[1] or found[2]) if found else default
        return value.replace("\\\\", "\\")

    keyword = setting("keyword", "\\indexentry")
    names = ("actual", "@"), ("level", "!"), ("encap", "|"), ("quote", '"')
    actual, level, encap, quote = (setting(*name) for name in names)
    compositor = setting("page_compositor", "-")
    random_ = random.Random(1)
    lines = []
    for number in range(400):
        texts = []
        for _ in range(random_.choice([1, 1, 1, 2, 2, 3])):
            word = random_.choice(WORDS)
            word = "".join(quote + char if char in actual + level + encap else char for char in word)
            if random_.random() < 0.2:
                word += actual + "\\textit{" + word + "}"
            texts.append(word)
        key = level.join(texts)
        wrap = random_.choice(["", "", "", "", "textbf", "see{x}", "(", ")"])
        page = random_.choice([str(number // 9 + 1)] * 5 + ["iv", "x", f"2{compositor}{number}"])
        lines.append(f"{keyword}{{{key}{encap + wrap if wrap else ''}}}{{{page}}}\n")
    return "".join(lines)


def style_cases(paths: list[Path]) -> list[Case]:
    if not paths:
        roots = subprocess.run(
            ["kpsewhich", "--expand-path=$TEXMF"], capture_output=True, check=True, text=True
        ).stdout.strip()
        found = [
            path
            for root in roots.split(":")
            for suffix in ("*.ist", "*.gst")
            for path in Path(root).rglob(suffix)
        ]
        paths = sorted({path.resolve() for path in found})
    cases = []
    for path in paths:
        style = path.read_bytes()
        entries = style_entries(style.decode("latin-1")).encode("latin-1", "replace")
        for options in ([], ["-c"], ["-l"], ["-g"], ["-r", "-p", "7"]):
            arguments = [*options, "-s", "style.ist", "job.idx"]
            files = {"job.idx": entries, "style.ist": style}
            name = f"{path.parent.name}/{path.name} {' '.join(options)}"
            cases.append(Case(name, arguments, files))
    return cases


# --- random files -----------------------------------------------------------------------


NASTY = [
    "{", "}", "\"", "@", "|", "!", "\\", "(", ")", "-", " ", "  ", "\t", "\n", "\r\n", "\r", "%",
    "\\indexentry", "\\indexentry{", "}{", "|(", "|)", "|see{", "\"@", "\"!", "\"\"", "\\\"", "\\!",
    "'", "~", "^", "[", "0", "1", "9", "a", "A", "z", "Z", "i", "v", "x", "c", "I", "X", "\xe9",
    "\xff", "\x80", "\x01", "\x7f", "\x0c", "x" * 70, "{}", ", ", "\\n", "=", "+", "*",
]  # fmt: skip
KEYS = (
    "a A b B aa ab aB Ab AB abc abC a-b a_b a1 a10 a9 1 2 9 10 01 007 1a 1b 10a 1- - + +a +A +b "
    "\\alpha $x$ {a} {A}b \\textbf{x} a~b ~ ^ [ ` _a . .5 1.5 \xe9 \xc9 \xe9a \xffa zz z \x01 \x7f"
).split() + ["a b", "a  b", "a B", "a bc", "A b", " a", "a ", " ", "  ", "a\tb", "b a", "1 ", " 1"]
KEYS += ["{a b}", "a {b}", "a b c", "ab c", "a bc d", "4294967297", "2147483648", "99999999999"]
ENCAPS = ["b", "b", "bf", "see{x}", "see{a b}", "x{y}z", "\\bf", "B", ""]
PAGES = (
    "i ii iii iv v vi x xi l c d m a b c d e i A B C D I II III IV V X L aa ab ic iix xz a1 1a 1.2 "
    "0 00 01 1 2 3 10026 20000 2147483648 4294967297 1-1 1-2 1-3 2-1 2-2 1-a 1-b 1-i 1-ii a-1 A-1 "
    "A-2 A-3 ii-3 1-1-1 1-1-2 1-2-3 1- -1 1--2 1-2-3-4-5-6-7-8-9-10"
).split()


def mutate(random_: random.Random, text: str, changes: int) -> str:
    for _ in range(changes):
        at = random_.randrange(len(text) + 1)
        end = at + random_.randint(1, 20)
        match random_.randrange(5):
            case 0:
                text = text[:at] + text[at + 1 :]
            case 1 | 2:
                text = text[:at] + random_.choice(NASTY) + text[at:]
            case 3:
                piece, text = text[at:end], text[:at] + text[end:]
                to = random_.randrange(len(text) + 1)
                text = text[:to] + piece + text[to:]
            case 4:
                text = text[:at] + text[at:end] + text[at:]
    return text


def random_key(random_: random.Random, pool: list[str]) -> str:
    texts = []
    for _ in range(random_.choice([1, 1, 1, 1, 2, 2, 3])):
        text = random_.choice(pool)
        if random_.random() < 0.15:
            text += "@" + random_.choice(pool)
        texts.append(text)
    return "!".join(texts)


def random_entries(random_: random.Random, pages: list[str]) -> str:
    size = random_.choice([1, 2, 3, 5, 8, 13, 30, 80])
    pool = random_.sample(KEYS, random_.choice([1, 2, 3, 6, 20]))
    if random_.random() < 0.3:
        letters = random_.choice(["aAbB ", "aA1- ", "ab +\xe9", "abc  \t", "0123", "\"'aeosu ", "~{z "])
        pool = ["".join(random_.choices(letters, k=random_.randint(1, 5))) for _ in range(9)]
        pool = [text for text in pool if text.count("{") == 0] or ["a"]
    keys = [random_key(random_, pool) for _ in range(random_.choice([1, 2, 4, 10, 40]))]
    encaps = random_.sample(ENCAPS, random_.choice([1, 2, 4]))
    density = random_.choice([0, 0.1, 0.5])
    lines = []
    page = 1
    kind = random_.randrange(5)
    for _ in range(size):
        key = random_.choice(keys)
        if random_.random() < density:
            key += "|" + random_.choice(["", "(", ")", "(", ")"]) + random_.choice(encaps)
        elif random_.random() < density:
            key += "|" + random_.choice("()")
        page += random_.choice([0, 0, 1, 1, 1, 2, 5])
        match kind:
            case 0 | 1:
                number = str(page)
            case 2:
                number = random_.choice(["1-", "2-", "A-", "iv-", ""]) + str(page % 7)
            case 3:
                number = random_.choice(pages)
            case 4:
                number = random_.choice([str(page), str(page), random_.choice(pages)])
        lines.append(f"\\indexentry{{{key}}}{{{number}}}")
    if random_.random() < 0.3:
        random_.shuffle(lines)
    return "\n".join(lines) + random_.choice(["\n", "\n", "", "\n\n"])


STYLE_VALUES = {
    "headings_flag": ["1", "-1", "0", "5"],
    "heading_prefix": ['"\\n{\\\\bf "', '"<"'],
    "heading_suffix": ['"}\\n"', '">"'],
    "symhead_positive": ['"Sym"'],
    "symhead_negative": ['"sym"', '""'],
    "numhead_positive": ['"Num"'],
    "numhead_negative": ['"num"'],
    "group_skip": ['"\\n\\n\\\\skip\\n"', '""', '"--"'],
    "preamble": ['"P\\n"', '""', '"P\\n\\n\\n"'],
    "postamble": ['"E"', '""'],
    "setpage_prefix": ['"\\n<"'],
    "setpage_suffix": ['">\\n"'],
    "item_0": ['"\\n0 "', '"\\n\\n0:"'],
    "item_1": ['"\\n1 "'],
    "item_2": ['"\\n2 "'],
    "item_01": ['"\\n01 "', '"01"'],
    "item_x1": ['"\\nx1 "'],
    "item_12": ['"\\n12 "'],
    "item_x2": ['"\\nx2 "'],
    "delim_0": ['" \\\\dotfill "', '"~~"', '""', '"\\n0"'],
    "delim_1": ['" / "'],
    "delim_2": ['" // "'],
    "delim_n": ['"; "', '""', '",\\n"'],
    "delim_r": ['"-"', '" to "'],
    "delim_t": ['"."', '".\\n"', '"."'],
    "encap_prefix": ['"<"', '""'],
    "encap_infix": ['"["', '"{"'],
    "encap_suffix": ['"]"', '"}"'],
    "line_max": ["20", "10", "1", "40", "1000", "0", "-3"],
    "indent_space": ['"  "', '"\\t"', '""', '"\\n "'],
    "indent_length": ["2", "0", "8", "50", "-1"],
    "suffix_2p": ['"f."', '"\\\\,f."'],
    "suffix_3p": ['"ff."'],
    "suffix_mp": ['"ff."', '"mp"'],
    "page_compositor": ['"."', '"-"', '"--"', '":"', '"i"'],
    "page_precedence": ['"rnaRA"', '"nrRaA"', '"ARanr"', '"n"', '"rR"', '"an"', '"rnx"', '"nn"', '"rnaRAr"'],
    "quote": ["'\"'", "'+'", "'='", "'\\\\'"],
    "escape": ["'\\\\'", "'/'", "'\"'"],
    "actual": ["'@'", "'='"],
    "level": ["'!'", "'>'"],
    "encap": ["'|'", "'^'"],
    "range_open": ["'('", "'<'", "'b'"],
    "range_close": ["')'", "'>'"],
    "arg_open": ["'{'", "'['"],
    "arg_close": ["'}'", "']'"],
    "keyword": ['"\\\\indexentry"', '"\\\\glossaryentry"'],
}  # fmt: skip


def random_style(random_: random.Random) -> str:
    # The keys that change the input make most entries wrong.
    names = [*list(STYLE_VALUES)[:37] * 3, *list(STYLE_VALUES)[37:]]
    lines = []
    for name in random_.sample(names, random_.choice([1, 2, 4, 8, 20])):
        space = random_.choice([" ", " ", "\t", "  ", "\n  "])
        value = random_.choice(STYLE_VALUES[name])
        lines.append(f"{name}{space}{value}{random_.choice(['', '', ' ', ' % more', ' %'])}")
    if random_.random() < 0.1:
        lines.insert(random_.randrange(len(lines) + 1), random_.choice(["", "% x", "foo \"x\"", "x"]))
    return "\n".join(lines) + random_.choice(["\n", "\n", "\n", ""])


def fuzz_case(seed: int) -> Case:
    random_ = random.Random(seed)
    text = random_entries(random_, PAGES)
    if seed % 4 == 1:
        text = mutate(random_, text, random_.choice([1, 1, 2, 5]))
    options = [option for option in ("-c", "-l", "-r") if random_.random() < 0.15]
    files = {}
    style = None
    if seed % 3 == 0:
        style = random_style(random_)
        if random_.random() < 0.15:
            style = mutate(random_, style, random_.choice([1, 2]))
    if random_.random() < 0.15:
        options.append("-g")
        if style is None or "quote" not in style:
            style = (style or "") + "\nquote '+'\n"
        text = text.replace('"@', "+@")
    if random_.random() < 0.04:
        options.append(random_.choice(["-L", "-T"]))
    if style is not None:
        options += ["-s", "style.ist"]
        files["style.ist"] = style.encode("latin-1", "replace")
    if random_.random() < 0.08:
        options += ["-p", random_.choice(["any", "odd", "even", "7", "x"])]
        log = random_.choice(["[1] [2]\n", "[1 [2] x[3{a}] [4\n]", "", "[12][x]\n[ 13]", "[7] [8a"])
        files["job.log"] = log.encode()
    inputs = ["job.idx"]
    if random_.random() < 0.05:
        inputs.append("more.idx")
        files["more.idx"] = random_entries(random_, PAGES).encode("latin-1", "replace")
    files["job.idx"] = text.encode("latin-1", "replace")
    return Case(f"fuzz {seed}", [*options, *inputs], files)


# ----------------------------------------------------------------------------------------


def shown(line: str) -> str:
    return re.sub(r"[\x00-\x08\x0b-\x1f\x7f-\x9f]", "?", line)[:300]


def set_limits() -> None:
    import resource

    # The programs inherit these.
    resource.setrlimit(resource.RLIMIT_FSIZE, (200 << 20, 200 << 20))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("files", nargs="*", type=Path)
    parser.add_argument("--record", action="store_true", help="write the expected results")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--seeds", type=Path, help="replay specific random cases")
    mode.add_argument("--styles", action="store_true", help="run styles, by default all")
    mode.add_argument("--fuzz", type=int, metavar="COUNT", help="run random files")
    parser.add_argument("--seed", type=int, help="number of the first random case")
    parser.add_argument("--binary", type=Path, help="the example program indexrun")
    parser.add_argument("--keep", type=Path, help="copy the files of cases that differ")
    parser.add_argument("--lines", type=int, default=40, help="lines to show for each case")
    parser.add_argument("--jobs", type=int, default=3)
    args = parser.parse_args()
    if args.seeds is not None:
        if args.files or args.record or args.seed is not None:
            parser.error("--seeds cannot be combined with case paths, --seed or --record")
        try:
            seeds = [int(s) for s in args.seeds.read_text(encoding="ascii").split()]
        except (OSError, ValueError) as error:
            parser.error(str(error))
        if not seeds or len(seeds) != len(set(seeds)):
            parser.error("expected a nonempty list of unique seeds")
    if args.seed is None:
        args.seed = 0
    set_limits()
    if args.binary is None:
        subprocess.run(
            ["cargo", "build", "-q", "--release", "-p", "tex-index", "--example", "indexrun"],
            cwd=ROOT,
            check=True,
        )
        target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
        args.binary = target / "release/examples/indexrun"
    args.binary = args.binary.resolve()
    if args.styles:
        cases = style_cases([path.resolve() for path in args.files])
    elif args.seeds is not None:
        cases = [fuzz_case(seed) for seed in seeds]
    elif args.fuzz:
        cases = [fuzz_case(seed) for seed in range(args.seed, args.seed + args.fuzz)]
    else:
        args.files_by_name = {path.stem: path for path in args.files}
        cases = [read_case(path) for path in args.files]
    args.record = args.record and hasattr(args, "files_by_name")
    failed = crashed = empty = 0
    with ThreadPoolExecutor(args.jobs) as pool:
        results = pool.map(lambda case: compare(case, args), cases)
        for case, (problems, stopped, size) in zip(cases, results):
            crashed += stopped
            failed += bool(problems)
            empty += not problems and size == 0
            if problems or not (args.fuzz or args.styles or args.seeds):
                result = "incomplete" if stopped else "differs" if problems else "same   "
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
                (path.parent / "job.opt").write_text(" ".join(case.arguments) + "\n")
    print(f"{len(cases) - failed} of {len(cases)} cases give the same result")
    if empty:
        print(f"{empty} of them have an empty .ind file")
    if crashed:
        print(f"MakeIndex crashed or did not end in {crashed} cases")
    return int(failed > 0)


if __name__ == "__main__":
    sys.exit(main())
