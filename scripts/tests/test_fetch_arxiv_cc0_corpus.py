import gzip
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location(
    "fetch_arxiv_cc0_corpus", Path(__file__).resolve().parents[1] / "fetch_arxiv_cc0_corpus.py"
)
fetch = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fetch)


class SourceArchiveTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.archive = self.root / "source.tar"
        self.project = self.root / "project"

    def make_archive(self, entries):
        with tarfile.open(self.archive, "w") as archive:
            for name, kind, payload in entries:
                entry = tarfile.TarInfo(name)
                entry.type = kind
                if kind == tarfile.REGTYPE:
                    entry.size = len(payload)
                    archive.addfile(entry, io.BytesIO(payload))
                else:
                    entry.linkname = payload.decode()
                    archive.addfile(entry)

    def test_regular_multifile_project_preserves_bytes(self):
        self.make_archive([("main.tex", tarfile.REGTYPE, b"\\input{parts/body}"),
                           ("parts/body.tex", tarfile.REGTYPE, b"body")])
        fetch.extract_source(self.archive, self.project, "main.tex", False)
        self.assertEqual((self.project / "parts/body.tex").read_bytes(), b"body")

    def test_links_devices_traversal_and_duplicates_never_publish(self):
        for name, kind, payload in [("../escape", tarfile.REGTYPE, b"x"),
                                    ("/absolute", tarfile.REGTYPE, b"x"),
                                    ("link", tarfile.SYMTYPE, b"../outside"),
                                    ("link", tarfile.LNKTYPE, b"main.tex"),
                                    ("device", tarfile.CHRTYPE, b""),
                                    ("main.tex", tarfile.REGTYPE, b"second")]:
            with self.subTest(name=name, kind=kind):
                self.make_archive([("main.tex", tarfile.REGTYPE, b"first"), (name, kind, payload)])
                with self.assertRaises(ValueError):
                    fetch.extract_source(self.archive, self.project, "main.tex", False)
                self.assertFalse(self.project.exists())
                self.assertFalse((self.root / "escape").exists())

    def test_budgets_reject_before_replacing_existing_project(self):
        self.project.mkdir()
        (self.project / "main.tex").write_bytes(b"last good")
        self.make_archive([("main.tex", tarfile.REGTYPE, b"12345")])
        with patch.object(fetch, "MAX_SOURCE_FILE_BYTES", 4):
            with self.assertRaises(ValueError):
                fetch.extract_source(self.archive, self.project, "main.tex", True)
        self.assertEqual((self.project / "main.tex").read_bytes(), b"last good")
        with patch.object(fetch, "MAX_SOURCE_MEMBERS", 0):
            with self.assertRaises(ValueError):
                fetch.extract_source(self.archive, self.project, "main.tex", True)

    def test_gzip_source_has_bounded_decompression(self):
        self.archive.write_bytes(gzip.compress(b"x" * 32))
        with patch.object(fetch, "MAX_SOURCE_FILE_BYTES", 16):
            with self.assertRaises(ValueError):
                fetch.extract_source(self.archive, self.project, "../main.tex", False)
        self.assertFalse(self.project.exists())
        fetch.extract_source(self.archive, self.project, "../main.tex", False)
        self.assertEqual((self.project / "main.tex").read_bytes(), b"x" * 32)

    def test_hidden_pax_metadata_counts_toward_decompression_budget(self):
        with tarfile.open(self.archive, "w:gz", format=tarfile.PAX_FORMAT) as archive:
            entry = tarfile.TarInfo("main.tex")
            entry.pax_headers = {"comment": "x" * 100_000}
            entry.size = 1
            archive.addfile(entry, io.BytesIO(b"x"))
        with patch.object(fetch, "MAX_SOURCE_BYTES", 16):
            with self.assertRaisesRegex(ValueError, "decoded source archive"):
                fetch.extract_source(self.archive, self.project, "main.tex", False)
        self.assertFalse(self.project.exists())


class CorpusLockTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.output = Path(self.tmp.name) / "corpus"
        self.manifest = Path(self.tmp.name) / "manifest.json"
        self.manifest.write_text(json.dumps({"cases": [
            {"arxiv_id": name, "version": "v1", "title": name, "toplevel": "main.tex",
             "license": "http://creativecommons.org/publicdomain/zero/1.0/",
             "source_url": f"https://example.invalid/{name}.src",
             "pdf_url": f"https://example.invalid/{name}.pdf"}
            for name in ("first", "second")]}))
        self.events = []

    def fetch(self, *arguments):
        def urlopen(request, timeout):
            self.events.append(request.full_url.rsplit("/", 1)[1])
            return io.BytesIO(request.full_url.encode())

        with (patch.object(fetch.urllib.request, "urlopen", urlopen),
              patch.object(fetch.time, "sleep", self.events.append),
              patch("sys.argv", ["fetch", "--manifest", str(self.manifest),
                                 "--output", str(self.output), *arguments])):
            fetch.main()
        return json.loads((self.output / "corpus-lock.json").read_text())

    def test_every_pair_of_requests_is_spaced_and_a_cached_run_sends_none(self):
        self.fetch()
        self.assertEqual(self.events, ["first.src", 3.0, "first.pdf", 3.0,
                                       "second.src", 3.0, "second.pdf"])
        self.events.clear()
        self.fetch()
        self.assertEqual(self.events, [])

    def test_lock_describes_the_files_that_are_really_present(self):
        partial = self.fetch("--case", "second")
        self.assertEqual([case["arxiv_id"] for case in partial["cases"]], ["second"])
        complete = self.fetch("--case", "first")
        self.assertEqual([case["arxiv_id"] for case in complete["cases"]], ["first", "second"])
        case = complete["cases"][0]
        self.assertEqual((case["version"], case["toplevel"]), ("v1", "main.tex"))
        for kind, path in (("source", "raw/first.src"), ("pdf", "pdfs/first.pdf")):
            digest = hashlib.sha256((self.output / path).read_bytes()).hexdigest()
            self.assertEqual(case[f"{kind}_sha256"], digest)
