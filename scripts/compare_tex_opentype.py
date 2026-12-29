#!/usr/bin/env python3
"""Compare the crate tex-opentype with the installed XeTeX.

XeTeX runs without a format and with `-no-pdf`; what it prints and the glyph ids
and positions of its XDV files are the reference. The other side is the example
`probe` of the crate, which this script builds. The checks are

  names      which font a family, full or PostScript name with /B, /I or /BI finds
  fontdimen  the first eight font dimensions
  boxes      box dimensions, character measurements and glyph bounds
  shape      advance, glyph indices and positions of a native word
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import re
import struct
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

    def run(self, body: str, font: Path | None = None) -> tuple[list[str], bytes]:
        """The lines that start with an at sign, and the XDV file."""
        with tempfile.TemporaryDirectory(dir=self.work) as directory:
            path = Path(directory)
            if font is not None:
                (path / "sample.otf").symlink_to(font)
            (path / "t.tex").write_text(PRELUDE + body + "\n\\end\n", encoding="utf-8")
            subprocess.run(
                ["xetex", "-ini", "-etex", "-no-pdf", "-no-shell-escape", "t.tex"],
                cwd=path,
                env=self.environment,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=font is not None,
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
    files = sorted(str(path.resolve()) for path in paths if path.suffix.lower() in EXTENSIONS and path.is_file())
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


def xdv_glyphs(data: bytes) -> list[tuple[int, list[list[int]]]]:
    """Decode one native glyph run per shipped box, rejecting unexpected output."""
    if data[:2] != bytes([247, 7]) or len(data) < 15:
        raise ValueError("missing XDV preamble")
    pos = 15 + data[14]
    runs = []
    while pos < len(data):
        op = data[pos]
        pos += 1
        if op == 248:
            return runs
        if op == 139:
            pos += 44
        elif op in (140, 141, 142) or 171 <= op <= 234:
            continue
        elif 143 <= op <= 146 or 157 <= op <= 160:
            pos += op - (142 if op <= 146 else 156)
        elif 235 <= op <= 242:
            n = op - (234 if op < 239 else 238)
            length = int.from_bytes(data[pos : pos + n], "big")
            pos += n + (length if op >= 239 else 0)
        elif op == 252:
            flags, length = struct.unpack_from(">HB", data, pos + 8)
            pos += 15 + length + 4 * (flags & 0x7200).bit_count()
        elif op in (253, 254):
            if op == 254:
                pos += 2 + 2 * struct.unpack_from(">H", data, pos)[0]
            width, n = struct.unpack_from(">iH", data, pos)
            pos += 6
            ids = struct.unpack_from(f">{n}H", data, pos + 8 * n)
            glyphs = [[gid, *struct.unpack_from(">ii", data, pos + 8 * i)] for i, gid in enumerate(ids)]
            pos += 10 * n
            runs.append((width, glyphs))
        else:
            raise ValueError(f"unexpected XDV opcode {op}")
    raise ValueError("missing XDV postamble")


# Only these fixed strings enter TeX input. File names go through private
# numbered symlinks, so that no part of a font path is a TeX command.
CHARS = "AHfgjxy.,"
SAMPLE = "AVoffice"
TRIALS = [
    (655360, "", SAMPLE),
    (656729, "-kern;-liga", SAMPLE),
    (721431, "letterspace=3;extend=1.2;slant=0.25", SAMPLE),
]


def native_trial(index: int, size: int, features: str, text: str, boxes: bool) -> str:
    """Ask XeTeX for dimensions as integers in scaled points."""
    def line(key: str, terms: list[str]) -> str:
        numbers = "|".join(r"\number" + t for t in terms)
        return f"\\W{{@{key} {numbers}}}\n"

    body = f'\\font\\a="[sample.otf:{index}]{":" + features if features else ""}" at {size}sp\\a\n'
    body += line("metrics", [f"\\fontdimen{i}\\a" for i in range(1, 9)])
    if boxes:
        for c in CHARS:
            glyph = f"\\XeTeXcharglyph {ord(c)}"
            dims = [f"\\fontchar{k}\\a {ord(c)}" for k in ("wd", "ht", "dp", "ic")]
            bounds = [f"\\XeTeXglyphbounds {i} {glyph}" for i in range(1, 5)]
            body += line(str(ord(c)), [*dims, *bounds, glyph])
    body += f"\\setbox0=\\hbox{{{text}}}\n"
    body += line("box", [r"\wd0", r"\ht0", r"\dp0"])
    return body + "\\shipout\\box0\n"


def check_native(xetex: Xetex, probe: Probe, options: argparse.Namespace, checks: list[str]) -> bool:
    reports = {name: Report(name, options.show) for name in checks}
    index = {"ask": "directory", "path": str(xetex.fonts)}
    entries = probe.ask([index, {"ask": "names"}])[-1][:: options.every]
    if not entries:
        raise ValueError("no indexed fonts for the native comparison")
    chars = CHARS if "boxes" in reports else ""
    for entry in entries:
        index = entry["index"]
        path = Path(entry["path"])
        label = f"{path.resolve().name}:{index}"
        questions = [
            dict(ask="measure", path=str(path), index=index, size=size, options=features, text=text, chars=chars)
            for size, features, text in TRIALS
        ]
        body = "".join(native_trial(index, *trial, bool(chars)) for trial in TRIALS)
        lines, data = xetex.run(body, path)
        expected_lines = len(TRIALS) * (2 + len(chars))
        if len(lines) != expected_lines:
            raise ValueError(f"{label}: expected {expected_lines} measurements, found {len(lines)}")
        runs = xdv_glyphs(data)
        grouped = pieces(lines, 2 + len(chars))
        for question, answer, group, run in zip(questions, probe.ask(questions), grouped, runs, strict=True):
            case = f"{label} {question['size']}sp {question['options']}"
            if answer is None:
                raise ValueError(f"{case}: invalid font")
            values = {}
            for line in group:
                key, numbers = line[1:].split(" ", 1)
                values[key] = [int(v) for v in numbers.split("|")]
            if "fontdimen" in reports:
                reports["fontdimen"].add("parameters", case, answer["metrics"], values["metrics"])
            if "boxes" in reports:
                reports["boxes"].add("word", case, answer["box"], values["box"])
                for c, measured in zip(chars, answer["characters"], strict=True):
                    reports["boxes"].add("character", f"{case} {c}", measured, values[str(ord(c))])
            if "shape" in reports:
                actual = answer["width"], answer["glyphs"]
                reports["shape"].add("run", case, actual, run)
    return all([report.finish() for report in reports.values()])


CHECKS = ("names", "fontdimen", "boxes", "shape")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("checks", nargs="*", help=f"{', '.join(CHECKS)} (default: all)")
    parser.add_argument("--fonts", action="append", help="a directory with fonts")
    parser.add_argument("--font", action="append", type=Path, help="compare just this font file, repeatable")
    parser.add_argument("--every", type=int, default=1, help="take only every n-th font or name")
    parser.add_argument("--show", type=int, default=20, help="how many differences to print")
    options = parser.parse_args()
    if options.every <= 0:
        parser.error("--every must be positive")
    if options.fonts and options.font:
        parser.error("choose --fonts or --font")
    options.fonts = options.fonts or [path for path in FONT_DIRECTORIES if Path(path).is_dir()]
    unknown = set(options.checks) - set(CHECKS)
    if unknown:
        parser.error(f"unknown checks: {', '.join(sorted(unknown))}")
    with tempfile.TemporaryDirectory() as work:
        probe = Probe()
        paths = [str(p.resolve(strict=True)) for p in options.font] if options.font else font_files(probe, options.fonts)
        xetex = Xetex(Path(work), paths)
        checks = options.checks or CHECKS
        results = [check_names(xetex, probe, options)] if "names" in checks else []
        if native := [key for key in checks if key != "names"]:
            results.append(check_native(xetex, probe, options, native))
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
