#!/usr/bin/env python3
"""Edit real papers under a running latexd and check every published page.

    cargo build --release -p latexd
    python3 -I scripts/check_native_preview.py CORPUS --edits 3 --report out.json

CORPUS holds one directory per paper. Papers are copied and never changed. For
each edit the script records when the edited pages were first visible and when
the build was published, and then compares each page of the preview with the same
page of the complete PDF, pixel by pixel. With `--references DIR`, the number of
pages and the words are also compared with DIR/<paper>.pdf, for example the PDF
that arXiv offers. It needs `mutool`, `pdftoppm`, and a TeX distribution with the packages
that the papers use.
"""

import argparse
import base64
import collections
import hashlib
import json
import os
import pathlib
import random
import re
import shutil
import socket
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unicodedata
import urllib.request
from concurrent.futures import ThreadPoolExecutor

DIRECT = urllib.request.build_opener(urllib.request.ProxyHandler({}))
PROSE = re.compile(r"(?m)^[A-Z][a-z]+ [a-z]+ .{40}")


class Daemon:
    """One latexd process and the previews that it announces."""

    def __init__(self, binary, project, log):
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            self.port = probe.getsockname()[1]
        self.process = subprocess.Popen(
            [binary, "serve", "--root", str(project), "--bind", f"127.0.0.1:{self.port}"],
            stdout=log,
            stderr=subprocess.STDOUT,
        )
        self.previews = []

    def get(self, path):
        with DIRECT.open(f"http://127.0.0.1:{self.port}{path}", timeout=30) as response:
            return response.read()

    def published(self, after, limit=240):
        """Waits for a finished build that is newer than revision `after`."""
        deadline = time.monotonic() + limit
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                raise RuntimeError("latexd exited")
            try:
                state = json.loads(self.get("/api/state"))
            except OSError:
                time.sleep(0.05)
                continue
            if not state["building"] and state["last_applied_rev"] > after:
                return state
            if not state["building"] and state["current_rev"] > after:
                if state["last_build_succeeded"] is False:
                    errors = [d["message"] for d in state["diagnostics"] if d["level"] == "error"]
                    raise RuntimeError(f"build failed: {errors[:2]}")
            time.sleep(0.004)
        raise RuntimeError("no preview in time")

    def listen(self):
        """Records the page ids of every draft and commit with its arrival time."""
        connection = socket.create_connection(("127.0.0.1", self.port))
        key = base64.b64encode(os.urandom(16)).decode()
        connection.sendall(
            (
                f"GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{self.port}\r\nUpgrade: websocket\r\n"
                f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n"
                "Sec-WebSocket-Version: 13\r\n\r\n"
            ).encode()
        )
        stream = connection.makefile("rb")
        while stream.readline().strip():
            pass
        threading.Thread(target=self._receive, args=(stream,), daemon=True).start()

    def _receive(self, stream):
        text = b""
        while len(head := stream.read(2)) == 2:
            length = head[1] & 127
            if length == 126:
                length = struct.unpack(">H", stream.read(2))[0]
            elif length == 127:
                length = struct.unpack(">Q", stream.read(8))[0]
            payload = stream.read(length)
            if head[0] & 15 > 1:
                continue
            text += payload
            if head[0] & 128:
                message = json.loads(text)
                text = b""
                if message["type"] in ("preview_draft", "preview_committed"):
                    pages = [page["page_id"] for page in message["page_artifacts"]]
                    self.previews.append((time.monotonic(), pages))

    def stop(self):
        self.process.terminate()
        self.process.wait()


def rasters(data, scratch):
    """Hashes the picture of every page of a PDF."""
    with tempfile.TemporaryDirectory(dir=scratch) as directory:
        source = pathlib.Path(directory, "input.pdf")
        source.write_bytes(data)
        subprocess.run(
            ["mutool", "draw", "-q", "-r", "40", "-o", f"{directory}/%d.pgm", str(source)],
            stderr=subprocess.DEVNULL,
            timeout=300,
        )
        pages = sorted(pathlib.Path(directory).glob("*.pgm"), key=lambda page: int(page.stem))
        return [hashlib.sha256(page.read_bytes()).hexdigest() for page in pages]


def same_in_poppler(complete, page, number, scratch):
    """Compares page `number` of a PDF with one that was cut out of it, with another program.

    MuPDF may draw a page in a slightly different way after others, and it draws what a crop box has
    outside of the media box. Both programs round the colors of images that they make smaller, so a
    few of the 255 shades of gray do not matter here.
    """
    pictures = []
    for data, wanted in ((complete, number), (page, 1)):
        with tempfile.NamedTemporaryFile(dir=scratch, suffix=".pdf") as source:
            source.write(data)
            source.flush()
            options = ["-r", "40", "-gray", "-cropbox", "-f", str(wanted), "-l", str(wanted)]
            drawn = subprocess.run(
                ["pdftoppm", *options, source.name], capture_output=True, timeout=300
            )
            pictures.append(drawn.stdout)
    first, second = pictures
    return (
        len(first) == len(second) > 0
        and first[:15] == second[:15]
        and max(map(abs, map(int.__sub__, first, second))) <= 8
    )


def page_count(path):
    if not path.is_file():
        return None
    output = subprocess.run(["mutool", "info", str(path)], capture_output=True, text=True).stdout
    count = re.search(r"(?m)^Pages: (\d+)", output)
    return int(count[1]) if count else None


def words(path):
    """Counts the words of a PDF, whether or not letters are joined or a line divides them."""
    text = subprocess.run(["pdftotext", str(path), "-"], capture_output=True, timeout=300).stdout
    text = unicodedata.normalize("NFKC", text.decode(errors="replace"))
    text = re.sub(r"[-\u00ad\u2010]\n", "", text)
    return collections.Counter(re.findall(r"[^\W\d_]{4,}", text))


def missing_words(document, reference, scratch):
    """The share of the words of a PDF that another one does not have."""
    expected = words(reference)
    with tempfile.NamedTemporaryFile(dir=scratch, suffix=".pdf") as source:
        source.write(document)
        source.flush()
        missing = expected - words(source.name)
    return round(missing.total() / expected.total(), 4) if expected else None


def edited(text, kind, choices):
    """Changes one word of a paragraph, or makes the paragraph longer."""
    lines = text.split("\n")
    begin = text.find("\\begin{document}")
    first = text[:begin].count("\n") + 1 if begin >= 0 else 0
    # Paragraphs can be indented, and start with less plain text than we like.
    for indent, plain in ("", 70), (r"\s*", 30):
        prose = [
            index
            for index in range(first, len(lines))
            if lines[index].lstrip().count(" ") > 6
            and re.match(indent + r"[^\W\d_]", lines[index])
            and not re.search(r"[\\{}$%&#^_~\[\]]", lines[index].lstrip()[:plain])
        ]
        if prose:
            break
    else:
        return None
    index = choices.choice(prose)
    indent = re.match(r"\s*", lines[index])[0]
    words = lines[index][len(indent) :].split(" ")
    if kind == "word":
        words[2] = f"Changed{choices.randrange(99)}"
    else:
        words += ["Entirely new sentences extend this paragraph onto more lines."] * 3
    lines[index] = indent + " ".join(words)
    return "\n".join(lines)


def check(paper, options):
    result = {"paper": paper.name, "steps": []}
    choices = random.Random(f"{options.seed}:{paper.name}")
    with tempfile.TemporaryDirectory(prefix="latexd-preview-") as scratch:
        project = pathlib.Path(scratch, "project")
        shutil.copytree(paper, project)
        log = pathlib.Path(scratch, "log")
        with log.open("w") as output:
            daemon = Daemon(options.latexd, project, output)
            try:
                reference = options.references and options.references / f"{paper.name}.pdf"
                edit_paper(daemon, project, scratch, choices, options.edits, reference, result)
            except Exception as error:  # Report the paper and continue with the others.
                result["error"] = repr(error)[:500]
                result["log"] = log.read_text(errors="replace")[-1000:]
            finally:
                daemon.stop()
    return result


def edit_paper(daemon, project, scratch, choices, edits, reference, result):
    start = time.monotonic()
    state = daemon.published(0)
    result["first_build_ms"] = (time.monotonic() - start) * 1e3
    result["pages"] = len(state["page_artifacts"])
    if reference and reference.is_file():
        result["missing_words"] = missing_words(daemon.get(state["pdf_url"]), reference, scratch)
    daemon.listen()
    time.sleep(0.1)
    sources = [file["file"] for file in state["source_snapshot"]]
    sources = [name for name in sources if name.lower().endswith(".tex")]
    # Latin-1 keeps every byte of files in any encoding.
    target = max(
        (project / source for source in sources),
        key=lambda path: len(PROSE.findall(path.read_text("latin-1"))),
    )
    for step in range(edits):
        text = edited(
            target.read_bytes().decode("latin-1"), "paragraph" if step % 3 == 2 else "word", choices
        )
        if text is None:
            result["note"] = "no paragraph to edit"
            return
        before = {page["page_id"] for page in state["page_artifacts"]}
        daemon.previews.clear()
        start = time.monotonic()
        target.write_bytes(text.encode("latin-1"))
        state = daemon.published(state["last_applied_rev"])
        published = (time.monotonic() - start) * 1e3
        visible = [
            (at - start) * 1e3
            for at, pages in list(daemon.previews)
            if any(page not in before for page in pages)
        ]
        pages = state["page_artifacts"]
        document = daemon.get(state["pdf_url"])
        parts = [daemon.get(page["pdf_url"]) for page in pages]
        complete = rasters(document, scratch)
        with ThreadPoolExecutor(2) as pool:
            single = list(pool.map(lambda part: rasters(part, scratch), parts))
        wrong = [
            index
            for index in range(max(len(complete), len(single)))
            if complete[index : index + 1] != (single[index] if index < len(single) else [])
        ]
        if len(complete) == len(parts):
            wrong = [
                index
                for index in wrong
                if not same_in_poppler(document, parts[index], index + 1, scratch)
            ]
        result["steps"].append(
            {
                "visible_ms": min([published, *visible]),
                "published_ms": published,
                "pages": len(pages),
                "reused": sum(page["page_id"] in before for page in pages),
                "wrong": wrong,
            }
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("corpus", type=pathlib.Path)
    parser.add_argument("papers", nargs="*", help="directory names; all papers by default")
    parser.add_argument("--edits", type=int, default=3)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--workers", type=int, default=1, help="more than one distorts the times")
    parser.add_argument("--latexd", default="target/release/latexd")
    parser.add_argument("--references", type=pathlib.Path)
    parser.add_argument("--report", type=pathlib.Path)
    options = parser.parse_args()
    papers = [options.corpus / name for name in options.papers] or sorted(
        path for path in options.corpus.iterdir() if path.is_dir()
    )
    results = []
    with ThreadPoolExecutor(options.workers) as pool:
        for result in pool.map(lambda paper: check(paper, options), papers):
            results.append(result)
            if options.references:
                result["expected_pages"] = page_count(options.references / f"{result['paper']}.pdf")
            steps = result["steps"]
            print(
                result["paper"],
                f"visible {[round(step['visible_ms']) for step in steps]}",
                f"published {[round(step['published_ms']) for step in steps]}",
                f"reused {[f'''{step['reused']}/{step['pages']}''' for step in steps]}",
                f"wrong {sum(len(step['wrong']) for step in steps)}",
                f"pages {result.get('pages')} of {result.get('expected_pages', '?')}",
                result.get("error") or result.get("note") or "",
                flush=True,
            )
    steps = [step for result in results for step in result["steps"]]
    wrong = sum(len(step["wrong"]) for step in steps)
    failed = [result["paper"] for result in results if "error" in result]
    summary = {"papers": len(results), "edits": len(steps), "wrong_pages": wrong, "failed": failed}
    if options.references:
        # Another TeX distribution can break pages elsewhere, so this does not fail.
        summary["other_page_count"] = {
            result["paper"]: [result.get("pages"), result["expected_pages"]]
            for result in results
            if result.get("pages") != result["expected_pages"]
        }
        summary["missing_words"] = {
            result["paper"]: result["missing_words"]
            for result in results
            if (result.get("missing_words") or 0) > 0.02
        }
    for name in ("visible_ms", "published_ms"):
        times = sorted(step[name] for step in steps)
        if times:
            summary[name] = {
                "median": round(statistics.median(times)),
                "p90": round(times[min(len(times) - 1, int(len(times) * 0.9))]),
                "max": round(times[-1]),
            }
    print(json.dumps(summary))
    if options.report:
        options.report.write_text(json.dumps({"summary": summary, "papers": results}, indent=1))
    return 1 if wrong or failed else 0


if __name__ == "__main__":
    sys.exit(main())
