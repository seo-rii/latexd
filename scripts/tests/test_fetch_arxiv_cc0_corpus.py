import contextlib
import gzip
import hashlib
import importlib.util
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
from pathlib import Path
import tarfile
import tempfile
import threading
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
        self.events = []
        events = self.events

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *arguments):
                pass

            def do_GET(self):
                events.append(self.path)
                # arXiv redirects a source URL in the same way.
                redirect = self.path.startswith("/e-print/")
                body = b"" if redirect else self.path.encode()
                self.send_response(301 if redirect else 200)
                if redirect:
                    self.send_header("Location", self.path.replace("/e-print/", "/src/"))
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{server.server_port}"
        self.write_manifest("v1")

    def write_manifest(self, version):
        self.manifest.write_text(json.dumps({"cases": [
            {"arxiv_id": name, "version": version, "title": name, "toplevel": "main.tex",
             "license": "http://creativecommons.org/publicdomain/zero/1.0/",
             "source_url": f"{self.url}/e-print/{name}{version}",
             "pdf_url": f"{self.url}/pdf/{name}{version}"}
            for name in ("first", "second")]}))

    def fetch(self, *arguments):
        with (patch.object(fetch.time, "sleep", self.events.append),
              patch.dict("os.environ", {"no_proxy": "127.0.0.1"}),
              patch("sys.argv", ["fetch", "--manifest", str(self.manifest),
                                 "--output", str(self.output), *arguments]),
              contextlib.redirect_stdout(io.StringIO())):
            fetch.main()
        return json.loads((self.output / "corpus-lock.json").read_text())

    def test_every_request_is_spaced_also_after_a_redirect_and_a_cached_run_sends_none(self):
        self.fetch()
        requests = ["/e-print/firstv1", "/src/firstv1", "/pdf/firstv1",
                    "/e-print/secondv1", "/src/secondv1", "/pdf/secondv1"]
        self.assertEqual(self.events[::2], requests)
        self.assertEqual(self.events[1::2], [3.0] * 5)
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

    def test_files_of_an_older_version_never_get_the_new_version_in_the_lock(self):
        self.fetch()
        self.write_manifest("v2")
        # Also refused when only the other paper would be fetched again.
        for arguments in ((), ("--case", "first"), ("--case", "first", "--force")):
            with self.subTest(arguments=arguments), self.assertRaisesRegex(
                    SystemExit, "--force .*--case second"):
                self.fetch(*arguments)
        lock = self.fetch("--force", "--case", "first", "--case", "second")
        self.assertEqual({case["version"] for case in lock["cases"]}, {"v2"})
        self.assertEqual((self.output / "sources/first/main.tex").read_text(), "/src/firstv2")
