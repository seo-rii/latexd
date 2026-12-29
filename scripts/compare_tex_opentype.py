#!/usr/bin/env python3
"""Compare the crate tex-opentype with the installed XeTeX.

XeTeX runs without a format and with `-no-pdf`; what it prints and the glyph ids
and positions of its XDV files are the reference. The other side is the example
`probe` of the crate, which this script builds. The checks are

  names      which font a family, full or PostScript name with /B, /I or /BI finds
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FONT_DIRECTORIES = [
    "/usr/share/fonts",
    "/usr/share/texmf/fonts/opentype",
    "/usr/share/texmf/fonts/truetype",
    "/usr/share/texlive/texmf-dist/fonts/opentype",
    "/usr/share/texlive/texmf-dist/fonts/truetype",
]
# Characters that mean something to TeX or are not printed as they are.
SPECIAL = re.compile(r"[\\{}#%~^$&_\"\x00-\x1f]")
EXTENSIONS = (".otf", ".ttf", ".ttc", ".otc")
PRELUDE = r"""\catcode`\{=1 \catcode`\}=2 \catcode`\#=6 \scrollmode \newlinechar=-1
\def\W{\immediate\write16}\def\space{ }
"""


class Xetex:
    """Runs of XeTeX with a font configuration that has only the given files."""

    def __init__(self, work: Path, files: list[str]):
        self.work = work
        self.fonts = work / "fonts"
        self.fonts.mkdir()
        for number, path in enumerate(files):
            (self.fonts / f"{number:05}{Path(path).suffix}").symlink_to(path)
        config = work / "fonts.conf"
        config.write_text(
            '<?xml version="1.0"?><!DOCTYPE fontconfig SYSTEM "fonts.dtd"><fontconfig>'
            f"<dir>{self.fonts}</dir><cachedir>{work}/fontconfig</cachedir></fontconfig>"
        )
        self.environment = dict(
            os.environ,
            FONTCONFIG_FILE=str(config),
            MKTEXTFM="0",
            max_print_line="100000",
            error_line="254",
            half_error_line="238",
        )

    def run(self, body: str) -> tuple[list[str], bytes]:
        """The lines that start with an at sign, and the XDV file."""
        with tempfile.TemporaryDirectory(dir=self.work) as directory:
            path = Path(directory)
            (path / "t.tex").write_text(PRELUDE + body + "\n\\end\n", encoding="utf-8")
            subprocess.run(
                ["xetex", "-ini", "-etex", "-no-pdf", "t.tex"],
                cwd=path,
                env=self.environment,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
                timeout=1800,
            )
            log = (path / "t.log").read_text(encoding="utf-8", errors="replace")
            xdv = path / "t.xdv"
            lines = [line for line in log.splitlines() if line.startswith("@")]
            return lines, xdv.read_bytes() if xdv.exists() else b""


class Probe:
    """The example `probe` of the crate."""

    def __init__(self) -> None:
        command = ["cargo", "build", "--release", "-q", "-p", "tex-opentype"]
        messages = subprocess.run(
            [*command, "--example", "probe", "--message-format=json"],
            cwd=ROOT,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            check=True,
            text=True,
        ).stdout
        built = [json.loads(line) for line in messages.splitlines()]
        self.path = next(
            message["executable"]
            for message in built
            if message.get("target", {}).get("name") == "probe" and message.get("executable")
        )

    def ask(self, questions: list[dict]) -> list:
        run = subprocess.run(
            [self.path],
            input="\n".join(map(json.dumps, questions)),
            stdout=subprocess.PIPE,
            check=True,
            text=True,
        )
        return [json.loads(line) for line in run.stdout.splitlines()]


class Report:
    """Counts the equal and the different cases of a check."""

    def __init__(self, name: str, shown: int):
        self.name = name
        self.shown = shown
        self.equal = 0
        self.different: collections.Counter[str] = collections.Counter()

    def add(self, kind: str, case: str, ours: object, theirs: object) -> None:
        if ours == theirs:
            self.equal += 1
            return
        self.different[kind] += 1
        if sum(self.different.values()) <= self.shown:
            print(f"  {case} ({kind})\n    XeTeX {theirs}\n    crate {ours}")

    def finish(self) -> bool:
        total = sum(self.different.values())
        kinds = ", ".join(f"{kind} {count}" for kind, count in self.different.most_common())
        print(f"{self.name}: {self.equal} equal, {total} different" + (f" ({kinds})" if kinds else ""))
        return total == 0


def font_files(probe: Probe, directories: list[str]) -> list[str]:
    """The font files, without those that repeat the PostScript name of another.

    Which of two such fonts XeTeX finds depends on the order of fontconfig.
    """
    paths = (path for directory in directories for path in Path(directory).rglob("*"))
    files = sorted(str(path) for path in paths if path.suffix.lower() in EXTENSIONS)
    names = probe.ask([*({"ask": "file", "path": path} for path in files), {"ask": "names"}])[-1]
    fonts = collections.defaultdict(list)
    for font in names:
        fonts[font["path"]].append(font["postscript"])
    seen: set[str] = set()
    unique = []
    for path in files:
        if seen.isdisjoint(fonts[path]):
            unique.append(path)
        seen.update(fonts[path])
    return unique


def pieces(items: list, size: int):
    for start in range(0, len(items), size):
        yield items[start : start + size]


def spaced(name: str) -> str:
    """A name in which TeX keeps every space."""
    return name.replace(" ", "\\space ")


def check_names(xetex: Xetex, probe: Probe, options: argparse.Namespace) -> bool:
    index = {"ask": "directory", "path": str(xetex.fonts)}
    names = probe.ask([index, {"ask": "names"}])[-1]
    requests: dict[str, str] = {}
    owners: collections.Counter[str] = collections.Counter()
    for font in names:
        shared = {f"{family}-{style}" for family in font["families"] for style in font["styles"]}
        owners.update(shared | set(font["full"]) | {font["postscript"]})
        family, postscript = font["families"][0], font["postscript"]
        wanted = [family + variant for variant in ("", "/B", "/I", "/BI", "/S=7/B")]
        wanted += [f"{family}-{style}" for style in font["styles"][:1]]
        wanted += [*font["full"], postscript, postscript + "/BI"]
        requests |= {name: family for name in wanted if not SPECIAL.search(name)}
    ambiguous = {
        family
        for font in names
        for family in font["families"]
        if any(owners[f"{family}-{style}"] > 1 for style in font["styles"])
    }
    ambiguous |= {name for name, count in owners.items() if count > 1}
    def found_by_xetex(part: list[str], known: list[str]) -> list[str | None]:
        body = "".join(f'\\font\\a="{spaced(name)}" at 10pt\n' for name in known)
        body += "".join(
            f'\\font\\a="{spaced(name)}" at 10pt \\W{{@{number} \\fontname\\a}}\n'
            for number, name in enumerate(part)
        )
        found: list[str | None] = [None] * len(part)
        for line in xetex.run(body)[0]:
            number, name = line[1:].split(" ", 1)
            match = re.match(r'"(.*)"( at .*)?$', name)
            found[int(number)] = match and match[1]
        return found

    report = Report("names", options.show)
    for part in pieces(list(requests)[:: options.every], 500):
        families = list(dict.fromkeys(requests[name] for name in part))
        questions = [{"ask": "find", "name": name, "size": 655360} for name in part]
        answers = probe.ask([index, *questions])[1:]
        for name, answer, found in zip(part, answers, found_by_xetex(part, families)):
            ours = answer and answer[2]
            # XeTeX chooses among the fonts that it has seen so far, so that only its
            # first answer does not depend on other names.
            unclear = requests[name] in ambiguous or name.split("/")[0] in ambiguous
            if ours != found and not unclear:
                found = found_by_xetex([name], [])[0]
            kind = "ambiguous name" if unclear else "other font"
            report.add(kind, name, ours, found)
    return report.finish()


CHECKS = {"names": check_names}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("checks", nargs="*", help=f"{', '.join(CHECKS)} (default: all)")
    parser.add_argument("--fonts", action="append", help="a directory with fonts")
    parser.add_argument("--every", type=int, default=1, help="take only every n-th font or name")
    parser.add_argument("--show", type=int, default=20, help="how many differences to print")
    options = parser.parse_args()
    options.fonts = options.fonts or [path for path in FONT_DIRECTORIES if Path(path).is_dir()]
    unknown = set(options.checks) - set(CHECKS)
    if unknown:
        parser.error(f"unknown checks: {', '.join(sorted(unknown))}")
    with tempfile.TemporaryDirectory() as work:
        probe = Probe()
        xetex = Xetex(Path(work), font_files(probe, options.fonts))
        results = [CHECKS[name](xetex, probe, options) for name in options.checks or CHECKS]
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
