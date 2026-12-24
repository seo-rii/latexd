//! Compiles through a persistent session of the installed TeX engine.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

use anyhow::{Context, Result};
use camino::{Utf8Path, Utf8PathBuf};
use hmr_protocol::{Diagnostic, DiagnosticLevel, PagePreviewArtifact};
use tex_native_session::{
    BuildReport, Cancel, DocumentBuilder, DocumentConfig, DraftDocument, EngineKind, RunError,
    SourceFile, SyncItem, diagnostics::Severity, document::PS2PDF, local_epoch, parse_synctex,
};
use tex_world::CompilerMode;

use crate::{
    compiler::{ArtifactSyncSpan, CompileRequest, PageArtifactMeta, PageSyncMapArtifact},
    external_pages::{ExtractionOptions, LinkTarget, extract_pages, page_artifact_url},
};

const MAX_PDF_BYTES: u64 = 256 * 1024 * 1024;

/// The engine for `mode`, if everything it needs is installed.
pub(crate) fn installed_engine(mode: CompilerMode) -> Option<EngineKind> {
    let (engine, programs): (_, &[&str]) = match mode {
        CompilerMode::PdfLatex => (EngineKind::PdfLatex, &["pdflatex"]),
        CompilerMode::XeLatex => (EngineKind::XeLatex, &["xelatex", "xdvipdfmx"]),
        CompilerMode::LuaLatex => (EngineKind::LuaLatex, &["lualatex"]),
        CompilerMode::LatexDvipsPs2Pdf => (EngineKind::LatexDvips, &["latex", "dvips", PS2PDF.0]),
    };
    programs
        .iter()
        .all(|program| which::which(program).is_ok())
        .then_some(engine)
}

/// The engine that a document needs, if `engine` has said that it cannot typeset it.
fn needed_engine(transcript: &[u8], engine: EngineKind) -> Option<CompilerMode> {
    // TeX breaks lines anywhere.
    let mut said = String::from_utf8_lossy(transcript).into_owned();
    said.retain(|character| !character.is_whitespace());
    let says = |texts: &[&str]| texts.iter().any(|text| said.contains(text));
    let for_both = says(&[
        "packagerequireseitherXeTeX",
        "XeTeXorLuaTeXisrequired",
        "Cannotberunwithpdf",
    ]);
    let for_luatex = says(&[
        "LuaTeXisrequired",
        "LuaLaTeXismandatory",
        "\\ifnum\\luatexversion",
    ]);
    match engine {
        EngineKind::PdfLatex if for_both => Some(CompilerMode::XeLatex),
        EngineKind::PdfLatex | EngineKind::XeLatex if for_luatex => Some(CompilerMode::LuaLatex),
        EngineKind::PdfLatex
            if says(&["XeTeXisrequired", "packagerequiresXeTeX", "onlywithXeTeX"]) =>
        {
            Some(CompilerMode::XeLatex)
        }
        EngineKind::PdfLatex
            if says(&[
                "WrongDVImodedriveroption`dvips'",
                "WrongDVImodedriveroption`hypertex'",
                "Unknowngraphicsextension:.EPS.",
                "Unknowngraphicsextension:.ps.",
            ]) =>
        {
            Some(CompilerMode::LatexDvipsPs2Pdf)
        }
        _ => None,
    }
}

/// Changes when the document may need another engine than before.
fn setup_of(request: &CompileRequest, sources: &[SourceFile]) -> Result<blake3::Hash> {
    let mut setup = blake3::Hasher::new();
    let main =
        fs::read(request.root.join(&request.toplevel)).context("failed to read the document")?;
    let begin = b"\\begin{document}";
    let preamble = main.windows(begin.len()).position(|text| text == begin);
    setup.update(request.build_root.as_str().as_bytes());
    setup.update(request.toplevel.as_str().as_bytes());
    setup.update(&main[..preamble.unwrap_or(main.len())]);
    for file in sources {
        if matches!(file.path.extension(), Some("sty" | "cls")) {
            let hash = match file.hash {
                Some(hash) => hash,
                None => blake3::hash(&fs::read(&file.source)?),
            };
            setup.update(file.path.as_str().as_bytes());
            setup.update(hash.as_bytes());
        }
    }
    Ok(setup.finalize())
}

#[derive(Default)]
struct Sessions {
    active: Option<ActiveDocument>,
    /// The engine for a document that does not tell it, and the setup that needs it.
    discovered: Option<(blake3::Hash, EngineKind)>,
}

/// The engine session of the most recently compiled document. It outlives each
/// build, because its checkpoints are what makes the next build incremental.
#[derive(Clone, Default)]
pub(crate) struct NativeEngines {
    sessions: Arc<Mutex<Sessions>>,
    /// Whether documents may run any command.
    pub shell_escape: bool,
}

impl std::fmt::Debug for NativeEngines {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("NativeEngines")
    }
}

struct ActiveDocument {
    key: DocumentKey,
    builder: DocumentBuilder,
    // Dropped after the engine processes that run in it.
    _workspace: tempfile::TempDir,
}

#[derive(PartialEq, Eq)]
struct DocumentKey {
    build_root: Utf8PathBuf,
    toplevel: Utf8PathBuf,
    directory: Utf8PathBuf,
    engine: EngineKind,
    /// `\today` is part of the document.
    day: u64,
}

/// What a preview build knows beyond the compile request.
#[derive(Clone, Default)]
pub(crate) struct NativeContext {
    /// Content hashes of the files below the request root, if already known.
    pub hashes: Option<Arc<BTreeMap<Utf8PathBuf, String>>>,
    /// Pages of the published revision, which stays available during the build.
    pub previous_pages: Vec<PageArtifactMeta>,
    /// Receives page lists to show while the build is still running.
    pub drafts: Option<DraftSender>,
    pub cancel: Cancel,
}

pub(crate) type DraftSender = tokio::sync::mpsc::UnboundedSender<Vec<PagePreviewArtifact>>;

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct NativeBuildMeta {
    /// Engine CPU time skipped by resuming a checkpoint, and that of a cold run,
    /// for each pass.
    pub passes_us: Vec<[u64; 2]>,
    pub tools: Vec<String>,
    pub converged: bool,
    pub unchanged: bool,
    pub live_checkpoints: usize,
}

pub(crate) struct NativeOutcome {
    pub diagnostics: Vec<Diagnostic>,
    pub inputs: BTreeSet<Utf8PathBuf>,
    pub page_metadata: Vec<PageArtifactMeta>,
    pub page_artifacts: Vec<PagePreviewArtifact>,
    pub meta: NativeBuildMeta,
    pub external_processes: usize,
}

pub(crate) enum NativeFailure {
    Cancelled,
    Failed {
        message: String,
        diagnostics: Vec<Diagnostic>,
    },
}

impl From<anyhow::Error> for NativeFailure {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed {
            message: format!("{error:#}"),
            diagnostics: Vec::new(),
        }
    }
}

impl NativeEngines {
    /// Blocks until the build is finished or cancelled. Writes the revision's
    /// PDF, pages, transcript and source map below `rev-<rev>`.
    pub fn compile(
        &self,
        engine: EngineKind,
        request: &CompileRequest,
        pdf_path: &Utf8Path,
        context: &NativeContext,
    ) -> Result<NativeOutcome, NativeFailure> {
        let sources = project_sources(&request.root, &request.toplevel, context)?;
        let setup = request
            .manifest
            .compiler_is_assumed
            .then(|| setup_of(request, &sources))
            .transpose()?;
        // A panicking build leaves nothing worth resuming.
        let mut sessions = self.sessions.lock().unwrap_or_else(|poisoned| {
            let mut sessions = poisoned.into_inner();
            sessions.active = None;
            sessions
        });
        let mut engine = match sessions.discovered {
            Some((known, engine)) if Some(known) == setup => engine,
            _ => engine,
        };
        loop {
            let key = DocumentKey {
                build_root: request.build_root.clone(),
                toplevel: request.toplevel.clone(),
                directory: if request.manifest.compile_from_root {
                    Utf8PathBuf::new()
                } else {
                    request
                        .toplevel
                        .parent()
                        .map(Utf8Path::to_owned)
                        .unwrap_or_default()
                },
                engine,
                day: local_epoch() / 86_400,
            };
            let active = &mut sessions.active;
            if active.as_ref().is_none_or(|document| document.key != key) {
                *active = None;
                *active = Some(ActiveDocument::start(key, self.shell_escape)?);
            }
            let document = active.as_mut().context("engine session is missing")?;
            let (report, draft_pages) = build_with_drafts(document, request, context, &sources);
            let report = match report {
                Ok(report) => report,
                Err(RunError::Cancelled) => return Err(NativeFailure::Cancelled),
                Err(error) => {
                    let message = error.to_string();
                    return Err(NativeFailure::Failed {
                        message,
                        diagnostics: Vec::new(),
                    });
                }
            };
            if let Some(setup) = setup
                && report.has_errors()
                && let Ok(transcript) = fs::read(document.transcript())
                && let Some(needed) = needed_engine(&transcript, engine)
                && let Some(other) = installed_engine(needed)
            {
                tracing::info!(?needed, "the document needs another engine");
                sessions.discovered = Some((setup, other));
                engine = other;
                continue;
            }
            return publish(document, request, pdf_path, context, &draft_pages, &report);
        }
    }
}

/// Runs the build and, next to it, splits and announces the drafts it delivers.
/// Returns the pages that drafts have added to the revision directory.
fn build_with_drafts(
    document: &mut ActiveDocument,
    request: &CompileRequest,
    context: &NativeContext,
    sources: &[SourceFile],
) -> (Result<BuildReport, RunError>, Vec<PageArtifactMeta>) {
    let Some(announce) = &context.drafts else {
        let report = document.builder.build(sources, &context.cancel);
        return (report, Vec::new());
    };
    // Ghostscript renames glyphs, so only direct engine output qualifies.
    let engine_fonts = document.key.engine != EngineKind::LatexDvips;
    let (sender, receiver) = mpsc::channel::<DraftDocument>();
    let finished = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let stopped = &finished;
        let worker = scope.spawn(move || {
            let mut pages = Vec::new();
            let mut visible = context
                .previous_pages
                .iter()
                .map(|page| PagePreviewArtifact {
                    page_id: page.page_id.clone(),
                    pdf_url: page_artifact_url(&page.pdf_artifact_path),
                    svg_url: None,
                })
                .collect::<Vec<_>>();
            while let Ok(mut draft) = receiver.recv() {
                // Only the newest draft matters.
                while let Ok(newer) = receiver.try_recv() {
                    let _ = fs::remove_file(&draft.pdf);
                    draft = newer;
                }
                let bytes = fs::read(&draft.pdf);
                let _ = fs::remove_file(&draft.pdf);
                if stopped.load(Ordering::Relaxed) || context.cancel.is_cancelled() {
                    continue;
                }
                let shown = bytes.context("failed to read a draft").and_then(|bytes| {
                    let rest = if draft.complete { &[][..] } else { &visible };
                    draft_pages(&bytes, request, context, engine_fonts, rest, &mut pages)
                });
                match shown {
                    Ok(shown) => {
                        // The first draft can end before the edited page.
                        let same = |(a, b): (&PagePreviewArtifact, &PagePreviewArtifact)| {
                            a.page_id == b.page_id
                        };
                        if visible.len() != shown.len() || !visible.iter().zip(&shown).all(same) {
                            visible.clone_from(&shown);
                            // The receiver is gone if the daemon has moved on.
                            let _ = announce.send(shown);
                        }
                    }
                    Err(error) => tracing::debug!(rev = request.rev, "skipping a draft: {error:#}"),
                }
            }
            pages
        });
        let mut deliver = |draft: DraftDocument| drop(sender.send(draft));
        let report =
            document
                .builder
                .build_with_drafts(sources, Some(&mut deliver), &context.cancel);
        finished.store(true, Ordering::Relaxed);
        drop(sender);
        (report, worker.join().unwrap_or_default())
    })
}

/// The pages from a draft, followed by those of the visible pages that it does not reach.
fn draft_pages(
    pdf: &[u8],
    request: &CompileRequest,
    context: &NativeContext,
    engine_fonts: bool,
    visible: &[PagePreviewArtifact],
    known: &mut Vec<PageArtifactMeta>,
) -> Result<Vec<PagePreviewArtifact>> {
    let previous = [context.previous_pages.as_slice(), known.as_slice()].concat();
    let (metadata, mut artifacts) = extract_pages(
        pdf,
        &request.build_root,
        request.rev,
        &ExtractionOptions {
            links: LinkTarget::Latest,
            engine_fonts,
            partial: true,
            previous: &previous,
        },
    )?;
    let own_pages = format!("rev-{}/", request.rev);
    known.extend(
        metadata
            .into_iter()
            .filter(|page| page.pdf_artifact_path.as_str().starts_with(&own_pages)),
    );
    let mut shown = artifacts
        .iter()
        .map(|page| page.page_id.clone())
        .collect::<BTreeSet<_>>();
    // An edit can move a page across the seam; ids stay unique regardless.
    artifacts.extend(
        visible
            .iter()
            .skip(artifacts.len())
            .filter(|page| shown.insert(page.page_id.clone()))
            .cloned(),
    );
    Ok(artifacts)
}

impl ActiveDocument {
    fn start(key: DocumentKey, shell_escape: bool) -> Result<Self> {
        fs::create_dir_all(&key.build_root)?;
        let workspace = tempfile::Builder::new()
            .prefix("engine-")
            .tempdir_in(&key.build_root)
            .context("failed to create the engine workspace")?;
        let root = Utf8PathBuf::from_path_buf(workspace.path().join("work"))
            .map_err(|_| anyhow::anyhow!("the engine workspace path is not UTF-8"))?;
        let mut config = DocumentConfig::new(root, key.engine, key.toplevel.clone());
        config.directory = key.directory.clone();
        config.shell_escape = shell_escape;
        Ok(Self {
            builder: DocumentBuilder::new(config)?,
            key,
            _workspace: workspace,
        })
    }

    fn transcript(&self) -> Utf8PathBuf {
        let stem = self.key.toplevel.file_stem().unwrap_or("main");
        self.builder
            .workspace()
            .join(&self.key.directory)
            .join(format!("{stem}.log"))
    }
}

fn publish(
    document: &ActiveDocument,
    request: &CompileRequest,
    pdf_path: &Utf8Path,
    context: &NativeContext,
    draft_pages: &[PageArtifactMeta],
    report: &BuildReport,
) -> Result<NativeOutcome, NativeFailure> {
    let rev_dir = request.build_root.join(format!("rev-{}", request.rev));
    let workspace = document.builder.workspace();
    let stem = request.toplevel.file_stem().unwrap_or("main");
    let transcript = document.transcript();
    if transcript.exists() {
        fs::copy(&transcript, rev_dir.join(format!("{stem}.log")))
            .context("failed to keep the engine transcript")?;
    }
    let mut inputs = report.inputs.clone();
    inputs.insert(request.toplevel.clone());
    // The same record a `-recorder` run leaves, with inputs under the root they
    // were compiled from. It is checked for reads that bypassed the snapshot.
    let recorded = inputs
        .iter()
        .map(|path| request.root.join(path))
        .chain(report.installed_inputs.iter().cloned())
        .map(|path| format!("INPUT {path}\n"))
        .collect::<String>();
    fs::write(rev_dir.join(format!("{stem}.fls")), recorded)
        .context("failed to write the input record")?;

    let diagnostics = report
        .messages
        .iter()
        .map(|message| Diagnostic {
            level: match message.severity {
                Severity::Error => DiagnosticLevel::Error,
                Severity::Warning => DiagnosticLevel::Warning,
            },
            file: message
                .file
                .as_ref()
                .or(Some(&request.toplevel))
                .map(Utf8PathBuf::to_string),
            line: message.line,
            message: message.text.clone(),
        })
        .collect::<Vec<_>>();
    let Some(pdf) = &report.pdf else {
        let status = report.passes.last().map_or(0, |pass| pass.status);
        return Err(NativeFailure::Failed {
            message: format!("the engine produced no PDF (exit status {status})"),
            diagnostics,
        });
    };
    let size = fs::metadata(pdf)
        .context("failed to inspect the engine output")?
        .len();
    if size > MAX_PDF_BYTES {
        return Err(anyhow::anyhow!("external PDF exceeds the 256 MiB output budget").into());
    }
    let bytes = fs::read(pdf).context("failed to read the engine output")?;
    fs::write(pdf_path, &bytes).context("failed to publish the engine output")?;
    let (page_metadata, page_artifacts) = extract_pages(
        &bytes,
        &request.build_root,
        request.rev,
        &ExtractionOptions {
            links: LinkTarget::Latest,
            // Ghostscript renames glyphs, so only direct engine output qualifies.
            engine_fonts: document.key.engine != EngineKind::LatexDvips,
            partial: false,
            // Pages that a draft has shown must not be written a second time.
            previous: &[context.previous_pages.as_slice(), draft_pages].concat(),
        },
    )
    .unwrap_or_else(|error| {
        tracing::warn!(rev = request.rev, %error, "external PDF page adapter unavailable; keeping full-PDF passthrough");
        (Vec::new(), Vec::new())
    });
    if let Some(synctex) = &report.synctex
        && !page_metadata.is_empty()
    {
        let syncmap = source_map(
            &fs::read(synctex).context("failed to read the engine source map")?,
            workspace,
            &request.root,
            &inputs,
            &page_metadata,
        );
        fs::write(
            rev_dir.join("page-syncmap.json"),
            serde_json::to_vec(&syncmap).context("failed to encode the source map")?,
        )
        .context("failed to write the source map")?;
    }
    let passes_us = report
        .passes
        .iter()
        .map(|pass| [pass.resumed_ms, pass.total_ms].map(|time| (time * 1e3) as u64))
        .collect::<Vec<_>>();
    Ok(NativeOutcome {
        diagnostics,
        inputs,
        page_metadata,
        page_artifacts,
        external_processes: report.passes.len() + report.tools.len(),
        meta: NativeBuildMeta {
            passes_us,
            tools: report
                .tools
                .iter()
                .map(|tool| tool.program.clone())
                .collect(),
            converged: report.converged,
            unchanged: report.unchanged,
            live_checkpoints: document.builder.checkpoint_count(),
        },
    })
}

/// Files an editor's own LaTeX run leaves next to its document.
const JOB_FILES: &[&str] = &[
    "aux",
    "bcf",
    "blg",
    "dvi",
    "fdb_latexmk",
    "fls",
    "lof",
    "log",
    "lot",
    "nav",
    "out",
    "pdf",
    "run.xml",
    "snm",
    "synctex",
    "synctex.gz",
    "toc",
    "vrb",
    "xdv",
];

/// Lists what the engine may read. A manifest also calls files ignored that the
/// document does need, such as the figures that TikZ made in advance.
fn project_sources(
    root: &Utf8Path,
    toplevel: &Utf8Path,
    context: &NativeContext,
) -> Result<Vec<SourceFile>> {
    let mut paths = Vec::new();
    match &context.hashes {
        Some(hashes) => {
            for (path, hash) in hashes.iter() {
                paths.push((path.clone(), blake3::Hash::from_hex(hash).ok()));
            }
        }
        None => {
            let mut directories = vec![Utf8PathBuf::new()];
            while let Some(directory) = directories.pop() {
                let entries = root
                    .join(&directory)
                    .read_dir_utf8()
                    .with_context(|| format!("failed to list project directory {directory}"))?;
                for entry in entries {
                    let entry = entry?;
                    let path = directory.join(entry.file_name());
                    if matches!(path.as_str(), ".latexd" | ".git") {
                        continue;
                    }
                    match fs::metadata(entry.path()) {
                        Ok(metadata) if metadata.is_file() => paths.push((path, None)),
                        // Following links to directories could loop.
                        Ok(_) if entry.file_type()?.is_dir() => directories.push(path),
                        _ => {}
                    }
                }
            }
        }
    }
    let job = toplevel.with_extension("");
    let is_job_file = |path: &Utf8Path| {
        path.as_str()
            .strip_prefix(job.as_str())
            .and_then(|rest| rest.strip_prefix('.'))
            .is_some_and(|extension| JOB_FILES.contains(&extension))
    };
    // Papers do ship such files on purpose, but never with a transcript.
    let built_in_place = paths
        .iter()
        .any(|(path, _)| *path == job.with_extension("log") || *path == job.with_extension("fls"));
    Ok(paths
        .into_iter()
        .filter(|(path, _)| !(built_in_place && is_job_file(path)))
        .map(|(path, hash)| SourceFile {
            source: root.join(&path),
            path,
            hash,
        })
        .collect())
}

/// Connects each page to the source lines that were typeset on it.
fn source_map(
    synctex: &[u8],
    workspace: &Utf8Path,
    root: &Utf8Path,
    inputs: &BTreeSet<Utf8PathBuf>,
    pages: &[PageArtifactMeta],
) -> Vec<PageSyncMapArtifact> {
    let mut lines = BTreeMap::<Utf8PathBuf, Vec<u32>>::new();
    let mut positions = parse_synctex(synctex, workspace).into_iter();
    pages
        .iter()
        .map(|page| {
            let mut items = Vec::new();
            for item in positions.next().unwrap_or_default() {
                if !inputs.contains(&item.file) {
                    continue;
                }
                let starts = lines.entry(item.file.clone()).or_insert_with(|| {
                    fs::read(root.join(&item.file))
                        .map(|bytes| line_starts(&String::from_utf8_lossy(&bytes)))
                        .unwrap_or_default()
                });
                let output_start_utf8 = items.len() as u32;
                items.extend(sync_span(&item, starts, page, output_start_utf8));
            }
            PageSyncMapArtifact {
                page_id: page.page_id.clone(),
                index: page.index,
                width_pt: page.width_pt,
                height_pt: page.height_pt,
                items,
            }
        })
        .collect()
}

fn sync_span(
    item: &SyncItem,
    starts: &[u32],
    page: &PageArtifactMeta,
    output_start_utf8: u32,
) -> Option<ArtifactSyncSpan> {
    let line = item.line.checked_sub(1)? as usize;
    let (start, next) = (*starts.get(line)?, *starts.get(line + 1)?);
    let clamp = |value: f64, limit: u32| value.clamp(0.0, f64::from(limit)) as u32;
    let left_px = clamp(item.left.floor(), page.width_pt.saturating_sub(1));
    let top_px = clamp(item.top.floor(), page.height_pt.saturating_sub(1));
    Some(ArtifactSyncSpan {
        file: item.file.clone(),
        start_utf8: start,
        end_utf8: next.saturating_sub(1).max(start),
        // The engine's text is not decoded, so this only carries the order.
        output_start_utf8,
        output_end_utf8: output_start_utf8 + 1,
        left_px,
        right_px: clamp(item.right.ceil(), page.width_pt).max(left_px + 1),
        top_px,
        bottom_px: clamp(item.bottom.ceil(), page.height_pt).max(top_px + 1),
    })
}

/// Start offset of every line, and one past the end of the last line.
fn line_starts(text: &str) -> Vec<u32> {
    let mut starts = vec![0];
    starts.extend(
        text.bytes()
            .enumerate()
            .filter(|(_, byte)| *byte == b'\n')
            .map(|(index, _)| index as u32 + 1),
    );
    starts.push(text.len() as u32 + 1);
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engines_tell_when_a_document_is_for_another_one() {
        use {CompilerMode as Mode, EngineKind as Engine};
        for (engine, said, needed) in [
            (
                Engine::PdfLatex,
                "fontspec.sty:45: Fatal Package\n fontspec Error: The fontspec package requires either XeTeX or\n(fontspec)                      LuaTeX.",
                Some(Mode::XeLatex),
            ),
            (
                Engine::PdfLatex,
                "unicode-math.sty:40: Packa\nge unicode-math Error: Cannot be run with pdftex!\n(unicode-math)                Use XeLaTeX or LuaLaTeX instead.",
                Some(Mode::XeLatex),
            ),
            (
                Engine::PdfLatex,
                "xeCJK.sty:43: Critical Package \nxeCJK Error: The xeCJK package requires XeTeX to function.",
                Some(Mode::XeLatex),
            ),
            (
                Engine::PdfLatex,
                "* XeTeX is required to compile this document.\n* Sorry!",
                Some(Mode::XeLatex),
            ),
            (
                Engine::PdfLatex,
                "piton.sty:56: Critical Package\n piton Error: LuaLaTeX is mandatory.",
                Some(Mode::LuaLatex),
            ),
            (
                Engine::XeLatex,
                "luacode.sty:51: Package luac\node Error: LuaTeX is required for this package. Aborting..",
                Some(Mode::LuaLatex),
            ),
            (
                Engine::PdfLatex,
                "hyperref.sty:4062: Package hyp\nerref Error: Wrong DVI mode driver option `dvips',\n(hyperref)                because pdfTeX or LuaTeX is running in PDF mode.",
                Some(Mode::LatexDvipsPs2Pdf),
            ),
            (
                Engine::PdfLatex,
                "main.tex:9: LaTeX Error: Unknown graphics extension: .EPS.",
                Some(Mode::LatexDvipsPs2Pdf),
            ),
            (
                Engine::PdfLatex,
                "main.tex:9: Undefined control sequence.",
                None,
            ),
            (Engine::LuaLatex, "l.55 \\ifnum\\luatexversion", None),
        ] {
            assert_eq!(needed_engine(said.as_bytes(), engine), needed, "{said}");
        }
    }
}
