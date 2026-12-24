#!/usr/bin/env python3
"""Edit real papers and compare every incremental build with a clean build.

    cargo build --release -p tex-native-session --example differential
    python3 -I scripts/check_native_papers.py CORPUS --fetch

The PDFs must be the same byte for byte, apart from the document ID. `--fetch`
downloads the papers that CORPUS does not have yet from arXiv, and `--shard 2/8`
takes the second eighth of them. It needs a TeX distribution with the packages
that the papers use.

`--manifest` takes another list. The papers in `random-papers.json` were drawn from
two days of arXiv, and every one of them that has TeX sources is in the list. The
documents in `lualatex-manuals.json` are manuals of packages for LuaLaTeX, and they
are downloaded from CTAN. Both are in `fixtures/arxiv-oracle`.
"""

import argparse
import json
import pathlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from statistics import median

ROOT = pathlib.Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "fixtures" / "arxiv-oracle" / "native-papers.json"
MANUALS = "https://mirror.ctan.org/systems/texlive/tlnet/archive/{}.doc.tar.xz"


def shard(text):
    index, count = map(int, text.split("/"))
    if not 1 <= index <= count:
        raise argparse.ArgumentTypeError("expected INDEX/COUNT")
    return index, count


def fetch_manual(case, corpus):
    """Takes the folder with the source of a manual out of a package of TeX Live."""
    with tempfile.TemporaryDirectory() as scratch:
        archive = pathlib.Path(scratch, "archive.tar.xz")
        for attempts_left in reversed(range(6)):
            # Each request is sent to another mirror, and some of them do not work.
            try:
                url = MANUALS.format(case["package"])
                with urllib.request.urlopen(url, timeout=60) as response:
                    archive.write_bytes(response.read())
                break
            except OSError:
                if not attempts_left:
                    raise
        with tarfile.open(archive) as files:
            files.extractall(pathlib.Path(scratch, "files"), filter="data")
        [main] = pathlib.Path(scratch, "files").rglob(case["toplevel"])
        target = corpus / "sources" / case["arxiv_id"]
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copytree(main.parent, target)
        # The manual itself is not one of its sources.
        target.joinpath(case["toplevel"]).with_suffix(".pdf").unlink(missing_ok=True)


def check(case, options):
    paper = options.corpus / "sources" / case["arxiv_id"]
    command = [options.differential, paper, case["toplevel"], case["engine"]]
    command += [str(options.edits), str(options.seed)]
    try:
        run = subprocess.run(command, capture_output=True, encoding="utf-8", errors="replace", timeout=options.timeout)
    except subprocess.TimeoutExpired:
        return {"error": f"not finished after {options.timeout} seconds"}
    if run.returncode:
        return {"error": run.stderr.strip()[-500:] or f"exit code {run.returncode}"}
    return json.loads(run.stdout)


def problem(result, options):
    """Says why a paper does not count as checked."""
    if "error" in result:
        return result["error"]
    if not result["pdf"]:
        return f"no PDF: {[message['text'] for message in result['messages']]}"
    if not result["edits"]:
        return "nothing to edit"
    if options.with_checkpoints and not result["with_checkpoints"]:
        return "every edit starts from the beginning"
    different = [
        f"{index} ({step['kind']})"
        for index, step in enumerate(result["steps"])
        if not step["same"]
    ]
    return f"different after edits {', '.join(different)}" if different else None


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("corpus", type=pathlib.Path)
    parser.add_argument("papers", nargs="*", help="arXiv ids; all papers by default")
    parser.add_argument("--manifest", type=pathlib.Path, default=MANIFEST)
    parser.add_argument("--fetch", action="store_true", help="download missing papers first")
    parser.add_argument("--shard", type=shard, default=(1, 1), metavar="INDEX/COUNT")
    parser.add_argument("--edits", type=int, default=18, help="18 covers every kind of edit")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--workers", type=int, default=2)
    parser.add_argument("--timeout", type=int, default=1800, help="seconds for one paper")
    parser.add_argument("--differential", default="target/release/examples/differential")
    parser.add_argument("--with-checkpoints", action="store_true", help="fail when a system has none")
    parser.add_argument("--report", type=pathlib.Path)
    options = parser.parse_args()

    cases = json.loads(options.manifest.read_text(encoding="utf-8"))["cases"]
    if options.papers:
        cases = [case for case in cases if case["arxiv_id"] in options.papers]
    index, count = options.shard
    cases = cases[index - 1 :: count]
    missing = [
        case for case in cases if not (options.corpus / "sources" / case["arxiv_id"]).is_dir()
    ]
    if options.fetch:
        for case in missing:
            if "package" in case:
                fetch_manual(case, options.corpus)
        missing = [case["arxiv_id"] for case in missing if "package" not in case]
    if options.fetch and missing:
        command = [sys.executable, ROOT / "scripts" / "fetch_arxiv_cc0_corpus.py"]
        command += ["--manifest", options.manifest, "--output", options.corpus]
        command += [argument for paper in missing for argument in ("--case", paper)]
        subprocess.run(command, check=True)
    results = {}
    with ThreadPoolExecutor(options.workers) as pool:
        for case, result in zip(cases, pool.map(lambda case: check(case, options), cases)):
            results[case["arxiv_id"]] = result
            same = f"{result.get('matched', 0)}/{result.get('edits', 0)} same"
            wall = sorted(step["wall_ms"] for step in result.get("steps", []) if "wall_ms" in step)
            time = f"{median(wall):.0f} ms, at most {wall[-1]:.0f}" if wall else ""
            print(case["arxiv_id"], case["engine"], same, time, problem(result, options) or "", flush=True)
    failed = [paper for paper, result in results.items() if problem(result, options)]
    summary = {
        "papers": len(results),
        "edits": sum(result.get("edits", 0) for result in results.values()),
        "same": sum(result.get("matched", 0) for result in results.values()),
        # Where the edits find no text, they only add a comment, and nothing is typeset again.
        "comments": sum(step.get("kind") == "comment" for result in results.values() for step in result.get("steps", [])),
        "failed": failed,
    }
    print(json.dumps(summary))
    if options.report:
        options.report.write_text(json.dumps({"summary": summary, "papers": results}, indent=1), encoding="utf-8")
    return 1 if failed or not results else 0


if __name__ == "__main__":
    sys.exit(main())
