# ADR: Native pdfTeX format dumps as a bounded preamble experiment

Original probe 2026-09-08. Full-document evaluation 2026-12-27.

## Decision

Use the internal mini-kernel for approximate Fast Preview and clean native
pdfTeX as the reference engine for the measured classic TeX profile. Keep the
current external adapter for final PDF layout, geometry and resources.
Do not enable native format reuse in production. A successful dump by itself
says nothing about the effects, open files or pages that a resumed process
must reproduce.

The choice applies to the current two-mode architecture. Selecting a single
incremental production core still requires a representative paper corpus and
the continuation hooks below. This evaluation covers neither Unicode math nor
other candidate engines.

## Original controlled fixtures

Run [the probe](../scripts/probe_pdftex_format.py) from the repository root with
a fresh output directory:

```sh
python3 scripts/probe_pdftex_format.py \
  --output .codex/engine-poc/reproduction \
  --corpus .codex/corpus/cc0
```

The measured run is [run-2/report.json](../.codex/engine-poc/run-2/report.json).
It contains the fixture manifest, input hashes, executable hash, recorded file
paths and first observed hashes, commands, PIDs, exit statuses, timings, and
comparison results. Inputs and output effects live in separate directories for
the clean, dump, and restored processes. The original corpus directories are
hashed before and after copying and remain unchanged. This wrapper supplies the
immutable input boundary; pdfTeX itself does not create a project revision.

The available engine was pdfTeX 1.40.24, TeX Live 2022/Debian, with the installed
LaTeX kernel and packages. The probe records 222 system input files. This is an
observed local environment, not a frozen, distributable TeX Live 2025 profile.
Missing packages were not installed and original papers were not patched.

The native interface is documented in the installed primary manual
`/usr/share/man/man1/pdftex.1.gz`: `-ini` enters format-dump mode, `-fmt` selects
the format, `-recorder` records file paths, and `-no-shell-escape` disables
external commands. The installed `latex.ltx` also ends its initialization with
`\dump`. The probe uses these native facilities; it adds no checkpoint hooks to
pdfTeX. It holds `jobname=main` and the execution date constant across lanes.

## Results

The experiment comprises **20 controlled fixtures, not 20 papers**: 16 positive
preamble candidates and four state/effect boundary probes. Each successful
output runs three passes, then compares exact extracted text, all page pixels
at 72 DPI, and emitted `.aux`, `.toc`, `.out`, `.idx`, and `.effect` files. PDF
bytes are recorded but are not the equality oracle.

| Probe | Measured result |
| --- | --- |
| 16 supported fixture candidates | 16/16 match text, all 17 page rasters, and file effects |
| Classes/layout | `article`, `amsart`, two columns |
| Math/resources | AMS math, embedded graphics, T1 font encoding, tables |
| Semantic state | References, TOC, nested macros, catcodes, local/global groups, registers, included preamble, hyperref, theorem |
| Immediate preamble write | Dump and restore succeed; pixels match, output file effect is absent after restore |
| Open write stream | Dump and restore succeed; pixels match, body write does not reproduce the clean output file |
| Open group | Native dump rejects the group boundary |
| After shipout | Dump succeeds; isolated restore fails looking for `main.aux` |

The after-shipout result establishes a failure of this isolated format-only
recipe. It is not a claim that every possible engine fork or effect-restoring
adapter must fail. The experiment does not save the input stack, earlier PDF
pages, open streams, or a transactional journal and does not establish a safe
mid-document continuation API.

An additional dependency mutation experiment captures `defs.tex` containing
`ALPHA`, builds its format, and changes the live file to `BRAVO`. The captured
bytes remain unchanged. A clean new revision emits `BRAVO`; reusing the old
format against the new directory emits `ALPHA`. All four assertions pass. A
future adapter must therefore validate the preamble readset and environment
before selecting a format. The native format loader does not invalidate changed
inputs on behalf of the caller.

The original six CC0 paper probes stopped at the literal preamble boundary.

| arXiv source | Dump result in installed TeX Live 2022 |
| --- | --- |
| 2404.05196v2 | Success in the preamble probe |
| 2602.14379v1 | Missing `algorithm.sty` |
| 2508.10038v1 | Missing `algorithm2e.sty` |
| 2403.07956v1 | Missing `algorithm.sty` |
| 2102.03748v1 | Missing `algorithmicx.sty` |
| 2302.01837v1 | Missing `revtex4-2.cls` |

These five failures describe the local reference environment, not latexd
compatibility or intrinsic format-dump limitations. One successful preamble is
not a successfully rendered paper and is not counted as corpus coverage.

## Limits of the controlled fixtures

The final run exited 0 in 41.26 seconds, issued 231 bounded subprocesses, and
produced approximately 349 MB before the report. Positive fixture formats were
6.48–6.63 MB each. Each subprocess has a 25-second wall timeout, 20-second CPU
limit, 1 GiB address-space limit, and 32 MiB file limit; controlled fixture output
has a 500 MiB budget. Shell escape and automatic font/format generation are off.
These are experiment limits, not a production sandbox contract.

The final run's median native pass was 217.4 ms clean and 167.8 ms restored, with
a 518.9 ms median dump. An earlier run on the shared machine measured 167.7 ms
clean and 167.5 ms restored. These small sequential samples do not establish a
speedup, p95 latency, edit-to-visible response, or process-startup-free reuse.

## Full-document comparison

[The document probe](../scripts/probe_pdftex_documents.py) reads the six
archives and reference PDFs in the existing [CC0 manifest](../fixtures/arxiv-oracle/cc0-smoke.json).
A separate TeX Live group covers 16 installed manuals and examples, including
font encoding, typography, tables, indexing, links, KOMA-Script and a report.
These are full input files from the installed distribution. Their selection
does not represent the population of arXiv submissions.

Run from the repository root on the measured Debian TeX Live 2022 installation.
Supply an existing local corpus and a built binary. Omit `--latexd` for the
native comparison alone.

```sh
python3 scripts/probe_pdftex_documents.py \
  --corpus .codex/corpus/cc0 \
  --latexd target/debug/latexd --jobs 2 \
  --output .codex/engine-poc/full-documents
```

The [profile lock](../scripts/pdftex-documents.lock.json) pins each unpacked
project's names and bytes, entry point, reference PDF where available, native
executables, search roots, environment, package and font tree digests, format
and file indexes. The tool checks those identities before execution and checks
the native profile again afterwards. A second digest covers files observed by
the TeX recorder across all native passes. A mismatch exits with failure. On
another installation, `--capture` writes a candidate `profile.json` alongside
`report.json` in a new private output directory and leaves the checked-in lock
unchanged. The default is one worker. `--jobs 2` allows two documents to run
concurrently in separate projects. The tool retains `partial.json` on an
interrupted run. An incomplete observation is recorded in
`observation_errors` and excluded from equality, while independent measurements
continue. A successful probe exit describes completion of the measurements.
Read the per-case statuses and error fields before counting matches.
Compare the profiles before interpreting results across machines.
The internal binary hash is reported separately so its revisions can vary.

Each native clean build runs the original project in a fresh directory for
three passes. For a successful build, the probe tries the first literal
`\begin{document}` at the start of a line after optional indentation. It
preserves the source bytes and job name, dumps the prefix once and copies only
the format into another pristine project for three body passes. This split is
specific to reviewed sources. Production code cannot infer a safe TeX semantic
boundary with this regular expression.

The dump recorder must name the job's new, nonempty local `.fmt` as its
only format output. The probe records its SHA-256 digest, copies the file
without replacing project inputs and checks that digest before and after
each of the three restore passes. Each pass must record that local format
as its only format input and must not write a format. Both observations
include `format_sha256` on success. A failed check excludes that pair from
the comparison. These checks identify the file used for restoration.
The output comparison below separately tests the restored state.

An isolated pdfTeX 1.40.28 check used a minimal INITEX base format and a
one-page rule fixture. The recorder reported `OUTPUT trial.fmt` for the
34,798-byte dump and `INPUT ./trial.fmt` on all three restore passes.
The clean and restored PDFs matched in bytes, page pixels and file effects.
This exercises recorder and copy handling. The fixture contains no glyphs
or LaTeX packages and adds no paper to the historical comparison.

A match requires equal page counts, exact `pdftotext -layout` results, every
page's 72 DPI raster and final file changes outside diagnostic logs, recorder,
format and primary PDF. A file effect from the dump also disqualifies reuse.
This comparison cannot detect all interleaved stream activity or measure a
complete effect journal. PDF byte hashes are diagnostic. The internal lane
uses the single `latexd render-ir` debug export with initially empty auxiliary
state. Its output is compared separately against native clean PDFs and the
original arXiv PDFs where available. The measurement excludes daemon caching,
multi-pass preview convergence, final export latency and viewer behavior.

The current probe also requires a nonempty PDF recorded as an output of the
last native pass. It checks the file identity, size and timestamps against
any earlier PDF and rejects an unchanged file. It verifies the page numbers
of every raster batch and rejects conflicting hashes for the same recorded
system input across passes or documents. A missing file-effect inventory or
partial PDF comparison yields `incomplete_observation`. For a mismatch,
`restore_differences` lists the one-based raster pages, changed file effects,
effects unique to each lane and all dump effects. The tests use synthetic
outputs to exercise these checks, including the KOMA-Script failure pattern,
without a TeX installation or corpus download. The historical measurements
below predate these checks.

```sh
python3 -m unittest scripts.tests.test_probe_pdftex_documents
```

The probe needs reviewed local sources and a trusted binary. It runs without
shell escape, automatic font generation or inherited user TeX paths, with the
fixture probe's CPU, address-space and file limits, a 180-second wall limit per
subprocess and a 96-page observation cap. Raw rasters are processed in groups
of four pages and removed. The lock records a local package and font identity.
It does not package a portable runtime, freeze linked system libraries or
provide a sandbox for untrusted projects.

### Measured results

The 2026-12-27 comparison used the debug binary built from `6dc85f43` and
the installed pdfTeX 1.40.24. The lock covers 19,993 package, font, configuration
and index entries. The native recorder observed 490 distinct system inputs.
The local run issued 257 bounded commands. Its private report is in
`.codex/engine-poc/documents-3/report.json`. No project sources, reference
PDFs, native formats or build directories are part of the checked-in evidence.

| Cohort | Attempted | Internal IR PDF observed | Native clean PDF observed | Restore fully matches clean |
| --- | ---: | ---: | ---: | ---: |
| CC0 papers | 6 | 3 | 1 | 1 of 1 |
| TeX Live manuals and examples | 16 | 16 | 6 | 5 of 6 |

- All six reference PDFs were observed across 101 pages. The restored
  `2404.05196v2` matched its clean build on all ten pages and file effects.
  The clean build and arXiv reference agreed on the page count but differed
  in text and pixels. The other five native builds hit the same missing
  packages or class as the original preamble probes.
- The successful supplementary restores were `mathtestx`, `epsf-doc`,
  `path-doc`, `scrjura-example-en` and `user-guide`, covering 22 pages.
  The one-page `scrlayer-notecolumn-example-en` produced **different text,
  pixels, `.aux` and `.toc`** despite matching page count, a matching `.slnc`
  and no extra final dump files. A clean dump directory and a matching page
  count are insufficient grounds for reuse.
- Of the ten supplementary cases without a clean PDF observation, seven
  failed on missing fonts, one on font expansion and one on an incomplete
  conditional. `etex_man` exited successfully on all three TeX passes but
  `pdfinfo` could not observe the expected PDF. Those ten cases provide no
  evidence for or against restoration.
- The internal export differed in text and pixels on all seven native pairs.
  Only two pairs matched page count. The three internal paper PDFs each had
  one more page than the arXiv reference. `2102.03748v1` and `2602.14379v1`
  hit the 32 MiB per-file limit during debug export. `2302.01837v1` hit the
  wall limit. These resource failures concern the bounded diagnostic command.
  The production compiler uses a different output path.

A second check recomputed every project and reference digest, the entire
profile and all 490 observed hashes. Fresh native replays reproduced both the
ten-page paper match and the one-page KOMA-Script mismatch. Each lane matched
its own earlier text, pixels and final file effects.

The 22 attempted documents contain six papers and only one native paper pair.
This leaves the representative 20–30 document coverage gate open. A broader
profile must supply the missing classes, packages and fonts and collect
additional independent paper pairs before a production core replacement.

## Required continuation hooks

A replacement engine must expose these boundaries before it can own incremental
execution. The controlled failures above make them independently testable.

| Boundary | Required evidence before reuse |
| --- | --- |
| Semantic state | Capture or reject open groups, registers, catcodes, active builders, input stacks and pending expansion. Resume from an identified token boundary. |
| Dependencies | Bind the revision, engine build, format, package and font profile, every resolved input and failed lookup. A changed dependency or resolution must invalidate the checkpoint. |
| File effects | Isolate each pass, track reads and writes, and atomically commit one ordered effect journal. Reject an open stream until its contents and position can be restored. |
| Shipout | Retain completed pages, resource identities and executed anchors. Expose page and auxiliary state at a safe boundary before considering tail reuse. |
| Fallback | On missing evidence, resource overflow or a failed resume, recompile cleanly on the same immutable revision and preserve the last good published artifact. |

A standalone native format cannot supply all of these hooks. For now, keep
format restoration confined to the experiment and require clean differential
checks for every proposed extension.
