#!/usr/bin/env python3
"""Build both XeTeX formats, reload each in a new process and compare XDV bytes.

Requires TeX Live with xetex.ini, xelatex.ini and a built texrun example.
The default LaTeX case selects OT1 to exercise TFM fonts. --opentype adds TU.
"""

import argparse
import hashlib
import os
import subprocess
import tempfile
from pathlib import Path
from xml.etree import ElementTree as ET

EPOCH = "1000000000"
LETTERS = r'\message{letters=\the\lccode"0410,\the\catcode"AC00}'
DOCUMENTS = {
    "xetex": rf"""\font\body=cmr10 \body
{LETTERS}
A page with text and $x+y=2$. \vfill\eject
Second page with \hbox{{TFM type}}. \bye
""",
    "xelatex": rf"""\RequirePackage[OT1]{{fontenc}}
\documentclass{{article}}
\begin{{document}}
{LETTERS}
A page with text and $x+y=2$. \newpage Second page with \mbox{{TFM type}}.
\end{{document}}
""",
}


NATIVE = rf"""\documentclass{{article}}
\begin{{document}}
{LETTERS}
A paragraph with AV office, a figure of speech. R\'esum\'e, naïve or café.

\textbf{{First paragraph}} with a reference to page~2. $x^2+y^2=1$.
\newpage
\textit{{Second page}}. A brief test of accents and ligatures.
\end{{document}}
"""


FONTSPEC = rf"""\documentclass{{article}}
\usepackage{{fontspec}}
\setmainfont{{Latin Modern Roman}}
\begin{{document}}
{LETTERS}
Café naïve 123 office! \textbf{{An example}}. \textit{{Hello again!}}
\newpage
Normal text \textit{{and italic text}}.
\end{{document}}
"""


MATH = rf"""\documentclass{{article}}
\usepackage{{unicode-math}}
\begin{{document}}
{LETTERS}
An equation $x+y=2$ and $\alpha+\beta = \gamma$.
Powers $x^2 + y_1 = z^3$ and a root $\sqrt{{2}}$.
Decorations $\hat{{x}} + \hat{{y}}$, $\bar{{z}}$, $\vec{{x}}$ and $\tilde{{a}}$.
\newpage
A ratio $\frac{{1}}{{2}}$ and some symbols $\left( x \right) + \sum_{{i=1}}^n i$.
\[\sqrt{{2}}+\sqrt{{x}} + \sqrt{{\frac{{1}}{{2}}}}\]
\end{{document}}
"""


def font_config(directory: Path) -> Path:
    """Let the reference find the exact TeX Live fonts used by the engine."""
    result = subprocess.run(["kpsewhich", "lmroman10-regular.otf"], cwd=directory,
                            stdout=subprocess.PIPE, check=True, timeout=30)
    font = Path(os.fsdecode(result.stdout).strip())
    if not font.is_absolute() or not font.is_file():
        raise RuntimeError("kpsewhich did not locate a Latin Modern Roman file")
    tree = ET.Element("fontconfig")
    ET.SubElement(tree, "dir").text = str(font.parent)
    ET.SubElement(tree, "cachedir").text = str(directory / "cache")
    config = directory / "fonts.conf"
    ET.ElementTree(tree).write(config, encoding="utf-8")
    return config


def run(directory: Path, command: list[str], fonts: Path | None = None) -> None:
    env = dict(os.environ, FORCE_SOURCE_DATE="1", SOURCE_DATE_EPOCH=EPOCH, TZ="UTC",
               MKTEXTFM="0", MKTEXFMT="0", MKTEXPK="0")
    if fonts is not None:
        env["FONTCONFIG_FILE"] = str(fonts)
    process = subprocess.run(command, cwd=directory, env=env, timeout=180,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if process.returncode:
        log = directory / Path(command[-1]).with_suffix(".log")
        data = log.read_bytes() if log.exists() else process.stdout
        raise RuntimeError(f"{command[0]} failed on {command[-1]}\n"
                           + data[-1200:].decode(errors="replace"))


def typeset(directory: Path, name: str, binary: Path | None, document: str) -> bytes:
    directory.mkdir()
    (directory / "test.tex").write_text(document, encoding="utf-8")
    form = f"{name}.fmt"
    if binary:
        base = [str(binary), "--epoch", EPOCH]
        init = [*base, "--ini", "--program", "xetex", "--job", name]
        restore = [*base, "--xdv", "--fmt", form]
    else:
        base = ["xetex", "-no-shell-escape", "-no-pdf", "-interaction=nonstopmode"]
        init = [*base, "-ini", "-etex", f"-jobname={name}"]
        restore = [*base, f"-fmt=./{form}"]
    run(directory, [*init, f"{name}.ini"])
    if not (directory / form).stat().st_size:
        raise RuntimeError(f"empty {form}")
    fonts = font_config(directory) if binary is None and document == FONTSPEC else None
    run(directory, [*restore, "test.tex"], fonts)
    log = (directory / "test.log").read_bytes()
    if b"letters=1072,11" not in log or b"2 pages" not in log:
        raise RuntimeError(f"{name} did not restore the Unicode codes or make two pages")
    data = (directory / "test.xdv").read_bytes()
    if not data.startswith(b"\xf7\x07"):
        raise RuntimeError(f"missing XDV preamble for {name}")
    return data


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/examples/texrun"))
    parser.add_argument("--opentype", action="store_true",
                        help="also test the default LaTeX TU fonts with an opentype build")
    parser.add_argument("--fontspec", action="store_true",
                        help="use fontspec to select the TeX Live Latin Modern family by name")
    parser.add_argument("--math", action="store_true",
                        help="compare Unicode math in a two-page article")
    args = parser.parse_args()
    binary = args.binary.resolve()
    cases = list(DOCUMENTS.items())
    if args.opentype:
        cases.append(("xelatex", NATIVE))
    if args.fontspec:
        cases.append(("xelatex", FONTSPEC))
    if args.math:
        cases.append(("xelatex", MATH))
    for name, document in cases:
        label = name + (" TU" if document == NATIVE else "")
        if document == FONTSPEC:
            label += " fontspec"
        if document == MATH:
            label += " unicode-math"
        with tempfile.TemporaryDirectory() as root:
            reference = typeset(Path(root) / "reference", name, None, document)
            result = typeset(Path(root) / "engine", name, binary, document)
            if reference != result:
                raise SystemExit(f"{label} XDV differs ({len(reference)} and {len(result)} bytes)")
            print(f"{label}: same XDV, {len(result)} bytes, SHA-256 {hashlib.sha256(result).hexdigest()}")


if __name__ == "__main__":
    main()
