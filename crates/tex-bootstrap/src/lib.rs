pub mod build_policy;
mod session;
pub use session::{ProjectSession, ReusedWork};

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use camino::Utf8PathBuf;
use tex_layout::{DocumentLayout, LayoutOptions, layout_text};
use tex_pdf::render_pdf;
use tex_render_model::{
    ProvenanceSpan, RenderEvent, RenderEventEnvelope, SourceProvenance, SourceSpanRole,
};
use tex_tokens::ControlSequenceInterner;
use tex_vm::{
    SharedRenderEventPrefix, Vm, VmDiagnostic, VmModuleBoundary, VmModuleCheckpoint,
    VmModuleCheckpointKind, VmModuleTrace, VmReplayFrame, VmSnapshot, compile_format_snapshot,
};
use tex_world::{ProjectWorld, read_tex_source_lossy};

pub const MINI_KERNEL_SOURCE: &str = r##"
\def\par{ }
\def\relax{}
\def\latexdtitle{}
\def\latexdauthor{}
\def\latexddate{}
\def\latexdinstitute{}
\def\title#1{\gdef\latexdtitle{#1}\latexdsettitle{#1}}
\renewcommand{\author}[2][]{\gdef\latexdauthor{#2}\latexdsetauthor{#2}}
\def\date#1{\gdef\latexddate{#1}\latexdsetdate{#1}}
\def\maketitle{\latexdflushtitle\latexdtitle \latexdauthor \latexdinstitute \latexddate}
\newcommand{\thanks}[1]{}
\newcommand{\affil}[2][]{}
\newcommand{\institute}[1]{\gdef\latexdinstitute{#1}}
\newcommand{\email}[1]{#1}
\newcommand{\orcidID}[1]{}
\newcommand{\titlerunning}[1]{}
\newcommand{\authorrunning}[1]{}
\def\and{and}
\newcommand{\IEEEmembership}[1]{#1}
\newcommand{\keywords}[1]{#1}
\def\chapter#1{#1}
\def\subsection#1{#1}
\def\subsubsection#1{#1}
\def\paragraph#1{#1}
\def\subparagraph#1{#1}
\def\phantomsection{}
\def\addcontentsline#1#2#3{}
\def\addtocontents#1#2{}
\newcommand{\textcolor}[3][]{#3}
\def\color#1{}
\long\def\mbox#1{#1}
\long\def\fbox#1{#1}
\def\normalfont{}
\def\encodingdefault{OT1}
\def\familydefault{cmr}
\def\seriesdefault{m}
\def\shapedefault{n}
\def\rmdefault{cmr}
\def\sfdefault{cmss}
\def\ttdefault{cmtt}
\def\bfdefault{bx}
\def\mddefault{m}
\def\itdefault{it}
\def\sldefault{sl}
\def\scdefault{sc}
\def\rmfamily{}
\def\sffamily{}
\def\ttfamily{}
\def\bfseries{}
\def\itshape{}
\def\scshape{}
\def\mdseries{}
\def\rm{}
\def\bf{}
\def\it{}
\def\tt{}
\def\small{}
\def\footnotesize{}
\def\scriptsize{}
\def\tiny{}
\def\normalsize{}
\def\large{}
\def\Large{}
\def\LARGE{}
\def\huge{}
\def\Huge{}
\def\boldmath{}
\def\unboldmath{}
\def\frenchspacing{}
\def\centering{}
\def\raggedright{}
\def\raggedleft{}
\def\pagebreak{}
\def\nopagebreak{}
\def\noindent{}
\def\indent{}
\def\hfill{}
\def\vfill{}
\def\hfil{}
\def\vfil{}
\def\hspace#1{}
\def\vspace#1{}
\def\vskip#1{}
\def\hskip#1{}
\def\kern#1{}
\def\medskip{}
\def\smallskip{}
\def\bigskip{}
\def\linebreak{}
\def\nolinebreak{}
\def\sloppy{}
\def\fussy{}
\def\ref#1{[?]}
\def\pageref#1{[?]}
\def\eqref#1{(?)}
\def\autoref#1{[?]}
\def\nameref#1{[?]}
\def\cref#1{[?]}
\def\Cref#1{[?]}
\newcommand{\cite}[2][]{#2}
\newcommand{\citep}[2][]{#2}
\newcommand{\citet}[2][]{#2}
\def\href#1#2{#2}
\def\nolinkurl#1{#1}
\def\path#1{#1}
\def\hypersetup#1{}
\newdimen\linewidth
\newdimen\columnwidth
\newdimen\textwidth
\newdimen\textheight
\newdimen\parskip
\newdimen\hfuzz
\newdimen\vfuzz
\newdimen\overfullrule
\newskip\Urlmuskip
\newcount\hbadness
\newcount\vbadness
\def\textfraction{}
\def\floatpagefraction{}
\def\topfraction{}
\def\bottomfraction{}
\def\dblfloatpagefraction{}
\def\dbltopfraction{}
\def\arraystretch{1}
\def\labelenumiii{}
\def\theoremstyle#1{}
\def\nonumber{}
\def\notag{}
\def\tag#1{}
\def\hline{}
\def\cline#1{}
\newcommand{\toprule}[1][]{}
\newcommand{\midrule}[1][]{}
\newcommand{\bottomrule}[1][]{}
\def\cmidrule#1{}
\def\checkmark{x}
\def\left{}
\def\right{}
\def\middle{}
\def\big#1{#1}
\def\Big#1{#1}
\def\bigg#1{#1}
\def\Bigg#1{#1}
\def\bigl#1{#1}
\def\bigr#1{#1}
\def\Bigl#1{#1}
\def\Bigr#1{#1}
\def\langle{<}
\def\rangle{>}
\def\lvert{|}
\def\rvert{|}
\def\lVert{||}
\def\rVert{||}
\def\vert{|}
\def\Vert{||}
\def\alpha{\latexdmathwordboundary alpha\latexdmathwordboundary}
\def\beta{\latexdmathwordboundary beta\latexdmathwordboundary}
\def\gamma{\latexdmathwordboundary gamma\latexdmathwordboundary}
\def\delta{\latexdmathwordboundary delta\latexdmathwordboundary}
\def\epsilon{\latexdmathwordboundary epsilon\latexdmathwordboundary}
\def\varepsilon{\latexdmathwordboundary varepsilon\latexdmathwordboundary}
\def\zeta{\latexdmathwordboundary zeta\latexdmathwordboundary}
\def\eta{\latexdmathwordboundary eta\latexdmathwordboundary}
\def\theta{\latexdmathwordboundary theta\latexdmathwordboundary}
\def\vartheta{\latexdmathwordboundary vartheta\latexdmathwordboundary}
\def\iota{\latexdmathwordboundary iota\latexdmathwordboundary}
\def\kappa{\latexdmathwordboundary kappa\latexdmathwordboundary}
\def\lambda{\latexdmathwordboundary lambda\latexdmathwordboundary}
\def\mu{\latexdmathwordboundary mu\latexdmathwordboundary}
\def\nu{\latexdmathwordboundary nu\latexdmathwordboundary}
\def\xi{\latexdmathwordboundary xi\latexdmathwordboundary}
\def\pi{\latexdmathwordboundary pi\latexdmathwordboundary}
\def\rho{\latexdmathwordboundary rho\latexdmathwordboundary}
\def\sigma{\latexdmathwordboundary sigma\latexdmathwordboundary}
\def\tau{\latexdmathwordboundary tau\latexdmathwordboundary}
\def\upsilon{\latexdmathwordboundary upsilon\latexdmathwordboundary}
\def\phi{\latexdmathwordboundary phi\latexdmathwordboundary}
\def\varphi{\latexdmathwordboundary varphi\latexdmathwordboundary}
\def\chi{\latexdmathwordboundary chi\latexdmathwordboundary}
\def\psi{\latexdmathwordboundary psi\latexdmathwordboundary}
\def\omega{\latexdmathwordboundary omega\latexdmathwordboundary}
\def\Gamma{\latexdmathwordboundary Gamma\latexdmathwordboundary}
\def\Delta{\latexdmathwordboundary Delta\latexdmathwordboundary}
\def\Theta{\latexdmathwordboundary Theta\latexdmathwordboundary}
\def\Lambda{\latexdmathwordboundary Lambda\latexdmathwordboundary}
\def\Xi{\latexdmathwordboundary Xi\latexdmathwordboundary}
\def\Pi{\latexdmathwordboundary Pi\latexdmathwordboundary}
\def\Sigma{\latexdmathwordboundary Sigma\latexdmathwordboundary}
\def\Phi{\latexdmathwordboundary Phi\latexdmathwordboundary}
\def\Psi{\latexdmathwordboundary Psi\latexdmathwordboundary}
\def\Omega{\latexdmathwordboundary Omega\latexdmathwordboundary}
\def\ell{\latexdmathwordboundary ell\latexdmathwordboundary}
\def\hbar{\latexdmathwordboundary hbar\latexdmathwordboundary}
\def\sum{ sum }
\def\prod{ prod }
\def\int{ int }
\def\partial{ partial }
\def\infty{ infinity }
\def\log{ log }
\def\exp{ exp }
\def\cos{ cos }
\def\sin{ sin }
\def\dim{ dim }
\def\Pr{ Pr }
\def\le{<=}
\def\leq{<=}
\def\ge{>=}
\def\geq{>=}
\def\neq{!=}
\def\npreceq{not <=}
\def\preceq{<=}
\def\prec{<}
\def\approx{ approx }
\def\propto{ propto }
\def\subseteq{ subset }
\def\subset{ subset }
\def\notin{ not in }
\def\in{ in }
\def\cap{ cap }
\def\otimes{ x }
\def\oplus{ + }
\def\bigotimes{ x }
\def\wedge{ and }
\def\vee{ or }
\def\cup{ cup }
\def\setminus{ minus }
\def\neg{ not }
\def\lnot{ not }
\def\not#1{ not #1}
\def\cdot{ * }
\def\cdots{...}
\def\ldots{...}
\def\dots{...}
\def\times{ x }
\def\pm{ +- }
\def\circ{ o }
\def\bigcirc{ o }
\def\bigcircop{ o }
\def\ast{*}
\def\star{*}
\def\dag{ dag }
\def\dagger{ dagger }
\def\sim{ sim }
\def\triangleq{=}
\def\nabla{\latexdmathwordboundary nabla\latexdmathwordboundary}
\def\prime{\latexdmathwordboundary prime\latexdmathwordboundary}
\def\to{ to }
\def\rightarrow{ to }
\def\Rightarrow{ to }
\def\Longrightarrow{ to }
\def\leftrightarrow{ to }
\def\nleftrightarrow{ not to }
\def\forall{ for all }
\def\equiv{=}
\def\gets{ gets }
\def\backslash{\latexdmathwordboundary backslash\latexdmathwordboundary}
\def\arg{ arg }
\def\min{ min }
\def\max{ max }
\def\ln{ ln }
\def\mod{ mod }
\def\bmod{ mod }
\def\mid{|}
\def\colon{:}
\def\perp{\latexdmathwordboundary perp\latexdmathwordboundary}
\def\triangleright{>}
\def\lceil{\latexdmathwordboundary ceil\latexdmathwordboundary}
\def\rceil{\latexdmathwordboundary ceil\latexdmathwordboundary}
\def\lfloor{\latexdmathwordboundary floor\latexdmathwordboundary}
\def\rfloor{\latexdmathwordboundary floor\latexdmathwordboundary}
\def\displaystyle{}
\def\quad{ }
\def\qquad{ }
\def\!{}
\def\ { }
\def\,{ }
\def\;{ }
\def\:{ }
\def\|{|}
\let\{\latexdleftbrace
\let\}\latexdrightbrace
\def\[{$}
\def\]{$}
\def\({}
\def\){}
\let\&\latexdampersand
\def\_{_}
\def\bar#1{#1}
\def\hat#1{#1}
\def\dot#1{#1}
\def\vec#1{#1}
\def\tilde#1{#1}
\def\widetilde#1{#1}
\def\widehat#1{#1}
\def\overline#1{#1}
\def\underline#1{#1}
\def\underset#1#2{#2}
\def\stackrel#1#2{#2}
\def\underbrace#1{#1}
\def\mathbbm#1{#1}
\def\binom#1#2{#1 #2}
\def\usetikzlibrary#1{}
\def\xspace{ }
\makeatletter
\def\%{\@percentchar}
\def\#{\@hashchar}
\newcommand{\includegraphics}[2][]{[image]}
\newcommand{\caption}[2][]{#2}
\def\item{}
\let\bibitem\latexdbibitem
\def\bibliographystyle#1{}
\let\bibliography\latexdbibliography
\let\printbibliography\latexdprintbibliography
\def\DeclareMathOperator#1#2{\def#1{#2}}
\def\DeclareMathAlphabet#1#2#3#4#5{}
\def\mathrm#1{#1}
\def\mathbf#1{#1}
\def\mathsf#1{#1}
\def\mathit#1{#1}
\def\mathcal#1{#1}
\def\mathbb#1{#1}
\def\boldsymbol#1{#1}
\def\bm#1{#1}
\def\operatorname#1{#1}
\def\text#1{#1}
\def\frac#1#2{#1/#2}
\newcommand{\sqrt}[2][]{\latexdmathwordboundary#2\latexdmathwordboundary}
\long\def\multirow#1#2#3{#3}
\long\def\multicolumn#1#2#3{#3}
\def\shortstack#1{#1}
\def\scalebox#1#2{#2}
\def\State{}
\def\Comment#1{ #1 }
\def\For#1{#1}
\def\EndFor{}
\def\If#1{#1}
\def\ElsIf#1{#1}
\def\Else{}
\def\EndIf{}
\def\While#1{#1}
\def\EndWhile{}
\def\Return#1{#1}
\def\Require#1{#1}
\def\Ensure#1{#1}
\def\algorithmicrequire{Input:}
\def\algorithmicensure{Output:}
\def\algrenewcommand#1#2{}
\def\\{ }
\def\@M{10000}
\def\@plus{ plus }
\def\@minus{ minus }
\def\@ne{1}
\def\z@{0}
\def\p@{1pt}
\def\m@ne{-1}
\def\@pnumwidth{1.55em}
\def\@tocrmarg{2.55em}
\def\@endpart{}
\def\@mkboth#1#2{}
\def\fnum@figure{Figure}
\def\fnum@table{Table}
\def\@setsize#1#2#3#4{}
\def\@setfontsize#1#2#3{}
\def\@startsection#1#2#3#4#5#6#7{#7}
\def\@dottedtocline#1#2#3#4#5{#4 #5}
\makeatother
\newcommand{\LaTeX}{LaTeX}
"##;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRunResult {
    pub toplevel: Utf8PathBuf,
    pub output: String,
    pub render_events: Vec<RenderEventEnvelope>,
    pub registers: BTreeMap<u32, i32>,
    pub transcript: Vec<String>,
    pub diagnostics: Vec<VmDiagnostic>,
    pub loaded_modules: Vec<Utf8PathBuf>,
    pub module_traces: Vec<VmModuleTrace>,
    pub module_boundaries: Vec<VmModuleBoundary>,
    pub module_checkpoints: Vec<VmModuleCheckpoint>,
    pub source_lengths: BTreeMap<Utf8PathBuf, usize>,
    pub body_source_start_utf8: u32,
    pub layout_profile: ProjectLayoutProfile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectLayoutProfile {
    Default,
    ArticleSingleColumn,
    ArticleTwoColumn,
    Llncs,
    LlncsGraphicHeavy,
    IeeeTran,
    Revtex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSourceSpan {
    pub file: Utf8PathBuf,
    pub start_utf8: u32,
    pub end_utf8: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSyncSpan {
    pub file: Utf8PathBuf,
    pub start_utf8: u32,
    pub end_utf8: u32,
    pub output_start_utf8: u32,
    pub output_end_utf8: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectReplayCheckpoint {
    /// Exact UTF-8 output cursor consumed before this checkpoint.
    pub output_offset_utf8: u32,
    pub snapshot: VmSnapshot,
    pub resume_path: Utf8PathBuf,
    pub source_offset_utf8: u32,
    pub continuation_stack: Vec<VmReplayFrame>,
    pub render_event_prefix: SharedRenderEventPrefix,
}

pub fn render_event_prefix_for_snapshot(
    events: &[RenderEventEnvelope],
    snapshot: &VmSnapshot,
) -> SharedRenderEventPrefix {
    let Some(batch_start_event_sequence) = snapshot
        .semantic_sink
        .as_ref()
        .map(|sink| sink.batch_start_event_sequence)
    else {
        return SharedRenderEventPrefix::default();
    };
    events
        .iter()
        .take_while(|event| event.meta.sequence < batch_start_event_sequence)
        .cloned()
        .collect::<Vec<_>>()
        .into()
}

fn append_render_event_batch(
    events: &mut Vec<RenderEventEnvelope>,
    batch: Vec<RenderEventEnvelope>,
    source_path: &Utf8PathBuf,
    source_offset_utf8: u32,
    already_absolute_through_event_id: u64,
) {
    let existing_max_event_id = max_render_event_id(events);
    for mut event in batch {
        if event.meta.sequence <= existing_max_event_id {
            continue;
        }
        if event.meta.sequence > already_absolute_through_event_id && source_offset_utf8 > 0 {
            shift_render_event_source(&mut event, source_path, source_offset_utf8);
        }
        events.push(event);
    }
}

fn max_render_event_id(events: &[RenderEventEnvelope]) -> u64 {
    events
        .iter()
        .map(|event| event.meta.sequence)
        .max()
        .unwrap_or_default()
}

fn append_module_checkpoint_batch(
    module_boundaries: &mut Vec<VmModuleBoundary>,
    module_checkpoints: &mut Vec<VmModuleCheckpoint>,
    checkpoints: Vec<VmModuleCheckpoint>,
    uncheckpointed_module_boundaries: Vec<VmModuleBoundary>,
    source_path: &Utf8PathBuf,
    source_offset_utf8: u32,
    output_offset_utf8: u32,
) {
    let normalize = |resume_path: Option<&Utf8PathBuf>,
                     source_start: &mut u32,
                     stack: &mut [VmReplayFrame],
                     output_start: &mut u32| {
        if resume_path == Some(source_path) {
            *source_start = source_start.saturating_add(source_offset_utf8);
        }
        for frame in stack {
            if &frame.path == source_path {
                frame.source_offset_utf8 =
                    frame.source_offset_utf8.saturating_add(source_offset_utf8);
            }
        }
        *output_start = output_start.saturating_add(output_offset_utf8);
    };
    for mut checkpoint in checkpoints {
        normalize(
            checkpoint.resume_path.as_ref(),
            &mut checkpoint.source_offset_utf8,
            &mut checkpoint.continuation_stack,
            &mut checkpoint.output_start_utf8,
        );
        let boundary = VmModuleBoundary::from(&checkpoint);
        if checkpoint.kind == VmModuleCheckpointKind::Enter {
            checkpoint.snapshot.module_boundaries = module_boundaries.clone();
            module_boundaries.push(boundary);
        } else {
            module_boundaries.push(boundary);
            checkpoint.snapshot.module_boundaries = module_boundaries.clone();
        }
        module_checkpoints.push(checkpoint);
    }
    // The VM stops taking snapshots for the remainder of a batch once the
    // budget is exhausted. Keep those boundaries out of earlier snapshots.
    for mut boundary in uncheckpointed_module_boundaries {
        normalize(
            boundary.resume_path.as_ref(),
            &mut boundary.source_offset_utf8,
            &mut boundary.continuation_stack,
            &mut boundary.output_start_utf8,
        );
        module_boundaries.push(boundary);
    }
}

fn active_module_trace_origin(snapshot: &VmSnapshot, path: &Utf8PathBuf) -> Option<(u32, u32)> {
    if let Some(frame) = snapshot
        .input_continuation
        .as_ref()
        .and_then(|continuation| {
            continuation.source_stack.iter().rev().find(|frame| {
                &frame.path == path
                    && (frame.module_kind.is_some() || frame.return_to_parent.is_some())
            })
        })
    {
        return Some((0, frame.output_start_utf8));
    }
    let mut active = Vec::<&VmModuleBoundary>::new();
    for boundary in &snapshot.module_boundaries {
        match boundary.kind {
            VmModuleCheckpointKind::Enter => active.push(boundary),
            VmModuleCheckpointKind::Exit => {
                if let Some(index) = active
                    .iter()
                    .rposition(|candidate| candidate.module_path == boundary.module_path)
                {
                    active.remove(index);
                }
            }
        }
    }
    active
        .into_iter()
        .rev()
        .find(|boundary| &boundary.module_path == path)
        .map(|boundary| (0, boundary.output_start_utf8))
}

fn snapshot_absolute_render_event_max(snapshot: &VmSnapshot) -> u64 {
    snapshot
        .semantic_sink
        .as_ref()
        .map_or(0, |sink| sink.batch_start_event_sequence.saturating_sub(1))
}

fn shift_render_event_source(
    event: &mut RenderEventEnvelope,
    source_path: &Utf8PathBuf,
    source_offset_utf8: u32,
) {
    shift_source_provenance(&mut event.meta.source, source_path, source_offset_utf8);
    if let RenderEvent::Table(table) = &mut event.event {
        for row in &mut table.rows {
            if let Some(source) = &mut row.source {
                shift_source_provenance(source, source_path, source_offset_utf8);
            }
            for cell in &mut row.cells {
                if let Some(source) = &mut cell.source {
                    shift_source_provenance(source, source_path, source_offset_utf8);
                }
            }
        }
    }
}

fn shift_source_provenance(
    source: &mut SourceProvenance,
    source_path: &Utf8PathBuf,
    source_offset_utf8: u32,
) {
    shift_provenance_span(&mut source.primary, source_path, source_offset_utf8);
    for related in &mut source.related {
        if matches!(
            related.role,
            SourceSpanRole::Definition | SourceSpanRole::MetadataDefinition
        ) {
            continue;
        }
        shift_provenance_span(&mut related.span, source_path, source_offset_utf8);
    }
    for frame in &mut source.expansion_stack {
        shift_provenance_span(&mut frame.call_span, source_path, source_offset_utf8);
    }
}

fn shift_provenance_span(
    span: &mut ProvenanceSpan,
    source_path: &Utf8PathBuf,
    source_offset_utf8: u32,
) {
    let ProvenanceSpan::File(span) = span else {
        return;
    };
    if &span.path != source_path {
        return;
    }
    span.start_utf8 = span.start_utf8.saturating_add(source_offset_utf8);
    span.end_utf8 = span.end_utf8.saturating_add(source_offset_utf8);
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectPageMeta {
    pub page_id: String,
    pub index: usize,
    pub width_pt: f32,
    pub height_pt: f32,
    pub content_hash: String,
    pub text_span: tex_layout::TextSpan,
    pub line_count: usize,
    pub source_spans: Vec<ProjectSourceSpan>,
    pub sync_spans: Vec<ProjectSyncSpan>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectPdfBuild {
    pub run: ProjectRunResult,
    pub layout: DocumentLayout,
    pub page_metadata: Vec<ProjectPageMeta>,
    /// Empty only inside an explicit MetadataOnly bootstrap build scope.
    pub pdf_bytes: Vec<u8>,
}

pub fn compile_mini_kernel_snapshot() -> VmSnapshot {
    let mut interner = ControlSequenceInterner::new();
    compile_format_snapshot(&mut interner, MINI_KERNEL_SOURCE)
}

pub fn run_project(world: &ProjectWorld) -> Result<ProjectRunResult> {
    let snapshot = compile_mini_kernel_snapshot();
    Ok(run_project_from_base_snapshot(world, &snapshot)?.0)
}

pub fn build_project_pdf(world: &ProjectWorld) -> Result<ProjectPdfBuild> {
    let snapshot = compile_mini_kernel_snapshot();
    Ok(run_project_pdf_from_base_snapshot(world, &snapshot)?.0)
}

pub fn build_project_pdf_with_snapshot(
    world: &ProjectWorld,
    snapshot: &VmSnapshot,
) -> Result<ProjectPdfBuild> {
    let run = run_project_with_snapshot(world, snapshot)?;
    Ok(build_project_pdf_from_run(run))
}

pub fn run_project_pdf_from_base_snapshot(
    world: &ProjectWorld,
    snapshot: &VmSnapshot,
) -> Result<(ProjectPdfBuild, ProjectReplayCheckpoint)> {
    run_project_pdf_from_base_snapshot_with_mounts(world, snapshot, &BTreeMap::new())
}

pub fn run_project_pdf_from_base_snapshot_with_mounts(
    world: &ProjectWorld,
    snapshot: &VmSnapshot,
    mounted_files: &BTreeMap<Utf8PathBuf, String>,
) -> Result<(ProjectPdfBuild, ProjectReplayCheckpoint)> {
    let (run, preamble_checkpoint) =
        run_project_from_base_snapshot_with_mounts(world, snapshot, mounted_files)?;
    Ok((build_project_pdf_from_run(run), preamble_checkpoint))
}

pub fn build_project_pdf_from_checkpoint(
    world: &ProjectWorld,
    checkpoint: &ProjectReplayCheckpoint,
    output_prefix: &str,
) -> Result<ProjectPdfBuild> {
    let run = run_project_from_checkpoint(world, checkpoint, output_prefix)?;
    Ok(build_project_pdf_from_run(run))
}

pub fn build_project_pdf_from_checkpoint_with_mounts(
    world: &ProjectWorld,
    checkpoint: &ProjectReplayCheckpoint,
    output_prefix: &str,
    mounted_files: &BTreeMap<Utf8PathBuf, String>,
) -> Result<ProjectPdfBuild> {
    let run =
        run_project_from_checkpoint_with_mounts(world, checkpoint, output_prefix, mounted_files)?;
    Ok(build_project_pdf_from_run(run))
}

pub fn capture_page_checkpoints(
    world: &ProjectWorld,
    checkpoint: &ProjectReplayCheckpoint,
    output_prefix_utf8: u32,
    page_metadata: &[ProjectPageMeta],
    authoritative_render_events: &[RenderEventEnvelope],
) -> Result<Vec<ProjectReplayCheckpoint>> {
    capture_page_checkpoints_with_mounts(
        world,
        checkpoint,
        output_prefix_utf8,
        page_metadata,
        authoritative_render_events,
        None,
    )
}

/// Replay positions are byte offsets in the inputs actually executed. Aux
/// substitutions may change both the length and the character boundaries.
pub fn capture_page_checkpoints_with_mounts(
    world: &ProjectWorld,
    checkpoint: &ProjectReplayCheckpoint,
    output_prefix_utf8: u32,
    page_metadata: &[ProjectPageMeta],
    authoritative_render_events: &[RenderEventEnvelope],
    mounted_files: Option<&BTreeMap<Utf8PathBuf, String>>,
) -> Result<Vec<ProjectReplayCheckpoint>> {
    let read_source = |path: &camino::Utf8Path| -> Result<String> {
        if let Some(source) = mounted_files.and_then(|files| files.get(path)) {
            return Ok(source.clone());
        }
        read_tex_source_lossy(&world.root.join(path))
            .with_context(|| format!("failed to read replay source {}", world.root.join(path)))
    };
    let mut replay_frames = Vec::with_capacity(checkpoint.continuation_stack.len() + 1);
    let resume_source = read_source(&checkpoint.resume_path)?;
    let resume_offset = checked_replay_offset(
        &checkpoint.resume_path,
        &resume_source,
        checkpoint.source_offset_utf8,
    )?;
    replay_frames.push((checkpoint.resume_path.clone(), resume_source, resume_offset));
    for frame in &checkpoint.continuation_stack {
        let source = read_source(&frame.path)?;
        let offset = checked_replay_offset(&frame.path, &source, frame.source_offset_utf8)?;
        replay_frames.push((frame.path.clone(), source, offset));
    }
    let mut checkpoints = Vec::with_capacity(page_metadata.len());
    let mut interner = ControlSequenceInterner::new();
    let mut vm = Vm::try_restore(&mut interner, &checkpoint.snapshot)?;
    vm.set_file_root(world.root.clone());
    vm.set_entry_source_path(
        world
            .manifest
            .toplevels
            .first()
            .cloned()
            .unwrap_or_else(|| checkpoint.resume_path.clone()),
    );
    vm.set_execution_source_path(checkpoint.resume_path.clone());
    if let Some(files) = mounted_files {
        for (path, source) in files {
            vm.mount_file(path.clone(), source.clone());
        }
    }
    vm.enable_render_event_capture();
    vm.enable_structured_table_events();
    // One immutable authoritative segment backs every checkpoint's cursor.
    // Mutable replay/reconciliation work is isolated by copy-on-write.
    let authoritative_event_log =
        SharedRenderEventPrefix::from(authoritative_render_events.to_vec());
    let mut render_event_prefix = checkpoint.render_event_prefix.clone();
    let mut module_traces = checkpoint.snapshot.module_traces.clone();
    let mut module_boundaries = checkpoint.snapshot.module_boundaries.clone();
    let mut normalized_module_checkpoints = Vec::new();
    let mut output_offset_utf8 = output_prefix_utf8;
    let restored_event_max = snapshot_absolute_render_event_max(&checkpoint.snapshot);
    let mut frame_index = 0usize;
    let mut last_resume_path = checkpoint.resume_path.clone();
    let mut last_source_offset_utf8 = checkpoint.source_offset_utf8;
    let mut consumed_source_offsets = BTreeMap::<Utf8PathBuf, u32>::new();
    for (page_index, page) in page_metadata.iter().enumerate() {
        while frame_index < replay_frames.len() {
            let (path, source, current_offset) = &mut replay_frames[frame_index];
            let page_target = page
                .source_spans
                .iter()
                .filter(|span| span.file == *path)
                .map(|span| span.end_utf8)
                .max()
                .map(|target| align_replay_fragment_boundary(source, target as usize));
            let future_target = page_metadata[page_index..]
                .iter()
                .flat_map(|candidate| candidate.source_spans.iter())
                .filter(|span| span.file == *path)
                .map(|span| span.end_utf8)
                .max()
                .map(|target| align_replay_fragment_boundary(source, target as usize));
            if let Some(target_offset) = page_target.filter(|target| *target > *current_offset) {
                vm.set_execution_source_path(path.clone());
                let source_offset_utf8 = *current_offset as u32;
                let module_trace_prefix_len = module_traces.len();
                let outcome = vm.run_plain_fragment(
                    &source[*current_offset..target_offset],
                    target_offset < source.len(),
                );
                let output_len_utf8 = outcome.output.len() as u32;
                let already_absolute_through_event_id =
                    max_render_event_id(&render_event_prefix).max(restored_event_max);
                append_render_event_batch(
                    &mut render_event_prefix.to_mut(),
                    outcome.render_events,
                    path,
                    source_offset_utf8,
                    already_absolute_through_event_id,
                );
                vm.set_shared_render_event_prefix(render_event_prefix.clone());
                module_traces.extend(
                    outcome
                        .module_traces
                        .into_iter()
                        .skip(module_trace_prefix_len)
                        .map(|trace| VmModuleTrace {
                            path: trace.path,
                            source_start_utf8: trace.source_start_utf8,
                            source_end_utf8: trace.source_end_utf8,
                            output_start_utf8: trace.output_start_utf8 + output_offset_utf8,
                            output_end_utf8: trace.output_end_utf8 + output_offset_utf8,
                        }),
                );
                vm.set_module_trace_prefix(module_traces.clone());
                append_module_checkpoint_batch(
                    &mut module_boundaries,
                    &mut normalized_module_checkpoints,
                    outcome.module_checkpoints,
                    outcome.uncheckpointed_module_boundaries,
                    path,
                    source_offset_utf8,
                    output_offset_utf8,
                );
                output_offset_utf8 = output_offset_utf8.saturating_add(output_len_utf8);
                *current_offset = target_offset;
                last_resume_path = path.clone();
                last_source_offset_utf8 = *current_offset as u32;
            }
            let should_advance = match future_target {
                Some(target) => *current_offset >= target,
                None => true,
            };
            if !should_advance {
                break;
            }
            if *current_offset < source.len() {
                vm.set_execution_source_path(path.clone());
                let source_offset_utf8 = *current_offset as u32;
                let module_trace_prefix_len = module_traces.len();
                let outcome = vm.run_plain(&source[*current_offset..]);
                let output_len_utf8 = outcome.output.len() as u32;
                let already_absolute_through_event_id =
                    max_render_event_id(&render_event_prefix).max(restored_event_max);
                append_render_event_batch(
                    &mut render_event_prefix.to_mut(),
                    outcome.render_events,
                    path,
                    source_offset_utf8,
                    already_absolute_through_event_id,
                );
                vm.set_shared_render_event_prefix(render_event_prefix.clone());
                module_traces.extend(
                    outcome
                        .module_traces
                        .into_iter()
                        .skip(module_trace_prefix_len)
                        .map(|trace| VmModuleTrace {
                            path: trace.path,
                            source_start_utf8: trace.source_start_utf8,
                            source_end_utf8: trace.source_end_utf8,
                            output_start_utf8: trace.output_start_utf8 + output_offset_utf8,
                            output_end_utf8: trace.output_end_utf8 + output_offset_utf8,
                        }),
                );
                vm.set_module_trace_prefix(module_traces.clone());
                append_module_checkpoint_batch(
                    &mut module_boundaries,
                    &mut normalized_module_checkpoints,
                    outcome.module_checkpoints,
                    outcome.uncheckpointed_module_boundaries,
                    path,
                    source_offset_utf8,
                    output_offset_utf8,
                );
                output_offset_utf8 = output_offset_utf8.saturating_add(output_len_utf8);
                *current_offset = source.len();
                last_resume_path = path.clone();
                last_source_offset_utf8 = *current_offset as u32;
            }
            frame_index += 1;
        }
        for (path, _, current_offset) in &replay_frames {
            consumed_source_offsets
                .entry(path.clone())
                .and_modify(|offset| *offset = (*offset).max(*current_offset as u32))
                .or_insert(*current_offset as u32);
        }
        for span in &page.source_spans {
            consumed_source_offsets
                .entry(span.file.clone())
                .and_modify(|offset| *offset = (*offset).max(span.end_utf8))
                .or_insert(span.end_utf8);
        }
        let authoritative_prefix_len = authoritative_render_events
            .iter()
            .rposition(|event| {
                let ProvenanceSpan::File(span) = &event.meta.source.primary else {
                    return false;
                };
                consumed_source_offsets
                    .get(&span.path)
                    .is_some_and(|offset| *offset >= span.end_utf8)
            })
            .map_or(0, |index| index + 1);
        render_event_prefix = authoritative_event_log
            .prefix(authoritative_prefix_len)
            .expect("authoritative prefix is within the event log");
        vm.set_shared_render_event_prefix(render_event_prefix.clone());
        let (resume_path, source_offset_utf8, continuation_stack) =
            if let Some((path, _, current_offset)) = replay_frames.get(frame_index) {
                (
                    path.clone(),
                    *current_offset as u32,
                    replay_frames[frame_index + 1..]
                        .iter()
                        .map(|(path, _, current_offset)| VmReplayFrame {
                            path: path.clone(),
                            source_offset_utf8: *current_offset as u32,
                        })
                        .collect(),
                )
            } else {
                (
                    last_resume_path.clone(),
                    last_source_offset_utf8,
                    Vec::new(),
                )
            };
        let mut snapshot = vm.snapshot();
        snapshot.module_boundaries = module_boundaries.clone();
        snapshot.module_traces = module_traces.clone();
        checkpoints.push(ProjectReplayCheckpoint {
            output_offset_utf8,
            snapshot,
            resume_path,
            source_offset_utf8,
            continuation_stack,
            render_event_prefix: render_event_prefix.clone(),
        });
    }
    Ok(checkpoints)
}

pub fn run_project_from_base_snapshot(
    world: &ProjectWorld,
    snapshot: &VmSnapshot,
) -> Result<(ProjectRunResult, ProjectReplayCheckpoint)> {
    run_project_from_base_snapshot_with_mounts(world, snapshot, &BTreeMap::new())
}

pub fn run_project_from_base_snapshot_with_mounts(
    world: &ProjectWorld,
    snapshot: &VmSnapshot,
    mounted_files: &BTreeMap<Utf8PathBuf, String>,
) -> Result<(ProjectRunResult, ProjectReplayCheckpoint)> {
    run_project_with_session(world, snapshot, mounted_files, None)
}

fn run_project_with_session(
    world: &ProjectWorld,
    snapshot: &VmSnapshot,
    mounted_files: &BTreeMap<Utf8PathBuf, String>,
    mut session: Option<(&mut session::SessionState, [u8; 32])>,
) -> Result<(ProjectRunResult, ProjectReplayCheckpoint)> {
    let (toplevel, source) = read_toplevel_source(world, mounted_files)?;
    let body_start = document_body_start(&source);
    let cached = session.as_mut().and_then(|(session, resolver)| {
        session
            .prefix
            .take()
            .filter(|prefix| prefix.matches(world, *resolver, &source[..body_start], mounted_files))
    });
    let seed = cached
        .as_ref()
        .map_or(snapshot, |prefix| &prefix.checkpoint.snapshot);
    let mut interner = ControlSequenceInterner::new();
    let mut vm = Vm::try_restore(&mut interner, seed)?;
    vm.set_file_root(world.root.clone());
    vm.set_entry_source_path(toplevel.clone());
    vm.enable_render_event_capture();
    vm.enable_structured_table_events();
    for (path, mounted_source) in mounted_files {
        if path != &toplevel {
            vm.mount_file(path.clone(), mounted_source.clone());
        }
    }
    vm.set_entry_source_path(toplevel.clone());
    let mut output = String::new();
    let mut transcript = Vec::new();
    let mut diagnostics = Vec::new();
    let mut module_traces = seed.module_traces.clone();
    let mut module_boundaries = seed.module_boundaries.clone();
    let mut module_checkpoints = Vec::new();
    let mut render_events = Vec::new();
    let preamble_checkpoint = if let Some(prefix) = cached {
        output = prefix.output.clone();
        transcript = prefix.transcript.clone();
        diagnostics = prefix.diagnostics.clone();
        module_checkpoints = prefix.module_checkpoints.clone();
        // try_restore already restored the shared semantic sink. Setting its
        // replay prefix again would advance the epoch on every warm edit.
        render_events = prefix.checkpoint.render_event_prefix.to_vec();
        let checkpoint = prefix.checkpoint.clone();
        if let Some((state, _)) = session.as_mut() {
            state
                .stream_inputs
                .extend(prefix.stream_inputs.iter().cloned());
            state.work.prefix_bytes += body_start as u64;
            state.work.dispatched_tokens += prefix.dispatched_tokens;
            state.work.restores += 1;
            state.prefix = Some(prefix);
        }
        checkpoint
    } else {
        let mut dispatched_tokens = 0;
        if body_start > 0 {
            let module_trace_prefix_len = module_traces.len();
            let meter = session
                .as_ref()
                .map(|_| tex_vm::work_metrics::VmWorkMeter::start());
            let preamble = vm.run_plain(&source[..body_start]);
            if let Some(meter) = meter {
                dispatched_tokens = meter.snapshot().dispatched_tokens;
            }
            output.push_str(&preamble.output);
            append_render_event_batch(&mut render_events, preamble.render_events, &toplevel, 0, 0);
            transcript.extend(preamble.transcript);
            diagnostics.extend(preamble.diagnostics);
            module_traces.extend(
                preamble
                    .module_traces
                    .into_iter()
                    .skip(module_trace_prefix_len),
            );
            append_module_checkpoint_batch(
                &mut module_boundaries,
                &mut module_checkpoints,
                preamble.module_checkpoints,
                preamble.uncheckpointed_module_boundaries,
                &toplevel,
                0,
                0,
            );
            vm.set_module_trace_prefix(module_traces.clone());
            vm.set_render_event_prefix(render_events.clone());
        }
        let mut preamble_snapshot = vm.snapshot();
        preamble_snapshot.module_boundaries = module_boundaries.clone();
        preamble_snapshot.module_traces = module_traces.clone();
        let preamble_checkpoint = ProjectReplayCheckpoint {
            output_offset_utf8: output.len() as u32,
            snapshot: preamble_snapshot,
            resume_path: toplevel.clone(),
            source_offset_utf8: body_start as u32,
            continuation_stack: Vec::new(),
            render_event_prefix: render_events.clone().into(),
        };
        if let Some((state, resolver)) = session.as_mut()
            && body_start > 0
            && preamble_checkpoint.snapshot.continuation_safety.is_safe()
            && preamble_checkpoint.snapshot.input_continuation.is_none()
            && !vm.has_untracked_project_read()
            && Vm::try_restore(
                &mut ControlSequenceInterner::new(),
                &preamble_checkpoint.snapshot,
            )
            .is_ok()
        {
            state.prefix = Some(Box::new(session::Prefix {
                stream_inputs: vm.stream_inputs().clone(),
                manifest: world.manifest.clone(),
                resolver: *resolver,
                source: source[..body_start].to_owned(),
                mounts: mounted_files
                    .iter()
                    .filter(|(path, _)| **path != toplevel)
                    .map(|(path, text)| (path.clone(), text.clone()))
                    .collect(),
                checkpoint: preamble_checkpoint.clone(),
                transcript: transcript.clone(),
                diagnostics: diagnostics.clone(),
                output: output.clone(),
                module_checkpoints: module_checkpoints.clone(),
                dispatched_tokens,
            }));
        }
        preamble_checkpoint
    };
    let module_trace_prefix_len = module_traces.len();
    let outcome = vm.run_plain(&source[body_start..]);
    if let Some((state, _)) = session {
        state
            .stream_inputs
            .extend(vm.stream_inputs().iter().cloned());
    }
    let output_prefix_len = output.len() as u32;
    output.push_str(&outcome.output);
    let already_absolute_through_event_id = max_render_event_id(&render_events);
    append_render_event_batch(
        &mut render_events,
        outcome.render_events,
        &toplevel,
        body_start as u32,
        already_absolute_through_event_id,
    );
    transcript.extend(outcome.transcript);
    diagnostics.extend(outcome.diagnostics);
    module_traces.extend(
        outcome
            .module_traces
            .into_iter()
            .skip(module_trace_prefix_len)
            .map(|trace| VmModuleTrace {
                path: trace.path,
                source_start_utf8: trace.source_start_utf8,
                source_end_utf8: trace.source_end_utf8,
                output_start_utf8: trace.output_start_utf8 + output_prefix_len,
                output_end_utf8: trace.output_end_utf8 + output_prefix_len,
            }),
    );
    append_module_checkpoint_batch(
        &mut module_boundaries,
        &mut module_checkpoints,
        outcome.module_checkpoints,
        outcome.uncheckpointed_module_boundaries,
        &toplevel,
        body_start as u32,
        output_prefix_len,
    );
    let source_lengths = collect_source_lengths(
        world,
        mounted_files,
        &toplevel,
        &source,
        &outcome.loaded_modules,
    );
    Ok((
        ProjectRunResult {
            toplevel,
            output,
            render_events,
            registers: outcome.registers,
            transcript,
            diagnostics,
            loaded_modules: outcome.loaded_modules,
            module_traces,
            module_boundaries,
            module_checkpoints,
            source_lengths,
            body_source_start_utf8: body_start as u32,
            layout_profile: layout_profile_from_project_source(world, mounted_files, &source),
        },
        preamble_checkpoint,
    ))
}

pub fn run_project_from_checkpoint(
    world: &ProjectWorld,
    checkpoint: &ProjectReplayCheckpoint,
    output_prefix: &str,
) -> Result<ProjectRunResult> {
    run_project_from_checkpoint_with_mounts(world, checkpoint, output_prefix, &BTreeMap::new())
}

pub fn run_project_from_checkpoint_with_mounts(
    world: &ProjectWorld,
    checkpoint: &ProjectReplayCheckpoint,
    output_prefix: &str,
    mounted_files: &BTreeMap<Utf8PathBuf, String>,
) -> Result<ProjectRunResult> {
    let (toplevel, source) = read_toplevel_source(world, mounted_files)?;
    let body_start = document_body_start(&source);
    let mut interner = ControlSequenceInterner::new();
    let mut vm = Vm::try_restore(&mut interner, &checkpoint.snapshot)?;
    vm.set_file_root(world.root.clone());
    vm.set_entry_source_path(toplevel.clone());
    vm.enable_render_event_capture();
    vm.enable_structured_table_events();
    for (path, mounted_source) in mounted_files {
        if path != &toplevel {
            vm.mount_file(path.clone(), mounted_source.clone());
        }
    }
    let mut output = output_prefix.to_string();
    let mut registers = BTreeMap::new();
    let mut transcript = Vec::new();
    let mut diagnostics = Vec::new();
    let mut loaded_modules = Vec::new();
    let mut module_traces = Vec::new();
    let mut module_boundaries = checkpoint.snapshot.module_boundaries.clone();
    let mut module_checkpoints = Vec::new();
    let mut restored_module_trace_count = checkpoint.snapshot.module_traces.len();
    let mut render_events = checkpoint.render_event_prefix.to_vec();
    let restored_event_max = snapshot_absolute_render_event_max(&checkpoint.snapshot);
    let mut replay_frames = Vec::with_capacity(checkpoint.continuation_stack.len() + 1);
    replay_frames.push(VmReplayFrame {
        path: checkpoint.resume_path.clone(),
        source_offset_utf8: checkpoint.source_offset_utf8,
    });
    replay_frames.extend(checkpoint.continuation_stack.clone());
    if let Some(continuation) = checkpoint
        .snapshot
        .input_continuation
        .as_ref()
        .filter(|continuation| continuation.is_restorable())
    {
        // Plain source fragments cannot reconstruct pending macro tokens or
        // scanner state if any active input fails to load or rebase.
        let mut sources = Vec::with_capacity(continuation.source_stack.len());
        for frame in continuation.source_stack.iter().rev() {
            sources.push(if frame.path == toplevel {
                source[body_start..].to_owned()
            } else if let Some(mounted) = mounted_files.get(&frame.path) {
                mounted.clone()
            } else {
                read_tex_source_lossy(&world.root.join(&frame.path))
                    .with_context(|| format!("failed to read checkpoint input {}", frame.path))?
            });
        }
        if !vm.can_rebase_render_recovery_sources(sources.iter().map(String::as_str)) {
            bail!(
                "checkpoint scanner lookahead depends on changed active input; rebuild from a safe prefix"
            );
        }
        if !vm.rebase_restored_input_sources(sources.iter().map(String::as_str)) {
            bail!("cannot rebase checkpoint input; rebuild from a safe prefix");
        }
        let output_prefix_len = output.len() as u32;
        let outcome = vm
            .resume_continuation()
            .context("cannot resume checkpoint input; rebuild from a safe prefix")?;
        output.push_str(&outcome.output);
        let already_absolute_through_event_id =
            max_render_event_id(&render_events).max(restored_event_max);
        append_render_event_batch(
            &mut render_events,
            outcome.render_events,
            &toplevel,
            body_start as u32,
            already_absolute_through_event_id,
        );
        registers = outcome.registers;
        transcript.extend(outcome.transcript);
        diagnostics.extend(outcome.diagnostics);
        loaded_modules = outcome.loaded_modules;
        let mut replayed_module_traces = outcome.module_traces.into_iter();
        module_traces.extend(
            replayed_module_traces
                .by_ref()
                .take(restored_module_trace_count),
        );
        module_traces.extend(replayed_module_traces.map(|trace| {
            let (source_start_utf8, output_start_utf8) =
                active_module_trace_origin(&checkpoint.snapshot, &trace.path).unwrap_or_else(
                    || {
                        (
                            replay_frames
                                .iter()
                                .find(|frame| frame.path == trace.path)
                                .map_or(trace.source_start_utf8, |frame| frame.source_offset_utf8),
                            trace.output_start_utf8 + output_prefix_len,
                        )
                    },
                );
            VmModuleTrace {
                path: trace.path,
                source_start_utf8,
                source_end_utf8: trace.source_end_utf8,
                output_start_utf8,
                output_end_utf8: trace.output_end_utf8 + output_prefix_len,
            }
        }));
        append_module_checkpoint_batch(
            &mut module_boundaries,
            &mut module_checkpoints,
            outcome.module_checkpoints,
            outcome.uncheckpointed_module_boundaries,
            &toplevel,
            body_start as u32,
            output_prefix_len,
        );
    } else {
        for frame in &replay_frames {
            let source_path = world.root.join(&frame.path);
            let source = if let Some(source) = mounted_files.get(&frame.path) {
                source.clone()
            } else {
                read_tex_source_lossy(&source_path)
                    .with_context(|| format!("failed to read replay source {source_path}"))?
            };
            let start_offset =
                checked_replay_offset(&frame.path, &source, frame.source_offset_utf8)?;
            vm.set_execution_source_path(frame.path.clone());
            let output_prefix_len = output.len() as u32;
            let outcome = vm.run_plain(&source[start_offset..]);
            output.push_str(&outcome.output);
            let already_absolute_through_event_id =
                max_render_event_id(&render_events).max(restored_event_max);
            append_render_event_batch(
                &mut render_events,
                outcome.render_events,
                &frame.path,
                start_offset as u32,
                already_absolute_through_event_id,
            );
            let output_end_utf8 = output.len() as u32;
            registers = outcome.registers;
            transcript.extend(outcome.transcript);
            diagnostics.extend(outcome.diagnostics);
            loaded_modules = outcome.loaded_modules;
            if frame.path != toplevel && !loaded_modules.contains(&frame.path) {
                loaded_modules.push(frame.path.clone());
            }
            if frame.path != toplevel {
                let (source_start_utf8, output_start_utf8) =
                    active_module_trace_origin(&checkpoint.snapshot, &frame.path)
                        .unwrap_or((start_offset as u32, output_prefix_len));
                module_traces.push(VmModuleTrace {
                    path: frame.path.clone(),
                    source_start_utf8,
                    source_end_utf8: source.len() as u32,
                    output_start_utf8,
                    output_end_utf8,
                });
            }
            let mut replayed_module_traces = outcome.module_traces.into_iter();
            module_traces.extend(
                replayed_module_traces
                    .by_ref()
                    .take(restored_module_trace_count),
            );
            restored_module_trace_count = 0;
            module_traces.extend(replayed_module_traces.map(|trace| {
                let (source_start_utf8, output_start_utf8) =
                    active_module_trace_origin(&checkpoint.snapshot, &trace.path).unwrap_or((
                        trace.source_start_utf8,
                        trace.output_start_utf8 + output_prefix_len,
                    ));
                VmModuleTrace {
                    path: trace.path,
                    source_start_utf8,
                    source_end_utf8: trace.source_end_utf8,
                    output_start_utf8,
                    output_end_utf8: trace.output_end_utf8 + output_prefix_len,
                }
            }));
            append_module_checkpoint_batch(
                &mut module_boundaries,
                &mut module_checkpoints,
                outcome.module_checkpoints,
                outcome.uncheckpointed_module_boundaries,
                &frame.path,
                start_offset as u32,
                output_prefix_len,
            );
        }
    }
    loaded_modules.sort();
    loaded_modules.dedup();
    let source_lengths =
        collect_source_lengths(world, mounted_files, &toplevel, &source, &loaded_modules);

    Ok(ProjectRunResult {
        toplevel,
        output,
        render_events,
        registers,
        transcript,
        diagnostics,
        loaded_modules,
        module_traces,
        module_boundaries,
        module_checkpoints,
        source_lengths,
        body_source_start_utf8: body_start as u32,
        layout_profile: layout_profile_from_project_source(world, mounted_files, &source),
    })
}

fn build_project_pdf_from_run(run: ProjectRunResult) -> ProjectPdfBuild {
    let layout_started = std::time::Instant::now();
    let layout = layout_text(&run.output, layout_options_for_profile(&run.layout_profile));
    build_policy::record_layout(run.output.len(), layout_started.elapsed());
    let output_len = run.output.len().max(1);
    let primary_source_len = run
        .source_lengths
        .get(&run.toplevel)
        .copied()
        .unwrap_or_default();
    let body_source_len = primary_source_len.saturating_sub(run.body_source_start_utf8 as usize);
    let mut attributed_segments = vec![(
        run.toplevel.clone(),
        run.body_source_start_utf8,
        primary_source_len as u32,
        0u32,
        run.output.len() as u32,
    )];
    for trace in &run.module_traces {
        let Some(length) = run.source_lengths.get(&trace.path) else {
            continue;
        };
        let trace_source_start = trace.source_start_utf8.min(*length as u32);
        let trace_source_end = if trace.source_end_utf8 > trace_source_start {
            trace.source_end_utf8.min(*length as u32)
        } else {
            *length as u32
        };
        if trace.output_end_utf8 > trace.output_start_utf8 && trace_source_end > trace_source_start
        {
            attributed_segments.push((
                trace.path.clone(),
                trace_source_start,
                trace_source_end,
                trace.output_start_utf8,
                trace.output_end_utf8,
            ));
        }
    }
    let mut child_intervals = BTreeMap::<Utf8PathBuf, Vec<(u32, u32, u32, u32)>>::new();
    let mut open_module_checkpoints = Vec::<&VmModuleBoundary>::new();
    for checkpoint in &run.module_boundaries {
        match checkpoint.kind {
            VmModuleCheckpointKind::Enter => open_module_checkpoints.push(checkpoint),
            VmModuleCheckpointKind::Exit => {
                let Some(index) = open_module_checkpoints.iter().rposition(|candidate| {
                    candidate.module_path == checkpoint.module_path
                        && candidate.resume_path == checkpoint.resume_path
                        && candidate.continuation_stack == checkpoint.continuation_stack
                        && candidate.source_offset_utf8 <= checkpoint.source_offset_utf8
                        && candidate.output_start_utf8 <= checkpoint.output_start_utf8
                }) else {
                    continue;
                };
                let enter = open_module_checkpoints.remove(index);
                let Some(parent_path) = enter.resume_path.clone() else {
                    continue;
                };
                if checkpoint.source_offset_utf8 > enter.source_offset_utf8
                    && checkpoint.output_start_utf8 > enter.output_start_utf8
                {
                    child_intervals.entry(parent_path).or_default().push((
                        enter.source_offset_utf8,
                        checkpoint.source_offset_utf8,
                        enter.output_start_utf8,
                        checkpoint.output_start_utf8,
                    ));
                }
            }
        }
    }
    for intervals in child_intervals.values_mut() {
        intervals.sort_by_key(|(_, _, output_start_utf8, _)| *output_start_utf8);
    }
    let mut residual_segments = Vec::new();
    for (path, source_start, source_end, output_start, output_end) in attributed_segments {
        if source_end <= source_start || output_end <= output_start {
            continue;
        }
        let mut segments = vec![(source_start, source_end, output_start, output_end)];
        if let Some(intervals) = child_intervals.get(&path) {
            for &(child_source_start, child_source_end, child_output_start, child_output_end) in
                intervals
            {
                let mut next_segments = Vec::new();
                for (
                    segment_source_start,
                    segment_source_end,
                    segment_output_start,
                    segment_output_end,
                ) in segments
                {
                    if child_source_end <= segment_source_start
                        || child_source_start >= segment_source_end
                        || child_output_end <= segment_output_start
                        || child_output_start >= segment_output_end
                    {
                        next_segments.push((
                            segment_source_start,
                            segment_source_end,
                            segment_output_start,
                            segment_output_end,
                        ));
                        continue;
                    }
                    if child_source_start > segment_source_start
                        && child_output_start > segment_output_start
                    {
                        next_segments.push((
                            segment_source_start,
                            child_source_start,
                            segment_output_start,
                            child_output_start,
                        ));
                    }
                    if child_source_end < segment_source_end
                        && child_output_end < segment_output_end
                    {
                        next_segments.push((
                            child_source_end,
                            segment_source_end,
                            child_output_end,
                            segment_output_end,
                        ));
                    }
                }
                segments = next_segments;
            }
        }
        residual_segments.extend(
            segments
                .into_iter()
                .filter(|(source_start, source_end, output_start, output_end)| {
                    source_end > source_start && output_end > output_start
                })
                .map(|(source_start, source_end, output_start, output_end)| {
                    (
                        path.clone(),
                        source_start,
                        source_end,
                        output_start,
                        output_end,
                    )
                }),
        );
    }
    let page_metadata = layout
        .pages
        .iter()
        .map(|page| {
            let page_output_end = layout
                .pages
                .get(page.index + 1)
                .map(|next_page| next_page.text_span.start_utf8)
                .unwrap_or(run.output.len() as u32);
            let mut ordered_source_spans = Vec::<(u32, ProjectSourceSpan)>::new();
            let mut ordered_sync_spans = Vec::<ProjectSyncSpan>::new();
            for (path, source_start, source_end, output_start, output_end) in &residual_segments {
                if *output_end <= page.text_span.start_utf8 || *output_start >= page_output_end {
                    continue;
                }
                let overlap_start = (*output_start).max(page.text_span.start_utf8);
                let overlap_end = (*output_end).min(page_output_end);
                if overlap_start >= overlap_end {
                    continue;
                }
                let segment_source_len = source_end.saturating_sub(*source_start).max(1);
                let segment_output_len = output_end.saturating_sub(*output_start).max(1);
                let start_utf8 = *source_start
                    + ((segment_source_len as u64 * (overlap_start - *output_start) as u64)
                        / segment_output_len as u64) as u32;
                let end_utf8 = if overlap_end == *output_end {
                    *source_end
                } else {
                    *source_start
                        + ((segment_source_len as u64 * (overlap_end - *output_start) as u64)
                            / segment_output_len as u64) as u32
                };
                ordered_source_spans.push((
                    overlap_start,
                    ProjectSourceSpan {
                        file: path.clone(),
                        start_utf8,
                        end_utf8,
                    },
                ));
                ordered_sync_spans.push(ProjectSyncSpan {
                    file: path.clone(),
                    start_utf8,
                    end_utf8,
                    output_start_utf8: overlap_start - page.text_span.start_utf8,
                    output_end_utf8: overlap_end - page.text_span.start_utf8,
                });
            }
            for trace in &run.module_traces {
                let Some(length) = run.source_lengths.get(&trace.path) else {
                    continue;
                };
                let trace_source_start = trace.source_start_utf8.min(*length as u32);
                let trace_source_end = if trace.source_end_utf8 > trace_source_start {
                    trace.source_end_utf8.min(*length as u32)
                } else {
                    *length as u32
                };
                if trace.output_end_utf8 > trace.output_start_utf8
                    || trace.output_start_utf8 < page.text_span.start_utf8
                    || trace.output_start_utf8 >= page_output_end
                {
                    continue;
                }
                ordered_source_spans.push((
                    trace.output_start_utf8,
                    ProjectSourceSpan {
                        file: trace.path.clone(),
                        start_utf8: trace_source_start,
                        end_utf8: trace_source_end,
                    },
                ));
            }
            if ordered_source_spans.is_empty()
                && primary_source_len > run.body_source_start_utf8 as usize
            {
                let start_utf8 = run.body_source_start_utf8
                    + ((body_source_len * page.text_span.start_utf8 as usize) / output_len) as u32;
                let end_utf8 = if page.index + 1 == layout.pages.len() {
                    primary_source_len as u32
                } else {
                    run.body_source_start_utf8
                        + ((body_source_len * page.text_span.end_utf8 as usize) / output_len) as u32
                };
                ordered_source_spans.push((
                    page.text_span.start_utf8,
                    ProjectSourceSpan {
                        file: run.toplevel.clone(),
                        start_utf8,
                        end_utf8,
                    },
                ));
                ordered_sync_spans.push(ProjectSyncSpan {
                    file: run.toplevel.clone(),
                    start_utf8,
                    end_utf8,
                    output_start_utf8: 0,
                    output_end_utf8: page_output_end.saturating_sub(page.text_span.start_utf8),
                });
            }
            ordered_source_spans.sort_by_key(|(output_start, _)| *output_start);
            let mut source_spans = Vec::<ProjectSourceSpan>::new();
            for (_, span) in ordered_source_spans {
                if let Some(previous) = source_spans.last_mut() {
                    if previous.file == span.file && previous.end_utf8 >= span.start_utf8 {
                        previous.end_utf8 = previous.end_utf8.max(span.end_utf8);
                        continue;
                    }
                }
                source_spans.push(span);
            }
            ordered_sync_spans.sort_by_key(|span| span.output_start_utf8);
            let mut sync_spans = Vec::<ProjectSyncSpan>::new();
            for span in ordered_sync_spans {
                if let Some(previous) = sync_spans.last_mut() {
                    if previous.file == span.file
                        && previous.output_end_utf8 >= span.output_start_utf8
                        && previous.end_utf8 >= span.start_utf8
                    {
                        previous.end_utf8 = previous.end_utf8.max(span.end_utf8);
                        previous.output_end_utf8 =
                            previous.output_end_utf8.max(span.output_end_utf8);
                        continue;
                    }
                }
                sync_spans.push(span);
            }
            ProjectPageMeta {
                page_id: page.page_id.clone(),
                index: page.index,
                width_pt: page.width_pt,
                height_pt: page.height_pt,
                content_hash: page.content_hash.clone(),
                text_span: page.text_span.clone(),
                line_count: page.lines.len(),
                source_spans,
                sync_spans,
            }
        })
        .collect();
    let pdf_bytes = if build_policy::export_legacy_pdf() {
        let export_started = std::time::Instant::now();
        let bytes = render_pdf(&layout);
        build_policy::record_pdf(bytes.len(), export_started.elapsed());
        bytes
    } else {
        Vec::new()
    };

    ProjectPdfBuild {
        run,
        layout,
        page_metadata,
        pdf_bytes,
    }
}

pub fn run_project_with_snapshot(
    world: &ProjectWorld,
    snapshot: &VmSnapshot,
) -> Result<ProjectRunResult> {
    let (toplevel, source) = read_toplevel_source(world, &BTreeMap::new())?;
    let mut interner = ControlSequenceInterner::new();
    let mut vm = Vm::try_restore(&mut interner, snapshot)?;
    vm.set_file_root(world.root.clone());
    vm.set_entry_source_path(toplevel.clone());
    vm.enable_render_event_capture();
    vm.enable_structured_table_events();
    let outcome = vm.run_plain(&source);
    let source_lengths = collect_source_lengths(
        world,
        &BTreeMap::new(),
        &toplevel,
        &source,
        &outcome.loaded_modules,
    );
    let mut module_boundaries = snapshot.module_boundaries.clone();
    let mut module_checkpoints = Vec::new();
    append_module_checkpoint_batch(
        &mut module_boundaries,
        &mut module_checkpoints,
        outcome.module_checkpoints,
        outcome.uncheckpointed_module_boundaries,
        &toplevel,
        0,
        0,
    );

    Ok(ProjectRunResult {
        toplevel,
        output: outcome.output,
        render_events: outcome.render_events,
        registers: outcome.registers,
        transcript: outcome.transcript,
        diagnostics: outcome.diagnostics,
        loaded_modules: outcome.loaded_modules,
        module_traces: outcome.module_traces,
        module_boundaries,
        module_checkpoints,
        source_lengths,
        body_source_start_utf8: 0,
        layout_profile: layout_profile_from_project_source(world, &BTreeMap::new(), &source),
    })
}

fn layout_options_for_profile(profile: &ProjectLayoutProfile) -> LayoutOptions {
    match profile {
        ProjectLayoutProfile::Default => LayoutOptions::default(),
        ProjectLayoutProfile::ArticleSingleColumn => LayoutOptions {
            chars_per_line: 56,
            ..LayoutOptions::default()
        },
        ProjectLayoutProfile::ArticleTwoColumn => LayoutOptions::default(),
        ProjectLayoutProfile::Llncs => LayoutOptions {
            chars_per_line: 64,
            lines_per_page: 40,
            ..LayoutOptions::default()
        },
        ProjectLayoutProfile::LlncsGraphicHeavy => LayoutOptions {
            chars_per_line: 64,
            lines_per_page: 30,
            ..LayoutOptions::default()
        },
        ProjectLayoutProfile::IeeeTran => LayoutOptions {
            chars_per_line: 96,
            lines_per_page: 60,
            font_size_pt: 10.0,
            line_height_pt: 11.0,
            ..LayoutOptions::default()
        },
        ProjectLayoutProfile::Revtex => LayoutOptions {
            lines_per_page: 66,
            font_size_pt: 10.0,
            line_height_pt: 10.0,
            ..LayoutOptions::default()
        },
    }
}

fn layout_profile_from_source(source: &str) -> ProjectLayoutProfile {
    for line in source.lines() {
        let mut visible = String::new();
        let mut escaped = false;
        for character in line.chars() {
            if character == '%' && !escaped {
                break;
            }
            visible.push(character);
            escaped = character == '\\' && !escaped;
            if character != '\\' {
                escaped = false;
            }
        }
        let Some(command_offset) = visible.find(r"\documentclass") else {
            continue;
        };
        let mut index = command_offset + r"\documentclass".len();
        let bytes = visible.as_bytes();
        while bytes
            .get(index)
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            index += 1;
        }
        let mut options = String::new();
        if bytes.get(index) == Some(&b'[') {
            let option_start = index + 1;
            if let Some(relative_end) = visible[option_start..].find(']') {
                let option_end = option_start + relative_end;
                options = visible[option_start..option_end].to_ascii_lowercase();
                index = option_end + 1;
                while bytes
                    .get(index)
                    .is_some_and(|byte| byte.is_ascii_whitespace())
                {
                    index += 1;
                }
            }
        }
        if bytes.get(index) != Some(&b'{') {
            continue;
        }
        let class_start = index + 1;
        let Some(relative_end) = visible[class_start..].find('}') else {
            continue;
        };
        let class = visible[class_start..class_start + relative_end].trim();
        return match class {
            "article"
                if options
                    .split(',')
                    .any(|option| option.trim() == "twocolumn") =>
            {
                ProjectLayoutProfile::ArticleTwoColumn
            }
            "article" => ProjectLayoutProfile::ArticleSingleColumn,
            "llncs" => ProjectLayoutProfile::Llncs,
            "IEEEtran" => ProjectLayoutProfile::IeeeTran,
            "revtex4-2" => ProjectLayoutProfile::Revtex,
            _ => ProjectLayoutProfile::Default,
        };
    }
    ProjectLayoutProfile::Default
}

fn layout_profile_from_project_source(
    world: &ProjectWorld,
    mounted_files: &BTreeMap<Utf8PathBuf, String>,
    source: &str,
) -> ProjectLayoutProfile {
    let profile = layout_profile_from_source(source);
    if matches!(
        profile,
        ProjectLayoutProfile::ArticleSingleColumn | ProjectLayoutProfile::ArticleTwoColumn
    ) && project_file_exists(world, mounted_files, "article.cls")
    {
        return ProjectLayoutProfile::Default;
    }
    if profile == ProjectLayoutProfile::Llncs {
        let mut graphic_count = 0usize;
        for line in source.lines() {
            let mut visible = String::new();
            let mut escaped = false;
            for character in line.chars() {
                if character == '%' && !escaped {
                    break;
                }
                visible.push(character);
                escaped = character == '\\' && !escaped;
                if character != '\\' {
                    escaped = false;
                }
            }
            graphic_count += visible.matches(r"\includegraphics").count();
        }
        if graphic_count >= 5 {
            return ProjectLayoutProfile::LlncsGraphicHeavy;
        }
    }
    profile
}

fn project_file_exists(
    world: &ProjectWorld,
    mounted_files: &BTreeMap<Utf8PathBuf, String>,
    path: &str,
) -> bool {
    let path = Utf8PathBuf::from(path);
    mounted_files.contains_key(&path) || world.root.join(path).exists()
}

fn read_toplevel_source(
    world: &ProjectWorld,
    mounted_files: &BTreeMap<Utf8PathBuf, String>,
) -> Result<(Utf8PathBuf, String)> {
    let Some(toplevel) = world.manifest.toplevels.first().cloned() else {
        bail!("project manifest does not declare a toplevel document");
    };
    let source = if let Some(source) = mounted_files.get(&toplevel) {
        source.clone()
    } else {
        read_tex_source_lossy(&world.root.join(&toplevel))
            .with_context(|| format!("failed to read toplevel {}", world.root.join(&toplevel)))?
    };
    Ok((toplevel, source))
}

fn collect_source_lengths(
    world: &ProjectWorld,
    mounted_files: &BTreeMap<Utf8PathBuf, String>,
    toplevel: &Utf8PathBuf,
    source: &str,
    loaded_modules: &[Utf8PathBuf],
) -> BTreeMap<Utf8PathBuf, usize> {
    let mut source_lengths = BTreeMap::new();
    source_lengths.insert(toplevel.clone(), source.len());
    for module in loaded_modules {
        if let Some(text) = mounted_files.get(module) {
            source_lengths.insert(module.clone(), text.len());
        } else if let Ok(text) = read_tex_source_lossy(&world.root.join(module)) {
            source_lengths.insert(module.clone(), text.len());
        }
    }
    source_lengths
}

fn document_body_start(source: &str) -> usize {
    source
        .find(r"\begin{document}")
        .map(|offset| offset + r"\begin{document}".len())
        .unwrap_or(0)
}

// A page span is an approximate target, but a checkpoint cursor is exact.
// Rounding it can replay already executed tokens or skip the edited suffix.
fn checked_replay_offset(path: &camino::Utf8Path, source: &str, offset: u32) -> Result<usize> {
    if !source.is_char_boundary(offset as usize) {
        bail!("invalid checkpoint byte offset {offset} in {path}; rebuild from a safe prefix");
    }
    Ok(offset as usize)
}

fn align_char_boundary(source: &str, requested_offset: usize) -> usize {
    let mut offset = requested_offset.min(source.len());
    while offset > 0 && !source.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn align_replay_fragment_boundary(source: &str, requested_offset: usize) -> usize {
    let mut offset = align_char_boundary(source, requested_offset);
    if offset == 0 || offset == source.len() {
        return offset;
    }
    let previous = source[..offset].chars().next_back();
    let current = source[offset..].chars().next();
    let is_boundary = |ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                '\\' | '%' | '$' | '{' | '}' | '&' | '#' | '^' | '_' | '~'
            )
    };
    if current.is_some_and(is_boundary)
        || (previous.is_some_and(is_boundary) && previous != Some('\\'))
    {
        return offset;
    }
    while offset < source.len() {
        let Some(ch) = source[offset..].chars().next() else {
            break;
        };
        if is_boundary(ch) {
            break;
        }
        offset += ch.len_utf8();
    }
    offset
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, fs};

    use camino::Utf8PathBuf;
    use tempfile::tempdir;
    use tex_render_model::{EventProducer, MetadataField, RenderEvent};
    use tex_vm::{
        VmDiagnosticKind, VmModuleBoundary, VmModuleCheckpoint, VmModuleCheckpointKind,
        VmReplayFrame, VmRestoreError,
    };
    use tex_world::ProjectWorld;

    use super::{
        LayoutOptions, ProjectLayoutProfile, align_replay_fragment_boundary, build_project_pdf,
        capture_page_checkpoints, compile_mini_kernel_snapshot, layout_options_for_profile,
        layout_profile_from_source, render_event_prefix_for_snapshot, run_project,
        run_project_from_base_snapshot, run_project_from_base_snapshot_with_mounts,
        run_project_from_checkpoint, run_project_pdf_from_base_snapshot, run_project_with_snapshot,
    };

    #[test]
    fn uncheckpointed_boundaries_do_not_leak_into_earlier_snapshots() {
        let source = Utf8PathBuf::from("main.tex");
        let enter = VmModuleCheckpoint {
            kind: VmModuleCheckpointKind::Enter,
            module_path: "first.tex".into(),
            resume_path: Some(source.clone()),
            source_offset_utf8: 2,
            continuation_stack: Vec::new(),
            output_start_utf8: 3,
            snapshot: compile_mini_kernel_snapshot(),
        };
        let exit = VmModuleCheckpoint {
            kind: VmModuleCheckpointKind::Exit,
            source_offset_utf8: 8,
            output_start_utf8: 10,
            ..enter.clone()
        };
        let tail = VmModuleBoundary {
            module_path: "second.tex".into(),
            source_offset_utf8: 12,
            output_start_utf8: 13,
            ..VmModuleBoundary::from(&enter)
        };
        let mut boundaries = Vec::new();
        let mut checkpoints = Vec::new();
        super::append_module_checkpoint_batch(
            &mut boundaries,
            &mut checkpoints,
            vec![enter, exit],
            vec![tail],
            &source,
            100,
            200,
        );

        assert_eq!(boundaries.len(), 3);
        assert_eq!(checkpoints.len(), 2);
        assert!(checkpoints[0].snapshot.module_boundaries.is_empty());
        assert_eq!(checkpoints[1].snapshot.module_boundaries, boundaries[..2]);
        assert_eq!(boundaries[0], VmModuleBoundary::from(&checkpoints[0]));
        assert_eq!(boundaries[1], VmModuleBoundary::from(&checkpoints[1]));
        assert_eq!(boundaries[2].module_path.as_str(), "second.tex");
        assert_eq!(boundaries[2].source_offset_utf8, 112);
        assert_eq!(boundaries[2].output_start_utf8, 213);
    }

    #[test]
    fn uncheckpointed_nested_exit_rebases_only_the_matching_source_frame() {
        let source = Utf8PathBuf::from("main.tex");
        let tail = VmModuleBoundary {
            kind: VmModuleCheckpointKind::Exit,
            module_path: "nested.tex".into(),
            resume_path: Some("child.tex".into()),
            source_offset_utf8: 11,
            continuation_stack: vec![
                VmReplayFrame {
                    path: source.clone(),
                    source_offset_utf8: 7,
                },
                VmReplayFrame {
                    path: "outer.tex".into(),
                    source_offset_utf8: 12,
                },
            ],
            output_start_utf8: u32::MAX - 1,
        };
        let mut boundaries = Vec::new();
        let mut checkpoints = Vec::new();
        super::append_module_checkpoint_batch(
            &mut boundaries,
            &mut checkpoints,
            Vec::new(),
            vec![tail],
            &source,
            100,
            200,
        );

        assert!(checkpoints.is_empty());
        assert_eq!(boundaries.len(), 1);
        assert_eq!(boundaries[0].source_offset_utf8, 11);
        assert_eq!(boundaries[0].continuation_stack[0].source_offset_utf8, 107);
        assert_eq!(boundaries[0].continuation_stack[1].source_offset_utf8, 12);
        assert_eq!(boundaries[0].output_start_utf8, u32::MAX);
    }

    #[test]
    fn replay_fragment_boundary_does_not_split_visible_text() {
        let source = "alpha w0000384 omega";

        assert_eq!(
            align_replay_fragment_boundary(source, "alpha w0".len()),
            "alpha w0000384".len()
        );
        assert_eq!(
            align_replay_fragment_boundary(source, "alpha ".len()),
            "alpha ".len()
        );
    }

    #[test]
    fn mini_kernel_mbox_accepts_paragraph_tokens() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("main.tex"),
            r"\begin{document}\mbox{alpha\par beta}\end{document}",
        )
        .expect("main");

        let world = ProjectWorld::load(root).expect("world");
        let result = run_project(&world).expect("project run");

        assert_eq!(result.output, "alpha beta");
        assert!(!result.diagnostics.iter().any(|diagnostic| {
            diagnostic.kind == VmDiagnosticKind::ExplicitError
                && diagnostic
                    .detail
                    .contains("paragraph ended before \\mbox was complete")
        }));
    }

    #[test]
    fn mini_kernel_fbox_accepts_paragraph_tokens() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("main.tex"),
            r"\begin{document}\fbox{alpha\par beta}\end{document}",
        )
        .expect("main");

        let world = ProjectWorld::load(root).expect("world");
        let result = run_project(&world).expect("project run");

        assert_eq!(result.output, "alpha beta");
        assert!(!result.diagnostics.iter().any(|diagnostic| {
            diagnostic.kind == VmDiagnosticKind::ExplicitError
                && diagnostic
                    .detail
                    .contains("paragraph ended before \\fbox was complete")
        }));
    }

    #[test]
    fn native_article_uses_executed_section_and_equation_steps() {
        let mut interner = tex_tokens::ControlSequenceInterner::new();
        let snapshot = compile_mini_kernel_snapshot();
        let mut vm = tex_vm::Vm::restore(&mut interner, &snapshot);
        let result = vm.run_plain(
            r"\documentclass{article}\usepackage{amsmath}\numberwithin{equation}{section}\begin{document}\section{First}\begin{equation}x\end{equation}[\theequation]\section{Next}[\theequation]\end{document}",
        );
        assert!(result.output.contains("[1.1]"), "{}", result.output);
        assert!(result.output.contains("[2.0]"), "{}", result.output);
    }

    #[test]
    fn mini_kernel_leaves_numbering_to_the_same_classes_as_the_browser() {
        let snapshot = compile_mini_kernel_snapshot();
        for (source, expected) in [
            (
                r"\documentclass{article}\newcounter{step}[section]\begin{document}\setcounter{section}{4}\setcounter{step}{3}\setcounter{enumii}{2}\appendix\stepcounter{section}[\thesection.\thestep][\labelenumii]\end{document}",
                "[A.0][(b)]",
            ),
            (
                r"\documentclass{arxims}\newproclaim{remark}{Remark}\newtheorem{claim}[thm]{Claim}\begin{document}\renewcommand{\theremark}{\Alph{remark}}\begin{remark}[\theremark]\end{remark}\begin{thm}[\thethm]\end{thm}\begin{claim}[\theclaim]\end{claim}\end{document}",
                "[A][1][2]",
            ),
        ] {
            let mut names = tex_tokens::ControlSequenceInterner::new();
            let browser = tex_vm::Vm::new(&mut names).run_plain(source);
            let mut names = tex_tokens::ControlSequenceInterner::new();
            let native = tex_vm::Vm::restore(&mut names, &snapshot).run_plain(source);
            for run in [browser, native] {
                assert!(run.diagnostics.is_empty(), "{:?}", run.diagnostics);
                assert_eq!(run.output.trim(), expected);
            }
        }
    }

    #[test]
    fn mini_kernel_snapshot_is_reusable_across_runs() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "\\def\\classmark{class}").expect("class");
        fs::write(root.join("pkg.sty"), "\\def\\pkgmark{pkg}").expect("package");
        fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\\usepackage{pkg}\\begin{document}\\classmark\\pkgmark\\section{Hi}\\end{document}",
        )
        .expect("main");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let snapshot = compile_mini_kernel_snapshot();
        let first = run_project_with_snapshot(&world, &snapshot).expect("first run");
        let second = run_project_with_snapshot(&world, &snapshot).expect("second run");

        assert_eq!(first.output, "classpkgHi");
        assert_eq!(first.output, second.output);
        assert_eq!(first.toplevel, Utf8PathBuf::from("main.tex"));
        assert!(first.diagnostics.is_empty());
        assert!(
            first
                .source_lengths
                .contains_key(&Utf8PathBuf::from("main.tex"))
        );
    }

    #[test]
    fn project_snapshot_entry_point_returns_restore_errors() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("main.tex"), r"\begin{document}A\end{document}").expect("main");
        let world = ProjectWorld::load(root).expect("world");
        let mut snapshot = compile_mini_kernel_snapshot();
        snapshot.scopes.clear();

        let error = run_project_with_snapshot(&world, &snapshot).expect_err("restore error");

        assert_eq!(
            error.downcast_ref::<VmRestoreError>(),
            Some(&VmRestoreError::MissingRootControlSequenceScope)
        );
    }

    #[test]
    fn segmented_preamble_with_nested_eof_package_preserves_body_events() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "").expect("class");
        fs::write(
            root.join("inner.sty"),
            r"\ProvidesPackage{inner}[2024/01/01]\def\innerflag{ready}\endinput",
        )
        .expect("inner package");
        fs::write(
            root.join("shim.sty"),
            r"\ProvidesPackage{shim}[2024/01/01]\RequirePackage{inner}\newif\ifstylefinal\stylefinaltrue\ifstylefinal\def\styleflag{ready}\else\AtBeginDocument{\@ifpackageloaded{inner}{\def\beginflag{ready}}{}}\fi\endinput",
        )
        .expect("shim package");
        fs::write(
            root.join("after.sty"),
            r"\ProvidesPackage{after}[2024/01/01]\def\afterflag{ready}\endinput",
        )
        .expect("after package");
        fs::write(
            root.join("main.tex"),
            r"\documentclass{article}\usepackage{shim}\usepackage{after}\begin{document}Visible parent body.\end{document}",
        )
        .expect("main");

        let world = ProjectWorld::load(root).expect("world");
        let snapshot = compile_mini_kernel_snapshot();
        let (build, _) = run_project_from_base_snapshot(&world, &snapshot).expect("build");

        assert!(
            build.output.contains("Visible parent body."),
            "{:?}",
            build.output
        );
        assert!(build.render_events.iter().any(|event| {
            matches!(&event.event, RenderEvent::Text(text) if text.text == "Visible")
        }));
        assert!(build.diagnostics.is_empty(), "{:?}", build.diagnostics);
    }

    #[test]
    fn segmented_project_preserves_front_matter_when_package_overrides_maketitle() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "").expect("class");
        fs::write(
            root.join("nips_2017.sty"),
            r"\ProvidesPackage{nips_2017}[2017/01/01]
\makeatletter
\def\@maketitle{\latexdtitle\latexdauthor}
\def\@thanks{}
\renewcommand{\maketitle}{\begingroup\@maketitle\@thanks\endgroup}
\makeatother
\endinput",
        )
        .expect("package");
        fs::write(
            root.join("main.tex"),
            r"\documentclass{article}
\usepackage{nips_2017}
\title{Attention Is All You Need}
\author{Ashish Vaswani\thanks{Equal contribution. Listing order is random.}}
\begin{document}
\maketitle
Body.
\end{document}",
        )
        .expect("main");

        let world = ProjectWorld::load(root).expect("world");
        let snapshot = compile_mini_kernel_snapshot();
        let (build, _) = run_project_from_base_snapshot(&world, &snapshot).expect("build");

        let metadata = build
            .render_events
            .iter()
            .filter_map(|event| match &event.event {
                RenderEvent::SetDocumentMetadata(metadata) => {
                    Some((metadata.field, metadata.value.as_str()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(
            metadata.contains(&(MetadataField::Title, "Attention Is All You Need")),
            "{:#?}",
            build.render_events
        );
        assert!(
            metadata.contains(&(
                MetadataField::AuthorNote,
                "Equal contribution. Listing order is random."
            )),
            "{:#?}",
            build.render_events
        );
        assert!(
            build
                .render_events
                .iter()
                .any(|event| matches!(event.event, RenderEvent::FlushTitleBlock(_))),
            "{:#?}",
            build.render_events
        );
    }

    #[test]
    fn mini_kernel_multirow_accepts_paragraph_content() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "").expect("class");
        fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\\begin{document}\\multirow{2}{5cm}{First\n\nSecond}\\end{document}",
        )
        .expect("main");

        let world = ProjectWorld::load(root).expect("world");
        let snapshot = compile_mini_kernel_snapshot();
        let build = run_project_with_snapshot(&world, &snapshot).expect("build");

        assert_eq!(
            build.output.split_whitespace().collect::<Vec<_>>(),
            vec!["First", "Second"]
        );
        assert!(build.diagnostics.is_empty(), "{:?}", build.diagnostics);
    }

    #[test]
    fn mini_kernel_multicolumn_accepts_paragraph_content() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "").expect("class");
        fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\\begin{document}\\multicolumn{2}{p{5cm}}{First\n\nSecond}\\end{document}",
        )
        .expect("main");

        let world = ProjectWorld::load(root).expect("world");
        let snapshot = compile_mini_kernel_snapshot();
        let build = run_project_with_snapshot(&world, &snapshot).expect("build");

        assert_eq!(
            build.output.split_whitespace().collect::<Vec<_>>(),
            vec!["First", "Second"]
        );
        assert!(build.diagnostics.is_empty(), "{:?}", build.diagnostics);
    }

    #[test]
    fn mini_kernel_snapshot_executes_phantom_wrappers() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "").expect("class");
        fs::write(
            root.join("main.tex"),
            r"\documentclass{article}\begin{document}Visible \phantom{Ghost}\hphantom{Wide}\vphantom{Tall}Text.\end{document}",
        )
        .expect("main");

        let world = ProjectWorld::load(root).expect("world");
        let snapshot = compile_mini_kernel_snapshot();
        let build = run_project_with_snapshot(&world, &snapshot).expect("build");

        assert_eq!(build.output, "Visible Text.");
        assert!(build.diagnostics.is_empty(), "{:?}", build.diagnostics);
    }

    #[test]
    fn mini_kernel_snapshot_executes_mounted_bibliography_phantoms() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "").expect("class");
        fs::write(root.join("main.tex"), "placeholder").expect("main");
        fs::write(root.join("refs.bbl"), "placeholder").expect("bibliography");

        let world = ProjectWorld::load(root).expect("world");
        let snapshot = compile_mini_kernel_snapshot();
        let mounted = BTreeMap::from([
            (
                Utf8PathBuf::from("main.tex"),
                r"\documentclass{article}\begin{document}\input{refs.bbl}\end{document}"
                    .to_string(),
            ),
            (
                Utf8PathBuf::from("refs.bbl"),
                r"\begin{thebibliography}{1}\bibitem{key}Visible \phantom{Ghost}\hphantom{Wide}\vphantom{Tall}Text.\end{thebibliography}"
                    .to_string(),
            ),
        ]);
        let (build, _) =
            run_project_from_base_snapshot_with_mounts(&world, &snapshot, &mounted).expect("build");

        assert_eq!(build.output, "Visible Text.");
        assert!(build.diagnostics.is_empty(), "{:?}", build.diagnostics);
    }

    #[test]
    fn mini_kernel_snapshot_executes_mounted_bibliography_url_style() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "").expect("class");
        fs::write(root.join("main.tex"), "placeholder").expect("main");
        fs::write(root.join("refs.bbl"), "placeholder").expect("bibliography");

        let world = ProjectWorld::load(root).expect("world");
        let snapshot = compile_mini_kernel_snapshot();
        let mounted = BTreeMap::from([
            (
                Utf8PathBuf::from("main.tex"),
                r"\documentclass{article}\begin{document}\input{refs.bbl}\end{document}"
                    .to_string(),
            ),
            (
                Utf8PathBuf::from("refs.bbl"),
                r"\begin{thebibliography}{1}\bibitem{key}\urlstyle{same}Visible.\end{thebibliography}"
                    .to_string(),
            ),
        ]);
        let (build, _) =
            run_project_from_base_snapshot_with_mounts(&world, &snapshot, &mounted).expect("build");

        assert_eq!(build.output, "Visible.");
        assert!(build.diagnostics.is_empty(), "{:?}", build.diagnostics);
    }

    #[test]
    fn mini_kernel_snapshot_preserves_percent_encoded_bibliography_urls() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "").expect("class");
        fs::write(root.join("main.tex"), "placeholder").expect("main");
        fs::write(root.join("refs.bbl"), "placeholder").expect("bibliography");

        let world = ProjectWorld::load(root).expect("world");
        let snapshot = compile_mini_kernel_snapshot();
        let mounted = BTreeMap::from([
            (
                Utf8PathBuf::from("main.tex"),
                r"\documentclass{article}\usepackage{url}\begin{document}\input{refs.bbl}\end{document}"
                    .to_string(),
            ),
            (
                Utf8PathBuf::from("refs.bbl"),
                r"\begin{thebibliography}{1}
\bibitem{key}
\urldef\tempurl%
\url{https://example.test/Compound%E2%80%98s-Liquidation.pdf}
Following text.
\end{thebibliography}"
                    .to_string(),
            ),
        ]);
        let (build, _) =
            run_project_from_base_snapshot_with_mounts(&world, &snapshot, &mounted).expect("build");

        assert!(
            build
                .diagnostics
                .iter()
                .all(|diagnostic| !diagnostic.detail.contains("paragraph ended before \\url"))
        );
        assert!(
            build
                .output
                .contains("https://example.test/Compound%E2%80%98s-Liquidation.pdf")
        );
        assert!(build.output.contains("Following text."));
    }

    #[test]
    fn escaped_characters_of_macro_text_are_printed() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("main.tex"),
            r"\documentclass{article}
\newcommand{\rev}[1]{#1}\newcommand{\name}{R\&D for \$7}\let\amp\&
\begin{document}
\section{R\&D \$1 at 5\%}
\rev{B\&C cost \$5 of \{a\} $x$} \name{} \footnote{E\&F \$9} I\amp J
\begin{figure}\caption{G\&H \$2 at 5\%}\end{figure}
\begin{thebibliography}{1}\bibitem[K \& L(2020)]{k}K and L. \emph{Notes [cs]}\end{thebibliography}
\end{document}",
        )
        .expect("main");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");
        let mut text = String::new();
        for event in &result.render_events {
            match &event.event {
                RenderEvent::Text(event) => text.push_str(&event.text),
                RenderEvent::Space(_) => text.push(' '),
                RenderEvent::InlineMath(math) => text.push_str(&format!("${}$", math.raw_source)),
                RenderEvent::Heading(heading) => text.push_str(&format!("#{}# ", heading.text)),
                RenderEvent::Caption(caption) => text.push_str(&format!("({})", caption.text)),
                RenderEvent::BibliographyItem(item) => {
                    text.push_str(&format!("{:?}: {}", item.label_hint, item.text));
                }
                _ => {}
            }
        }
        for expected in [
            "#R&D $1 at 5%#",
            "B&C cost $5 of {a} $x$",
            "R&D for $7",
            "E&F $9",
            "I&J",
            "(G&H $2 at 5%)",
            "Some(\"K & L(2020)\"): K and L. Notes [cs]",
        ] {
            assert!(text.contains(expected), "{expected} is not in {text}");
        }
    }

    #[test]
    fn project_runner_loads_local_class_and_package_files() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("local.cls"), "\\def\\classmark{C}").expect("class");
        fs::write(root.join("alpha.sty"), "\\def\\packmark{A}").expect("alpha");
        fs::write(root.join("beta.sty"), "\\def\\packmark{B}").expect("beta");
        fs::write(
            root.join("paper.tex"),
            "\\documentclass[11pt]{local}\\usepackage{alpha,beta}\\classmark\\packmark",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        assert_eq!(result.output, "CB");
        assert!(result.diagnostics.is_empty());
        assert_eq!(
            result.transcript,
            vec![
                "class local.cls",
                "def \\classmark #0",
                "package alpha.sty",
                "package beta.sty",
                "def \\packmark #0",
                "def \\packmark #0",
            ]
        );
    }

    #[test]
    fn mini_kernel_supports_legacy_font_defaults_and_setsize() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("legacy.sty"),
            r"\renewcommand{\rmdefault}{ptm}\renewcommand{\fnum@figure}{Fig.}\renewcommand{\fnum@table}{Tab.}\def\Large{\@setsize\Large{16pt}\xivpt\@xivpt}",
        )
        .expect("package");
        fs::write(
            root.join("paper.tex"),
            r"\usepackage{legacy}\begin{document}\Large Visible\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root).expect("world");
        let result = run_project(&world).expect("project run");

        assert_eq!(result.output.trim(), "Visible");
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    }

    #[test]
    fn mini_kernel_setfontsize_consumes_the_recursive_command_argument() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "").expect("class");
        fs::write(
            root.join("main.tex"),
            r"\makeatletter\renewcommand{\normalsize}{\@setfontsize\normalsize{10}{11}}\makeatother\begin{document}\normalsize Visible\end{document}",
        )
        .expect("main");

        let world = ProjectWorld::load(root).expect("world");
        let snapshot = compile_mini_kernel_snapshot();
        let build = run_project_with_snapshot(&world, &snapshot).expect("build");

        assert!(
            build.output.contains("Visible"),
            "visible body missing from {} output bytes",
            build.output.len()
        );
        assert!(build.diagnostics.is_empty(), "{:?}", build.diagnostics);
    }

    #[test]
    fn package_inputs_inherit_at_letter_tokenization() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("legacy.sty"), r"\input{nested}").expect("package");
        fs::write(
            root.join("nested.tex"),
            r"\newcommand{\@NestedHook}{N}\@NestedHook",
        )
        .expect("nested input");
        fs::write(
            root.join("paper.tex"),
            r"\usepackage{legacy}\begin{document}X\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root).expect("world");
        let result = run_project(&world).expect("project run");

        assert_eq!(result.output, "NX");
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    }

    #[test]
    fn pdfpages_uses_the_builtin_package_shim() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\usepackage{pdfpages}\begin{document}Visible\includepdf[pages=1-last]{paper.pdf}\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root).expect("world");
        let result = run_project(&world).expect("project run");

        assert_eq!(result.output.trim(), "Visible");
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    }

    #[test]
    fn mini_kernel_preserves_footnote_bodies_in_legacy_output() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}Prefix\footnote{Visible note.} suffix\footnotetext[7]{Loose note.}\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");
        let normalized_output = result
            .output
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        assert!(
            normalized_output.contains("Prefix Visible note. suffix Loose note."),
            "footnote bodies were not preserved in {:?}",
            result.output
        );
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        for hidden in ["footnote", "footnotetext", "7"] {
            assert!(
                !result.output.contains(hidden),
                "{hidden}: {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_preserves_algorithmic_comment_bodies_in_legacy_output() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}\begin{algorithmic}\State Search\Comment{Keep visible explanation}\end{algorithmic}\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");
        let normalized_output = result
            .output
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        assert!(
            normalized_output.contains("Search Keep visible explanation"),
            "algorithmic comment body was not preserved in {:?}",
            result.output
        );
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        assert!(!result.output.contains("Comment"), "{:?}", result.output);
    }

    #[test]
    fn project_runner_hides_float_placement_options() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}\begin{algorithm}[tbp]Step text.\end{algorithm}\begin{figure*}[!htbp]Wide figure.\end{figure*}\begin{unknownenv}[visible]Custom text.\end{unknownenv}\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        assert!(!result.output.contains("tbp"));
        assert!(!result.output.contains("htbp"));
        assert!(result.output.contains("Step text."));
        assert!(result.output.contains("Wide figure."));
        assert!(result.output.contains("[visible]Custom text."));
    }

    #[test]
    fn mini_kernel_spaces_math_operators_in_legacy_output() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\newcommand{\ketbra}[2]{|#1><#2|}\begin{document}$q_{\ell}=-2e\sum\ketbra{N}{N}$ and $\sin\theta+\log n$ and $f\circ h\circ g\circ x$.\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        assert!(
            result.output.contains("2e sum"),
            "large operator did not keep a readable boundary in {:?}",
            result.output
        );
        assert!(
            result.output.contains("sin theta") && result.output.contains("log n"),
            "named math functions did not keep readable boundaries in {:?}",
            result.output
        );
        assert!(
            result.output.contains("f o h o g o x"),
            "composition operators did not keep readable boundaries in {:?}",
            result.output
        );
        for hidden in ["2esum", "sintheta", "logn", "fohogox"] {
            assert!(
                !result.output.contains(hidden),
                "{hidden} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_spaces_math_relations_in_legacy_output() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}$L\gets\varphi_k+\dot{\varphi}_k$ and $q_\ell\propto i(a_\ell^\dag-a_\ell)$ and $f\to g\leftrightarrow h$.\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        for visible in ["L gets varphi", "q_ell propto i", "f to g to h"] {
            assert!(
                result.output.contains(visible),
                "{visible} missing from {:?}",
                result.output
            );
        }
        for hidden in ["getsvarphi", "q_ellproptoi", "ftog", "gtoh"] {
            assert!(
                !result.output.contains(hidden),
                "{hidden} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_spaces_math_atoms_in_legacy_output() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}$\exp(i\varphi)=\sum_{N}^{\infty}H^k+\omega_\ell\omega_{\ell'}+N_kN_{k+1}$.\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        for visible in [
            "i varphi",
            "sum _N^ infinity H^k",
            "omega_ell omega_ell",
            "N_k N_k+1",
        ] {
            assert!(
                result.output.contains(visible),
                "{visible} missing from {:?}",
                result.output
            );
        }
        for hidden in ["ivarphi", "infinityH", "omega_ellomega", "N_kN_k"] {
            assert!(
                !result.output.contains(hidden),
                "{hidden} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_separates_math_symbol_and_delimiter_words_from_following_atoms() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\def\floor#1{\left\lfloor #1 \right\rfloor}\begin{document}$O^*(1/\delta\sqrt{2^n/Z})$ and $\floor{t/(a+1)}$.\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        for visible in ["delta 2^n/Z", "floor t/(a+1) floor"] {
            assert!(
                result.output.contains(visible),
                "{visible} missing from {:?}",
                result.output
            );
        }
        for hidden in ["delta2", "floort", "sqrt2"] {
            assert!(
                !result.output.contains(hidden),
                "{hidden} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_pending_math_word_boundaries_preserve_scripts() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}$q\ell+\ell e+\beta H+\delta E+\lambda a+\omega n+10\hbar+\omega_{\ell'}+\ell_1+\beta^2$.\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        for visible in [
            "q ell",
            "ell e",
            "beta H",
            "delta E",
            "lambda a",
            "omega n",
            "10 hbar",
            "omega_ell",
            "ell_1",
            "beta^2",
        ] {
            assert!(
                result.output.contains(visible),
                "{visible} missing from {:?}",
                result.output
            );
        }
        for hidden in [
            "qell",
            "elle",
            "betah",
            "deltae",
            "lambdaa",
            "omegan",
            "10hbar",
            "omega_ ell",
            "ell _1",
            "beta ^2",
        ] {
            assert!(
                !result.output.to_lowercase().contains(hidden),
                "{hidden} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_preserves_math_boundaries_nested_in_text_wrappers() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}$\textit{Hamiltonian $\mathcal{H}=\sum_{k}q_k\varphi_k-\mathcal{L}$}$\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        assert!(
            result.output.contains("sum _k q_k varphi_k"),
            "nested math boundaries missing from {:?}",
            result.output
        );
        assert!(
            !result.output.contains("_kq_k") && !result.output.contains("q_kvarphi"),
            "nested math atom leaked into {:?}",
            result.output
        );
    }

    #[test]
    fn replay_checkpoint_restores_math_mode_after_text_wrapper_input() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("child.tex"), "circuit").expect("child");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}$\textit{Hamiltonian:$x_{\input{child}}q+q_k\varphi_k$}\varphi_k$\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let full = run_project(&world).expect("full run");
        let child_exit = full
            .module_checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.kind == tex_vm::VmModuleCheckpointKind::Exit
                    && checkpoint.module_path == Utf8PathBuf::from("child.tex")
            })
            .expect("child exit checkpoint");
        let replayed = run_project_from_checkpoint(
            &world,
            &super::ProjectReplayCheckpoint {
                output_offset_utf8: 0,
                snapshot: child_exit.snapshot.clone(),
                resume_path: child_exit.resume_path.clone().expect("resume path"),
                source_offset_utf8: child_exit.source_offset_utf8,
                continuation_stack: child_exit.continuation_stack.clone(),
                render_event_prefix: render_event_prefix_for_snapshot(
                    &full.render_events,
                    &child_exit.snapshot,
                ),
            },
            &full.output[..child_exit.output_start_utf8 as usize],
        )
        .expect("replayed run");

        assert_eq!(
            replayed.output,
            full.output,
            "resume_offset={}, scopes={}, script_depths={:?}, text_depth={:?}",
            child_exit.source_offset_utf8,
            child_exit.snapshot.scopes.len(),
            child_exit.snapshot.legacy_math_script_boundary_scope_depths,
            child_exit
                .snapshot
                .legacy_math_text_wrapper_restore_scope_depth,
        );
        assert!(full.output.contains("x_circuit q"), "{:?}", full.output);
        assert!(full.output.contains("q_k varphi_k"), "{:?}", full.output);
    }

    #[test]
    fn mini_kernel_separates_text_script_markers_from_following_words() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}\textsuperscript{1}Calculated. \textsuperscript{2}The result. \textsuperscript{1}Layers. \textsuperscript{1}CB. \textsuperscript{2}MHSA. Edition\textsuperscript{3}.\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        for visible in [
            "1 Calculated",
            "2 The",
            "1 Layers",
            "1 CB",
            "2 MHSA",
            "Edition3.",
        ] {
            assert!(
                result.output.contains(visible),
                "{visible} missing from {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_redacts_unresolved_reference_keys() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}See \ref{sec:intro}, \pageref{page:key}, \eqref{eq:main}, \autoref{fig:plot}, \nameref{sec:name}, \cref{thm:one}, and \Cref{thm:two}.\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        assert!(result.output.contains("[?]"), "{:?}", result.output);
        assert!(result.output.contains("(?)"), "{:?}", result.output);
        for key in [
            "sec:intro",
            "page:key",
            "eq:main",
            "fig:plot",
            "sec:name",
            "thm:one",
            "thm:two",
        ] {
            assert!(
                !result.output.contains(key),
                "reference key {key} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_hides_table_column_and_rule_layout_arguments() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}\begin{tabular}[t]{cccccc}\toprule[1pt] A & B \midrule[.5pt] C & D \bottomrule[1pt]\end{tabular}$\begin{array}[b]{cccc}a & b\end{array}$\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        for visible in ["A", "B", "C", "D", "a", "b"] {
            assert!(
                result.output.contains(visible),
                "{visible} missing from {:?}",
                result.output
            );
        }
        for hidden in ["[t]", "[b]", "cccccc", "cccc", "[1pt]", "[.5pt]"] {
            assert!(
                !result.output.contains(hidden),
                "{hidden} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_spaces_set_and_logical_math_in_legacy_output() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}$n\in N, A\subset B, A\cup B, A\setminus B, \neg\ell_1\vee\ell_2, \not\ell_3, X\otimes Y, X\oplus Y, U^\dagger\sim I$.\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        for visible in [
            "n in N",
            "A subset B",
            "A cup B",
            "A minus B",
            "not ell_1 or ell_2",
            "not ell_3",
            "X x Y",
            "X + Y",
            "U^ dagger sim I",
        ] {
            assert!(
                result.output.contains(visible),
                "{visible} missing from {:?}",
                result.output
            );
        }
        for hidden in [
            "ninN",
            "AsubsetB",
            "AcupB",
            "AminusB",
            "notell",
            "orell",
            "XxY",
            "X+Y",
            "daggersim",
        ] {
            assert!(
                !result.output.contains(hidden),
                "{hidden} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_spaces_text_wrappers_in_legacy_math_output() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\newcommand{\notgate}{\textsc{not}}\newcommand{\cnot}{\textsc{cnot}}\newcommand{\addone}{\textsc{addone}}\begin{document}$C^k\notgate+C^k\cnot+C\addone W_m+C^{r-q}\notgate+C^r\notgate$.\[C^k\cnot+C\addone W_m\]\begin{equation}C\addone W_m+C^k\notgate\end{equation}\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        for visible in [
            "C^k not",
            "C^k cnot",
            "C addone W_m",
            "C^r-q not",
            "C^r not",
        ] {
            assert!(
                result.output.contains(visible),
                "{visible} missing from {:?}",
                result.output
            );
        }
        for hidden in ["C^knot", "C^kcnot", "Caddone", "addoneW", "qnot", "C^rnot"] {
            assert!(
                !result.output.contains(hidden),
                "{hidden} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn project_runner_reports_missing_local_package() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("local.cls"), "\\def\\classmark{C}").expect("class");
        fs::write(
            root.join("paper.tex"),
            "\\documentclass{local}\\usepackage{ghost}\\classmark",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        assert_eq!(result.output, "C");
        assert_eq!(result.diagnostics.len(), 1);
        assert_eq!(result.diagnostics[0].kind, VmDiagnosticKind::MissingFile);
        assert_eq!(result.diagnostics[0].detail, "package ghost.sty");
    }

    #[test]
    fn project_runner_reports_undefined_control_sequences() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("paper.tex"), "\\LaTeX\\UnknownCommand").expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        assert_eq!(result.output, "LaTeX\\UnknownCommand");
        assert_eq!(result.diagnostics.len(), 1);
        assert_eq!(
            result.diagnostics[0].kind,
            VmDiagnosticKind::UndefinedControlSequence
        );
        assert_eq!(result.diagnostics[0].detail, "UnknownCommand");
    }

    #[test]
    fn project_runner_can_render_internal_pdf() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("paper.tex"), "\\LaTeX\\section{Hello world}").expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let build = build_project_pdf(&world).expect("project pdf");
        let pdf_text = String::from_utf8_lossy(&build.pdf_bytes);

        assert_eq!(build.run.output, "LaTeXHello world");
        assert_eq!(build.layout.pages.len(), 1);
        assert_eq!(build.page_metadata.len(), 1);
        assert_eq!(
            build.page_metadata[0].source_spans[0].file,
            Utf8PathBuf::from("paper.tex")
        );
        assert_eq!(build.page_metadata[0].line_count, 1);
        assert!(pdf_text.starts_with("%PDF-1.4"));
        assert!(pdf_text.contains("/Type /Page"));
    }

    #[test]
    fn layout_profile_uses_uncommented_documentclass() {
        let source = "%\\documentclass{IEEEtran}\n\\documentclass[runningheads]{llncs}";

        assert_eq!(
            layout_profile_from_source(source),
            ProjectLayoutProfile::Llncs
        );
    }

    #[test]
    fn ieee_layout_profile_uses_dense_legacy_font_size() {
        let options = layout_options_for_profile(&ProjectLayoutProfile::IeeeTran);

        assert_eq!(options.chars_per_line, 96);
        assert_eq!(options.font_size_pt, 10.0);
        assert_eq!(options.line_height_pt, 11.0);
    }

    #[test]
    fn revtex_layout_profile_uses_dense_legacy_text_metrics() {
        let options = layout_options_for_profile(&ProjectLayoutProfile::Revtex);

        assert_eq!(options.lines_per_page, 66);
        assert_eq!(options.font_size_pt, 10.0);
        assert_eq!(options.line_height_pt, 10.0);
    }

    #[test]
    fn project_pdf_build_uses_article_layout_profile() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            "\\documentclass[11pt]{article}\\begin{document}Body\\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let build = build_project_pdf(&world).expect("project pdf");

        assert_eq!(
            build.run.layout_profile,
            ProjectLayoutProfile::ArticleSingleColumn
        );
        assert_eq!(build.layout.options.chars_per_line, 56);
    }

    #[test]
    fn project_pdf_build_ignores_article_profile_for_local_article_class() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "").expect("local class");
        fs::write(
            root.join("paper.tex"),
            "\\documentclass[11pt]{article}\\begin{document}Body\\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let build = build_project_pdf(&world).expect("project pdf");

        assert_eq!(build.run.layout_profile, ProjectLayoutProfile::Default);
        assert_eq!(
            build.layout.options.chars_per_line,
            LayoutOptions::default().chars_per_line
        );
    }

    #[test]
    fn project_pdf_build_uses_graphic_heavy_llncs_layout_profile() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            concat!(
                "\\documentclass[runningheads]{llncs}\\begin{document}",
                "\\includegraphics{a}\\includegraphics{b}\\includegraphics{c}",
                "\\includegraphics{d}\\includegraphics{e}",
                "% \\includegraphics{commented}\n",
                "Body\\end{document}"
            ),
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let build = build_project_pdf(&world).expect("project pdf");

        assert_eq!(
            build.run.layout_profile,
            ProjectLayoutProfile::LlncsGraphicHeavy
        );
        assert_eq!(build.layout.options.lines_per_page, 30);
    }

    #[test]
    fn project_pdf_build_keeps_sparse_llncs_layout_profile() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            "\\documentclass[runningheads]{llncs}\\begin{document}\\includegraphics{a}\\includegraphics{b} Body\\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let build = build_project_pdf(&world).expect("project pdf");

        assert_eq!(build.run.layout_profile, ProjectLayoutProfile::Llncs);
        assert_eq!(build.layout.options.lines_per_page, 40);
    }

    #[test]
    fn mini_kernel_maketitle_preserves_basic_front_matter() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            "\\title{A Paper}\\author{Ada Lovelace}\\date{1843}\\begin{document}\\maketitle Body\\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        assert!(result.output.contains("A Paper"));
        assert!(result.output.contains("Ada Lovelace"));
        assert!(result.output.contains("1843"));
        assert!(result.output.contains("Body"));
        assert!(result.output.find("A Paper") < result.output.find("Body"));
    }

    #[test]
    fn mini_kernel_bibliography_items_are_vm_authoritative() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\begin{document}\begin{thebibliography}{1}\bibitem[Alpha]{alpha}Author. Title.\end{thebibliography}\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root).expect("world");
        let result = run_project(&world).expect("project run");
        let item = result
            .render_events
            .iter()
            .find_map(|event| match &event.event {
                RenderEvent::BibliographyItem(item) => Some((item, event.meta.producer)),
                _ => None,
            })
            .expect("bibliography item event");

        assert_eq!(item.0.key, "alpha");
        assert_eq!(item.0.label_hint.as_deref(), Some("Alpha"));
        assert_eq!(item.0.text, "Author. Title.");
        assert_eq!(item.1, EventProducer::Primitive);
    }

    #[test]
    fn mini_kernel_maketitle_preserves_llncs_institute_front_matter() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            "\\documentclass{llncs}\\title{A Paper}\\author{Ada\\inst{1} \\and Bob\\inst{2}}\\institute{Lab One\\\\\\email{ada@example.test} \\and Lab Two}\\begin{document}\\maketitle Body\\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        for visible in [
            "A Paper",
            "Ada",
            "Bob",
            "Lab One",
            "ada@example.test",
            "Lab Two",
            "Body",
        ] {
            assert!(
                result.output.contains(visible),
                "{visible} missing from {:?}",
                result.output
            );
        }
        assert!(result.output.find("Lab One") < result.output.find("Body"));
        for hidden in ["inst", "institute", "email"] {
            assert!(
                !result.output.contains(hidden),
                "{hidden} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_maketitle_preserves_authblk_affiliation_front_matter() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            "\\documentclass{article}\\usepackage{authblk}\\title{Quantum Paper}\\author[1]{Nai-Hui Chia\\thanks{nc67@rice.edu}}\\author[2]{Atsuya Hasegawa}\\affil[1]{\\textit{Department of Computer Science}}\\affil[2]{Graduate School of Mathematics}\\begin{document}\\maketitle Body\\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        for visible in [
            "Quantum Paper",
            "Nai-Hui Chia",
            "Chia nc67@rice.edu",
            "nc67@rice.edu Atsuya",
            "nc67@rice.edu",
            "Atsuya Hasegawa",
            "Department of Computer Science",
            "Computer Science Graduate",
            "Graduate School of Mathematics",
            "Body",
        ] {
            assert!(
                result.output.contains(visible),
                "{visible} missing from {:?}",
                result.output
            );
        }
        assert!(result.output.find("Department") < result.output.find("Body"));
        for hidden in ["authblk", "affil", "thanks", "textit"] {
            assert!(
                !result.output.contains(hidden),
                "{hidden} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_preserves_xspace_inside_visible_macros() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            "\\usepackage{xspace}\\newcommand{\\ours}{\\textsc{DeepCDCL}\\xspace}\\begin{document}\\ours framework. \\ours on benchmarks. \\ours in practice.\\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        assert!(result.output.contains("DeepCDCL framework"));
        assert!(result.output.contains("DeepCDCL on benchmarks"));
        assert!(result.output.contains("DeepCDCL in practice"));
        for glued in ["DeepCDCLframework", "DeepCDCLon", "DeepCDCLin"] {
            assert!(
                !result.output.contains(glued),
                "{glued} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn mini_kernel_preserves_escaped_percent_symbol() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            "\\begin{document}Accuracy is 91.6\\% and robustness is 100\\%. Case \\#1 follows.\\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        assert!(result.output.contains("91.6%"), "{:?}", result.output);
        assert!(result.output.contains("100%"), "{:?}", result.output);
        assert!(result.output.contains("#1 follows"), "{:?}", result.output);
        for leaked in ["91.6percent", "100percent", "percent and", "hash1"] {
            assert!(
                !result.output.contains(leaked),
                "{leaked} leaked into {:?}",
                result.output
            );
        }
    }

    #[test]
    fn project_pdf_build_populates_source_spans_for_loaded_modules() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("local.cls"), "\\def\\classmark{C}").expect("class");
        fs::write(root.join("pkg.sty"), "\\def\\pkgmark{P}").expect("package");
        fs::write(
            root.join("paper.tex"),
            "\\documentclass{local}\\usepackage{pkg}\\classmark\\pkgmark",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let build = build_project_pdf(&world).expect("project pdf");

        assert_eq!(build.page_metadata.len(), 1);
        assert_eq!(build.page_metadata[0].width_pt, 612.0);
        assert_eq!(build.page_metadata[0].height_pt, 792.0);
        assert_eq!(
            build.page_metadata[0]
                .source_spans
                .iter()
                .map(|span| span.file.clone())
                .collect::<Vec<_>>(),
            vec![
                Utf8PathBuf::from("paper.tex"),
                Utf8PathBuf::from("local.cls"),
                Utf8PathBuf::from("pkg.sty"),
            ]
        );
        assert!(!build.page_metadata[0].content_hash.is_empty());
    }

    #[test]
    fn input_source_spans_attach_to_the_page_where_input_starts() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/tail.tex"), "tail-input-line").expect("tail input");
        let mut words = (0..1800)
            .map(|index| format!("word{index:04}"))
            .collect::<Vec<_>>();
        words.insert(1500, "\\input{sections/tail}".to_string());
        fs::write(root.join("paper.tex"), words.join(" ")).expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let build = build_project_pdf(&world).expect("project pdf");

        assert!(build.page_metadata.len() > 2);
        assert!(
            !build.page_metadata[0]
                .source_spans
                .iter()
                .any(|span| span.file == Utf8PathBuf::from("sections/tail.tex"))
        );
        let input_page = build
            .page_metadata
            .iter()
            .find(|page| {
                page.source_spans
                    .iter()
                    .any(|span| span.file == Utf8PathBuf::from("sections/tail.tex"))
            })
            .expect("input source span page");
        assert!(input_page.index >= 2);
    }

    #[test]
    fn nested_input_source_spans_split_parent_ranges_around_child_output() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("main.tex"), "A\\input{parent}Z").expect("main");
        fs::write(root.join("parent.tex"), "B\\input{child}C").expect("parent");
        fs::write(root.join("child.tex"), "D").expect("child");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let build = build_project_pdf(&world).expect("project pdf");

        assert_eq!(build.page_metadata.len(), 1);
        assert_eq!(
            build.page_metadata[0]
                .source_spans
                .iter()
                .map(|span| span.file.clone())
                .collect::<Vec<_>>(),
            vec![
                Utf8PathBuf::from("main.tex"),
                Utf8PathBuf::from("parent.tex"),
                Utf8PathBuf::from("child.tex"),
                Utf8PathBuf::from("parent.tex"),
                Utf8PathBuf::from("main.tex"),
            ]
        );
        let main_spans = build.page_metadata[0]
            .source_spans
            .iter()
            .filter(|span| span.file == Utf8PathBuf::from("main.tex"))
            .collect::<Vec<_>>();
        let parent_spans = build.page_metadata[0]
            .source_spans
            .iter()
            .filter(|span| span.file == Utf8PathBuf::from("parent.tex"))
            .collect::<Vec<_>>();
        assert_eq!(main_spans.len(), 2);
        assert_eq!(parent_spans.len(), 2);
        assert!(main_spans[0].end_utf8 < main_spans[1].start_utf8);
        assert!(parent_spans[0].end_utf8 < parent_spans[1].start_utf8);
    }

    #[test]
    fn base_snapshot_run_preserves_file_local_offsets_for_nested_checkpoints() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - main.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("article.cls"), "").expect("class");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/child.tex"), "nested").expect("child");
        let parent_source = "before \\input{sections/child} after";
        fs::write(root.join("sections/parent.tex"), parent_source).expect("parent");
        let main_source = "\\documentclass{article}\\begin{document} prefix \\input{sections/parent} suffix \\end{document}";
        fs::write(root.join("main.tex"), main_source).expect("main");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let run = run_project(&world).expect("run");
        let child_exit = run
            .module_checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.kind == tex_vm::VmModuleCheckpointKind::Exit
                    && checkpoint.module_path == Utf8PathBuf::from("sections/child.tex")
            })
            .expect("child exit checkpoint");

        assert_eq!(
            child_exit.resume_path,
            Some(Utf8PathBuf::from("sections/parent.tex"))
        );
        assert_eq!(
            child_exit.source_offset_utf8,
            parent_source.find(" after").expect("parent after offset") as u32
        );
        assert_eq!(
            child_exit.continuation_stack,
            vec![VmReplayFrame {
                path: Utf8PathBuf::from("main.tex"),
                source_offset_utf8: main_source.find(" suffix").expect("main suffix offset") as u32,
            }]
        );
    }

    #[test]
    fn fragment_replay_and_page_capture_require_exact_source_cursors() {
        let directory = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(directory.path().to_owned()).unwrap();
        let preamble = r"\begin{document}";
        fs::write(root.join("main.tex"), format!("{preamble}A")).unwrap();
        let world = ProjectWorld::load(root.clone()).unwrap();
        let (_, mut checkpoint) =
            run_project_from_base_snapshot(&world, &compile_mini_kernel_snapshot()).unwrap();
        assert!(checkpoint.snapshot.input_continuation.is_none());
        assert_eq!(checkpoint.source_offset_utf8 as usize, preamble.len());
        for suffix in ["B", ""] {
            let mounts = BTreeMap::from([("main.tex".into(), format!("{preamble}{suffix}"))]);
            let replay =
                super::run_project_from_checkpoint_with_mounts(&world, &checkpoint, "", &mounts)
                    .unwrap();
            assert_eq!(replay.output, suffix);
        }
        for invalid in [
            String::new(),
            format!("{}é", &preamble[..preamble.len() - 1]),
        ] {
            let mounts = BTreeMap::from([("main.tex".into(), invalid.clone())]);
            let error =
                super::run_project_from_checkpoint_with_mounts(&world, &checkpoint, "", &mounts)
                    .unwrap_err();
            assert!(error.to_string().contains("invalid checkpoint byte offset"));
            fs::write(root.join("main.tex"), invalid).unwrap();
            let error = capture_page_checkpoints(&world, &checkpoint, 0, &[], &[]).unwrap_err();
            assert!(error.to_string().contains("invalid checkpoint byte offset"));
        }

        fs::write(root.join("main.tex"), preamble).unwrap();
        fs::write(root.join("parent.tex"), "é").unwrap();
        checkpoint.continuation_stack.push(VmReplayFrame {
            path: "parent.tex".into(),
            source_offset_utf8: 1,
        });
        let replay_error = run_project_from_checkpoint(&world, &checkpoint, "").unwrap_err();
        let capture_error = capture_page_checkpoints(&world, &checkpoint, 0, &[], &[]).unwrap_err();
        for error in [replay_error, capture_error] {
            assert!(error.to_string().contains("byte offset 1 in parent.tex"));
        }
        let mounts = BTreeMap::from([("parent.tex".into(), "x".to_owned())]);
        super::capture_page_checkpoints_with_mounts(
            &world,
            &checkpoint,
            0,
            &[],
            &[],
            Some(&mounts),
        )
        .unwrap();
    }

    #[test]
    fn serialized_replay_cannot_drop_missing_or_unrebasable_active_inputs() {
        let directory = tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(directory.path().to_owned()).unwrap();
        let source = r"A\input{parent}Z";
        fs::write(root.join("main.tex"), source).unwrap();
        let world = ProjectWorld::load(root).unwrap();
        // Without scanner lookahead, the Mouth cursor still has to rebase.
        let mut interner = tex_tokens::ControlSequenceInterner::new();
        let mut vm = tex_vm::Vm::new(&mut interner);
        vm.set_entry_source_path("main.tex");
        vm.mount_file("parent.tex", r"B\input{child}C");
        vm.mount_file("child.tex", "D");
        let full = vm.run_plain(source);
        let exit = full
            .module_checkpoints
            .iter()
            .find(|c| {
                c.kind == VmModuleCheckpointKind::Exit && c.module_path.as_str() == "child.tex"
            })
            .unwrap();
        let checkpoint = super::ProjectReplayCheckpoint {
            output_offset_utf8: exit.output_start_utf8,
            snapshot: exit.snapshot.clone(),
            resume_path: exit.resume_path.clone().unwrap(),
            source_offset_utf8: exit.source_offset_utf8,
            continuation_stack: exit.continuation_stack.clone(),
            render_event_prefix: Default::default(),
        };
        let prefix = &full.output[..exit.output_start_utf8 as usize];
        let missing = run_project_from_checkpoint(&world, &checkpoint, prefix).unwrap_err();
        assert!(missing.to_string().contains("checkpoint input parent.tex"));
        let mounts = BTreeMap::from([("parent.tex".into(), "X".repeat(24))]);
        let changed =
            super::run_project_from_checkpoint_with_mounts(&world, &checkpoint, prefix, &mounts)
                .unwrap_err();
        assert!(
            changed
                .to_string()
                .contains("cannot rebase checkpoint input")
        );
    }

    #[test]
    fn replay_checkpoint_can_resume_nested_input_exit() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/child.tex"), "D").expect("child");
        fs::write(
            root.join("sections/parent.tex"),
            "B\\input{sections/child}C",
        )
        .expect("parent");
        fs::write(root.join("paper.tex"), "A\\input{sections/parent}Z").expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let full = run_project(&world).expect("full run");
        let exit_checkpoint = full
            .module_checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.kind == tex_vm::VmModuleCheckpointKind::Exit
                    && checkpoint.module_path == Utf8PathBuf::from("sections/child.tex")
            })
            .expect("child exit checkpoint");

        let replayed = run_project_from_checkpoint(
            &world,
            &super::ProjectReplayCheckpoint {
                output_offset_utf8: 0,
                snapshot: exit_checkpoint.snapshot.clone(),
                resume_path: exit_checkpoint.resume_path.clone().expect("resume path"),
                source_offset_utf8: exit_checkpoint.source_offset_utf8,
                continuation_stack: exit_checkpoint.continuation_stack.clone(),
                render_event_prefix: render_event_prefix_for_snapshot(
                    &full.render_events,
                    &exit_checkpoint.snapshot,
                ),
            },
            &full.output[..exit_checkpoint.output_start_utf8 as usize],
        )
        .expect("replayed run");

        assert_eq!(replayed.output, full.output);
        assert!(
            replayed
                .loaded_modules
                .contains(&Utf8PathBuf::from("sections/parent.tex"))
        );
        let resumed_parent_trace = replayed
            .module_traces
            .iter()
            .find(|trace| trace.path == Utf8PathBuf::from("sections/parent.tex"))
            .expect("resumed parent trace");
        let full_parent_trace = full
            .module_traces
            .iter()
            .find(|trace| trace.path == Utf8PathBuf::from("sections/parent.tex"))
            .expect("full parent trace");
        assert_eq!(resumed_parent_trace, full_parent_trace);
    }

    #[test]
    fn preamble_checkpoint_replay_preserves_complete_render_event_stream() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            "\\documentclass{article} Preamble Ω \\title{Replay}\\begin{document}\\maketitle before \\input{child} after\\end{document}",
        )
        .expect("paper");
        fs::write(root.join("child.tex"), "\\section{Middle} child").expect("child");

        let world = ProjectWorld::load(root).expect("world");
        let snapshot = compile_mini_kernel_snapshot();
        let (full, checkpoint) =
            run_project_from_base_snapshot(&world, &snapshot).expect("full run");
        let prefix = &full.output[..checkpoint.output_offset_utf8 as usize];
        assert!(prefix.contains("Preamble Ω"));
        let replayed =
            run_project_from_checkpoint(&world, &checkpoint, prefix).expect("replayed run");
        assert_eq!(replayed.output, full.output);

        assert!(full.render_events.len() >= 6);
        assert_eq!(replayed.render_events, full.render_events);
    }

    #[test]
    fn included_comment_only_lines_preserve_output_and_event_payloads() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8PathBuf::from_path_buf(temp.path().to_owned()).unwrap();
        fs::write(root.join("main.tex"),
            "\\documentclass{article}\n\\begin{document}\n\\section{Opening}\\label{opening}\n\\input{body.tex}\n\\end{document}\n").unwrap();
        let body = "Included globe. Opening body remains visible.\n";
        fs::write(root.join("body.tex"), body).unwrap();
        let world = ProjectWorld::load(root.clone()).unwrap();
        let before = run_project(&world).unwrap();
        let comments = "% movement\n% movement\r\n% movement\r";
        fs::write(root.join("body.tex"), format!("{comments}{body}")).unwrap();
        let after = run_project(&world).unwrap();
        assert_eq!(after.output, before.output);
        assert_eq!(
            after
                .render_events
                .iter()
                .map(|event| &event.event)
                .collect::<Vec<_>>(),
            before
                .render_events
                .iter()
                .map(|event| &event.event)
                .collect::<Vec<_>>()
        );
        let included_span = |run: &super::ProjectRunResult| {
            run.render_events.iter().find_map(|event| {
                if matches!(&event.event, tex_render_model::RenderEvent::Text(text) if text.text == "Included") {
                    if let tex_render_model::ProvenanceSpan::File(span) = &event.meta.source.primary {
                        return Some(span.clone());
                    }
                }
                None
            }).expect("included word source span")
        };
        let before_span = included_span(&before);
        let after_span = included_span(&after);
        assert_eq!(before_span.path, after_span.path);
        assert_eq!(
            after_span.start_utf8,
            before_span.start_utf8 + comments.len() as u32
        );
        assert_eq!(
            after_span.end_utf8,
            before_span.end_utf8 + comments.len() as u32
        );
    }

    #[test]
    fn segmented_project_events_use_file_absolute_source_offsets() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        let source = "\\documentclass{article}\\begin{document}Visible body text.\\end{document}";
        fs::write(root.join("paper.tex"), source).expect("paper");

        let world = ProjectWorld::load(root).expect("world");
        let run = run_project(&world).expect("project run");
        let visible = run
            .render_events
            .iter()
            .find(|event| {
                matches!(
                    &event.event,
                    tex_render_model::RenderEvent::Text(text) if text.text == "Visible"
                )
            })
            .expect("visible text event");
        let tex_render_model::ProvenanceSpan::File(span) = &visible.meta.source.primary else {
            panic!("visible text must come from the project source");
        };

        assert_eq!(
            span.start_utf8,
            source.find("Visible").expect("visible offset") as u32
        );
        assert_eq!(
            span.end_utf8,
            source.find("Visible").expect("visible offset") as u32 + "Visible".len() as u32
        );
    }

    #[test]
    fn replay_checkpoint_preserves_package_catcodes_from_serialized_input_continuation() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("child.tex"), "C").expect("child");
        fs::write(
            root.join("resume.sty"),
            r"\def\resume{\input{child}\def\pkg@tail{B}\pkg@tail}A\resume",
        )
        .expect("package");
        fs::write(root.join("paper.tex"), r"\usepackage{resume}Z").expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let full = run_project(&world).expect("full run");
        let child_exit = full
            .module_checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.kind == tex_vm::VmModuleCheckpointKind::Exit
                    && checkpoint.module_path == Utf8PathBuf::from("child.tex")
            })
            .expect("child exit checkpoint");
        let replayed = run_project_from_checkpoint(
            &world,
            &super::ProjectReplayCheckpoint {
                output_offset_utf8: 0,
                snapshot: child_exit.snapshot.clone(),
                resume_path: child_exit.resume_path.clone().expect("resume path"),
                source_offset_utf8: child_exit.source_offset_utf8,
                continuation_stack: child_exit.continuation_stack.clone(),
                render_event_prefix: render_event_prefix_for_snapshot(
                    &full.render_events,
                    &child_exit.snapshot,
                ),
            },
            &full.output[..child_exit.output_start_utf8 as usize],
        )
        .expect("replayed run");

        assert_eq!(full.output, "ACBZ");
        assert_eq!(replayed.output, full.output);
        assert!(replayed.diagnostics.is_empty());
    }

    #[test]
    fn replay_checkpoint_rejects_changed_parent_scanner_lookahead() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("child.tex"), "D").expect("child");
        fs::write(root.join("paper.tex"), r"A\input{child}C").expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let full = run_project(&world).expect("full run");
        let child_exit = full
            .module_checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.kind == tex_vm::VmModuleCheckpointKind::Exit
                    && checkpoint.module_path == Utf8PathBuf::from("child.tex")
            })
            .expect("child exit checkpoint");
        fs::write(root.join("paper.tex"), r"A\input{child}X").expect("updated paper");

        let error = run_project_from_checkpoint(
            &world,
            &super::ProjectReplayCheckpoint {
                output_offset_utf8: 0,
                snapshot: child_exit.snapshot.clone(),
                resume_path: child_exit.resume_path.clone().expect("resume path"),
                source_offset_utf8: child_exit.source_offset_utf8,
                continuation_stack: child_exit.continuation_stack.clone(),
                render_event_prefix: render_event_prefix_for_snapshot(
                    &full.render_events,
                    &child_exit.snapshot,
                ),
            },
            &full.output[..child_exit.output_start_utf8 as usize],
        )
        .expect_err("changed scanner input must force a safe prefix rebuild");

        assert!(error.to_string().contains("scanner lookahead"));
        assert_eq!(run_project(&world).expect("clean run").output, "ADX");
    }

    #[test]
    fn replay_input_enter_checkpoint_loads_the_current_child_source() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("child.tex"), "C").expect("child");
        fs::write(
            root.join("resume.sty"),
            r"\def\resume{\input{child}\def\pkg@tail{B}\pkg@tail}A\resume",
        )
        .expect("package");
        fs::write(root.join("paper.tex"), r"\usepackage{resume}Z").expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let previous = run_project(&world).expect("previous run");
        let child_enter = previous
            .module_checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.kind == tex_vm::VmModuleCheckpointKind::Enter
                    && checkpoint.module_path == Utf8PathBuf::from("child.tex")
            })
            .expect("child enter checkpoint");
        fs::write(root.join("child.tex"), "D").expect("updated child");
        let current = run_project(&world).expect("current run");

        let replayed = run_project_from_checkpoint(
            &world,
            &super::ProjectReplayCheckpoint {
                output_offset_utf8: 0,
                snapshot: child_enter.snapshot.clone(),
                resume_path: child_enter.resume_path.clone().expect("resume path"),
                source_offset_utf8: child_enter.source_offset_utf8,
                continuation_stack: child_enter.continuation_stack.clone(),
                render_event_prefix: render_event_prefix_for_snapshot(
                    &previous.render_events,
                    &child_enter.snapshot,
                ),
            },
            &previous.output[..child_enter.output_start_utf8 as usize],
        )
        .expect("replayed run");

        assert_eq!(previous.output, "ACBZ");
        assert_eq!(current.output, "ADBZ");
        assert_eq!(replayed.output, current.output);
        assert_eq!(replayed.module_traces, current.module_traces);
        assert_eq!(replayed.module_boundaries, current.module_boundaries);
        assert!(replayed.diagnostics.is_empty());
    }

    #[test]
    fn capture_page_checkpoints_tracks_nested_replay_frames() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::create_dir_all(root.join("sections")).expect("sections dir");
        fs::write(root.join("sections/child.tex"), "D").expect("child");
        let mut parent_words = (0..1600)
            .map(|index| format!("word{index:04}"))
            .collect::<Vec<_>>();
        parent_words.insert(400, "\\input{sections/child}".to_string());
        fs::write(root.join("sections/parent.tex"), parent_words.join(" ")).expect("parent");
        fs::write(root.join("paper.tex"), "A \\input{sections/parent} Z").expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let build = build_project_pdf(&world).expect("project pdf");
        let exit_checkpoint = build
            .run
            .module_checkpoints
            .iter()
            .find(|checkpoint| {
                checkpoint.kind == tex_vm::VmModuleCheckpointKind::Exit
                    && checkpoint.module_path == Utf8PathBuf::from("sections/child.tex")
            })
            .expect("child exit checkpoint");
        let start_page_index = build
            .page_metadata
            .iter()
            .position(|page| page.text_span.end_utf8 > exit_checkpoint.output_start_utf8)
            .expect("suffix start page");
        let captured = capture_page_checkpoints(
            &world,
            &super::ProjectReplayCheckpoint {
                output_offset_utf8: 0,
                snapshot: exit_checkpoint.snapshot.clone(),
                resume_path: exit_checkpoint.resume_path.clone().expect("resume path"),
                source_offset_utf8: exit_checkpoint.source_offset_utf8,
                continuation_stack: exit_checkpoint.continuation_stack.clone(),
                render_event_prefix: render_event_prefix_for_snapshot(
                    &build.run.render_events,
                    &exit_checkpoint.snapshot,
                ),
            },
            exit_checkpoint.output_start_utf8,
            &build.page_metadata[start_page_index..],
            &build.run.render_events,
        )
        .expect("captured checkpoints");

        assert_eq!(captured.len(), build.page_metadata.len() - start_page_index);
        assert_eq!(
            captured[0].resume_path,
            Utf8PathBuf::from("sections/parent.tex")
        );
    }

    #[test]
    fn captured_page_checkpoint_preserves_the_authoritative_render_event_prefix() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(
            root.join("paper.tex"),
            r"\documentclass{article}\begin{document}\tableofcontents\section{Intro}Body.\end{document}",
        )
        .expect("paper");

        let world = ProjectWorld::load(root).expect("world");
        let base = compile_mini_kernel_snapshot();
        let (build, preamble) =
            run_project_pdf_from_base_snapshot(&world, &base).expect("project build");
        let captured = capture_page_checkpoints(
            &world,
            &preamble,
            0,
            &build.page_metadata,
            &build.run.render_events,
        )
        .expect("captured checkpoints");

        assert_eq!(
            captured
                .last()
                .expect("final page checkpoint")
                .render_event_prefix,
            build.run.render_events
        );
    }

    #[test]
    fn captured_page_checkpoints_share_event_storage_and_restore_exact_prefixes() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 root");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .unwrap();
        let body = (0..2400)
            .map(|index| format!("word{index} "))
            .collect::<String>();
        fs::write(
            root.join("paper.tex"),
            format!("\\documentclass{{article}}\\begin{{document}}{body}\\end{{document}}"),
        )
        .unwrap();
        let world = ProjectWorld::load(root).unwrap();
        let (build, preamble) =
            run_project_pdf_from_base_snapshot(&world, &compile_mini_kernel_snapshot()).unwrap();
        let checkpoints = capture_page_checkpoints(
            &world,
            &preamble,
            0,
            &build.page_metadata,
            &build.run.render_events,
        )
        .unwrap();
        assert!(checkpoints.len() >= 4, "bounded multipage fixture");
        let segment = &checkpoints.last().unwrap().render_event_prefix;
        assert_eq!(
            segment.retained_event_count(),
            build.run.render_events.len()
        );
        let logical_event_count = checkpoints
            .iter()
            .map(|checkpoint| checkpoint.render_event_prefix.len())
            .sum::<usize>();
        assert!(logical_event_count > 2 * segment.retained_event_count());
        for checkpoint in &checkpoints {
            assert!(checkpoint.render_event_prefix.shares_storage_with(segment));
            let sink = checkpoint.snapshot.semantic_sink.as_ref().unwrap();
            assert!(sink.events.shares_storage_with(segment));
            let mut interner = tex_tokens::ControlSequenceInterner::new();
            let restored = tex_vm::Vm::try_restore(&mut interner, &checkpoint.snapshot).unwrap();
            assert_eq!(
                restored.snapshot().semantic_sink.as_ref().unwrap().events,
                checkpoint.render_event_prefix
            );
        }
    }

    #[test]
    fn multipage_project_pdf_has_monotonic_page_metadata() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        let body = (0..1200)
            .map(|index| format!("line{index}"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(root.join("paper.tex"), body).expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let build = build_project_pdf(&world).expect("project pdf");

        assert!(build.page_metadata.len() > 1);
        for window in build.page_metadata.windows(2) {
            assert!(window[0].index < window[1].index);
            assert!(window[0].text_span.end_utf8 < window[1].text_span.start_utf8);
            assert_ne!(window[0].page_id, window[1].page_id);
        }
    }

    #[test]
    fn project_pdf_metadata_is_stable_for_same_input() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("paper.tex"), "\\LaTeX\\section{Stable metadata}").expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let left = build_project_pdf(&world).expect("left build");
        let right = build_project_pdf(&world).expect("right build");

        assert_eq!(left.page_metadata, right.page_metadata);
        assert_eq!(left.layout.pages[0].page_id, right.layout.pages[0].page_id);
    }

    #[test]
    fn loaded_modules_and_source_lengths_are_deterministic() {
        let tempdir = tempdir().expect("tempdir");
        let root = Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf()).expect("utf8 tempdir");
        fs::write(
            root.join("00README.yaml"),
            "compiler: pdf_latex\ntoplevel:\n  - paper.tex\n",
        )
        .expect("manifest");
        fs::write(root.join("zeta.sty"), "\\def\\zeta{z}").expect("zeta");
        fs::write(root.join("alpha.sty"), "\\def\\alpha{a}").expect("alpha");
        fs::write(
            root.join("paper.tex"),
            "\\usepackage{zeta,alpha}\\zeta\\alpha",
        )
        .expect("paper");

        let world = ProjectWorld::load(root.clone()).expect("world");
        let result = run_project(&world).expect("project run");

        assert_eq!(
            result.loaded_modules,
            vec![
                Utf8PathBuf::from("alpha.sty"),
                Utf8PathBuf::from("zeta.sty")
            ]
        );
        assert_eq!(
            result.source_lengths[&Utf8PathBuf::from("alpha.sty")],
            "\\def\\alpha{a}".len()
        );
        assert_eq!(
            result.source_lengths[&Utf8PathBuf::from("zeta.sty")],
            "\\def\\zeta{z}".len()
        );
    }
}
