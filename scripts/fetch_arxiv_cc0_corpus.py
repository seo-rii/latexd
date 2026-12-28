#!/usr/bin/env python3
from __future__ import annotations

import argparse
import bz2
import gzip
import hashlib
import json
import lzma
import shutil
import tarfile
import tempfile
import time
import urllib.request
from pathlib import Path, PurePosixPath


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_MANIFEST = ROOT / "fixtures" / "arxiv-oracle" / "cc0-smoke.json"
DEFAULT_OUTPUT = Path.home() / ".cache" / "latexd" / "arxiv-cc0"
USER_AGENT = "corpus-fetch/0.1"
MAX_DOWNLOAD_BYTES = 256 * 1024 * 1024
MAX_SOURCE_BYTES = 512 * 1024 * 1024
MAX_SOURCE_FILE_BYTES = 128 * 1024 * 1024
MAX_SOURCE_MEMBERS = 10_000


def read_manifest(path: Path) -> list[dict[str, object]]:
    payload = json.loads(path.read_text(encoding="utf-8"))
    cases = payload.get("cases")
    if not isinstance(cases, list):
        raise ValueError(f"{path} does not contain a cases array")
    return cases


class SpacedOpener(urllib.request.HTTPRedirectHandler):
    """Open URLs with a pause before every request except the first.

    arXiv answers a source URL with a redirect, and a redirect is a request too.
    """

    def __init__(self, delay: float) -> None:
        self.delay = delay
        self.requested = False
        self.opener = urllib.request.build_opener(self)

    def wait(self) -> None:
        if self.requested and self.delay:
            time.sleep(self.delay)
        self.requested = True

    def open(self, url: str):
        self.wait()
        request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
        return self.opener.open(request, timeout=60)

    def redirect_request(self, *arguments):
        redirected = super().redirect_request(*arguments)
        if redirected is not None:
            self.wait()
        return redirected


def download(opener: SpacedOpener, url: str, target: Path, force: bool) -> None:
    if target.exists() and target.stat().st_size > 0 and not force:
        if target.stat().st_size > MAX_DOWNLOAD_BYTES:
            raise ValueError("cached corpus download exceeds byte budget")
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp = target.with_suffix(target.suffix + ".tmp")
    try:
        with opener.open(url) as response:
            with tmp.open("wb") as handle:
                total = 0
                while chunk := response.read(1024 * 1024):
                    total += len(chunk)
                    if total > MAX_DOWNLOAD_BYTES:
                        raise ValueError("corpus download exceeds byte budget")
                    handle.write(chunk)
        tmp.replace(target)
    finally:
        tmp.unlink(missing_ok=True)


def safe_extract_tar(source: Path, target: Path) -> bool:
    # Bound the entire decoded stream before tarfile sees a PAX/GNU header: its
    # hidden metadata is consumed before the iterator yields a regular member.
    with source.open("rb") as raw:
        magic = raw.read(6)
    opener = (gzip.open if magic.startswith(b"\x1f\x8b") else
              bz2.open if magic.startswith(b"BZh") else
              lzma.open if magic.startswith(b"\xfd7zXZ\x00") else open)
    with tempfile.TemporaryFile() as decoded, opener(source, "rb") as stream:
        total = 0
        while chunk := stream.read(min(1024 * 1024, MAX_SOURCE_BYTES - total + 1)):
            total += len(chunk)
            if total > MAX_SOURCE_BYTES:
                raise ValueError("decoded source archive exceeds extraction budget")
            decoded.write(chunk)
        decoded.seek(0)
        return extract_decoded_tar(decoded, target)


def extract_decoded_tar(decoded, target: Path) -> bool:
    try:
        with tarfile.open(fileobj=decoded, mode="r:") as archive:
            members = []
            names = set()
            total = 0
            target_root = target.resolve()
            for member in archive:
                path = PurePosixPath(member.name)
                if path.is_absolute() or ".." in path.parts or "\\" in member.name:
                    raise ValueError(f"unsafe tar path: {member.name}")
                if not (member.isfile() or member.isdir()):
                    raise ValueError(f"unsupported tar entry: {member.name}")
                if path in names and not member.isdir():
                    raise ValueError(f"duplicate tar file: {member.name}")
                names.add(path)
                total += member.size
                if (len(members) >= MAX_SOURCE_MEMBERS or member.size < 0
                        or member.size > MAX_SOURCE_FILE_BYTES or total > MAX_SOURCE_BYTES):
                    raise ValueError("source archive exceeds extraction budget")
                member_path = (target / member.name).resolve()
                if target_root != member_path and target_root not in member_path.parents:
                    raise ValueError(f"tar member escapes output directory: {member.name}")
                members.append(member)
            # Validate the whole archive before writing; never materialize links,
            # devices, executable permissions, or archive ownership metadata.
            for member in members:
                destination = target / member.name
                if member.isdir():
                    destination.mkdir(parents=True, exist_ok=True)
                else:
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    with archive.extractfile(member) as source_file, destination.open("wb") as output:
                        shutil.copyfileobj(source_file, output)
            return True
    except tarfile.TarError:
        return False


def extract_source(source: Path, target: Path, toplevel: str, force: bool) -> None:
    if target.exists() and any(target.iterdir()) and not force:
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    # A rejected or interrupted archive must never become a reusable project.
    with tempfile.TemporaryDirectory(prefix=".latexd-source-", dir=target.parent) as staging:
        prepared = Path(staging) / "project"
        prepared.mkdir()
        if not safe_extract_tar(source, prepared):
            try:
                with gzip.open(source, "rb") as compressed:
                    payload = compressed.read(MAX_SOURCE_FILE_BYTES + 1)
            except OSError:
                with source.open("rb") as raw:
                    payload = raw.read(MAX_SOURCE_FILE_BYTES + 1)
            if len(payload) > MAX_SOURCE_FILE_BYTES:
                raise ValueError("source file exceeds extraction budget")
            output_name = Path(toplevel).name or "main.tex"
            (prepared / output_name).write_bytes(payload)
        if target.exists():
            shutil.rmtree(target)
        prepared.replace(target)


def file_sha256(path: Path) -> str:
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def corpus_lock(cases: list[dict[str, object]], output: Path) -> dict[str, object]:
    """Describe every complete manifest case under output, with its real hashes."""
    locked = []
    for case in cases:
        arxiv_id = str(case["arxiv_id"])
        source = output / "raw" / f"{arxiv_id}.src"
        pdf = output / "pdfs" / f"{arxiv_id}.pdf"
        toplevel = output / "sources" / arxiv_id / str(case["toplevel"])
        if not (source.is_file() and pdf.is_file() and toplevel.is_file()):
            continue
        locked.append(
            {
                "arxiv_id": arxiv_id,
                "version": case["version"],
                "license": case["license"],
                "toplevel": case["toplevel"],
                "source_url": case["source_url"],
                "source_sha256": file_sha256(source),
                "pdf_url": case["pdf_url"],
                "pdf_sha256": file_sha256(pdf),
            }
        )
    return {"schema_version": 1, "cases": locked}


def check_cached_versions(cases: list[dict[str, object]], lock_path: Path) -> None:
    """Cached files have no version in their names, so compare it with the lock."""
    if not lock_path.is_file():
        return
    lock = json.loads(lock_path.read_text(encoding="utf-8"))
    locked = {case["arxiv_id"]: case["version"] for case in lock["cases"]}
    stale = [
        str(case["arxiv_id"]) for case in cases
        if locked.get(case["arxiv_id"], case["version"]) != case["version"]
    ]
    if stale:
        options = " ".join(f"--case {arxiv_id}" for arxiv_id in stale)
        raise SystemExit(f"cached in another version, fetch again with: --force {options}")


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Fetch local CC0 arXiv PDF/source corpus for latexd oracle tests."
    )
    parser.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST)
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument("--case", action="append", default=[], help="arXiv id to fetch")
    parser.add_argument("--limit", type=int, default=0, help="maximum number of cases to fetch")
    parser.add_argument("--force", action="store_true", help="redownload and re-extract")
    parser.add_argument("--delay", type=float, default=3.0, help="delay between arXiv requests")
    args = parser.parse_args()

    manifest_cases = read_manifest(args.manifest)
    cases = manifest_cases
    selected = set(args.case)
    if selected:
        cases = [case for case in cases if str(case["arxiv_id"]) in selected]
    if args.limit > 0:
        cases = cases[: args.limit]

    args.output.mkdir(parents=True, exist_ok=True)
    lock_path = args.output / "corpus-lock.json"
    check_cached_versions(
        [case for case in manifest_cases if not (args.force and case in cases)], lock_path
    )
    opener = SpacedOpener(args.delay)
    for case in cases:
        arxiv_id = str(case["arxiv_id"])
        toplevel = str(case["toplevel"])
        print(f"fetching {arxiv_id} ({case['title']})")
        raw_source = args.output / "raw" / f"{arxiv_id}.src"
        pdf = args.output / "pdfs" / f"{arxiv_id}.pdf"
        download(opener, str(case["source_url"]), raw_source, args.force)
        download(opener, str(case["pdf_url"]), pdf, args.force)
        extract_source(
            raw_source,
            args.output / "sources" / arxiv_id,
            toplevel,
            args.force,
        )

    lock = corpus_lock(manifest_cases, args.output)
    lock_path.write_text(json.dumps(lock, indent=2) + "\n", encoding="utf-8")
    print(f"corpus ready: {args.output}")


if __name__ == "__main__":
    main()
